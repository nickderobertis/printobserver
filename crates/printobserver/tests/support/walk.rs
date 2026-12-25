//! The cross-product every client command is driven over.
//!
//! # What the product is over, and why it is finite
//!
//! For each client command: every mutually exclusive form of each of its own
//! values, crossed with machine-readable output present and absent, crossed
//! with the configuration file given explicitly and left to the environment.
//! Those two are the global options that do not terminate the program; the
//! other two terminate and are driven on their own.
//!
//! It is finite and small because the surface is closed: the forms come from
//! the command's own fields, and the globals are fixed at four. A command that
//! grew an option or a form would grow this product rather than escape it, and
//! [`covers`] is what refuses a surface it does not cover.
//!
//! A command whose values exclude one another — a correction from a remaining
//! figure *or* from a scale reading — is walked as one entry per alternative,
//! each giving the values it gives, and is covered by the union of them.
//!
//! # The values are distinct per command
//!
//! No two commands drive the same reason or the same payload value, so a
//! command that substituted a fixed value of its own — or sent one belonging to
//! its neighbour — fails on the request the server received and again on the
//! record read back. Within one command they are the **same** across forms,
//! which is what makes the forms interchangeable rather than merely each
//! individually functional.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use printobserver::surface::{CONFIG_OPTION, JSON_OPTION, Supply, surface};
use printobserver_server::{Located, ValueKind};
use printobserver_types::serde_json::{Value, json};

use crate::machine::Reports;
use crate::world::{CREDENTIAL, World};

/// One command of the walk: what it is, what it drives, and what the machine
/// has to be doing for it.
#[derive(Debug, Clone)]
pub struct Driven {
    /// The command, as the program's own surface declares it.
    pub command: printobserver::surface::Command,
    /// Every value it drives, by the name the request carries it as.
    pub values: BTreeMap<String, String>,
    /// What the machine reports before it is asked.
    pub reports: Reports,
}

impl Driven {
    /// The operation it calls.
    ///
    /// # Panics
    ///
    /// Panics for a command that calls none, which the walk holds none of.
    pub fn operation(&self) -> printobserver_server::Operation {
        self.command.operation.expect("a client command")
    }

    /// The value it drives for one field, as the caller typed it.
    pub fn text(&self, field: &str) -> String {
        self.given(field)
            .unwrap_or_else(|| panic!("`{}` drives no `{field}`", self.command.name))
    }

    /// The value it drives for one field, when it drives one: an entry for one
    /// of two alternatives leaves the other's out.
    pub fn given(&self, field: &str) -> Option<String> {
        self.values.get(field).cloned()
    }
}

/// One invocation of one command.
#[derive(Debug, Clone)]
pub struct Invocation {
    /// The arguments, in the order they are given.
    pub arguments: Vec<String>,
    /// The environment it runs under.
    pub environment: Vec<(String, String)>,
    /// Whether it asked for machine-readable output.
    pub machine_readable: bool,
    /// Whether it named a configuration file.
    pub explicit_config: bool,
    /// Every option it gave, which is what the coverage check reads.
    pub options: BTreeSet<String>,
}

/// Every client command, in the one order a single print admits.
///
/// Pausing is valid from printing and resuming from paused, so the order is
/// what a print actually goes through; and the manifest read comes after the
/// write, because a start attaches a manifest of its own.
pub fn walk(world: &World) -> Vec<Driven> {
    let print = world.print_id();
    let mut driven = Vec::new();
    for (name, reports, values) in ordered(world) {
        let command = printobserver::surface::command(&name)
            .unwrap_or_else(|| panic!("this program has a `{name}` command"));
        let mut carried: BTreeMap<String, String> = values.into_iter().collect();
        for field in &command.fields {
            if field.parameter.located == Located::Path && field.parameter.name == "print_id" {
                carried.insert(
                    field.parameter.name.clone(),
                    print_about(world, &name, &print),
                );
            }
            if field.parameter.located == Located::Path && field.parameter.name == "spool_id" {
                carried.insert(field.parameter.name.clone(), spool_about(world, &name));
            }
        }
        driven.push(Driven {
            command,
            values: carried,
            reports,
        });
    }
    driven
}

/// The print one command of the walk is about now: a close's own record left
/// open, and the world's print for every other.
fn print_about(world: &World, command: &str, print: &str) -> String {
    if command == "close-print" {
        world.stale_print_id()
    } else {
        print.to_owned()
    }
}

/// The spool one command of the walk is about now: a retirement's own, and
/// the walk's spool for every other.
fn spool_about(world: &World, command: &str) -> String {
    if command == "retire-spool" {
        world.retiring_spool_id()
    } else {
        world.spool_id()
    }
}

/// This entry, about the print and the spool the world is about now.
///
/// A walk is built before the machine is put where each command needs it, and
/// putting it there can replace the print the walk is about, which a command
/// names in its path or as an option; a retirement is about a fresh spool each
/// time; the fans are read now; and a context is read since an event of the
/// print it names. It renames and does nothing else: a caller about to run the
/// entry puts the ledger where it needs it first, with
/// [`World::prepare_ledger_for`], which is what lets one command be run again
/// and again.
#[must_use]
pub fn about_now(driven: &Driven, world: &World) -> Driven {
    let mut now = driven.clone();
    if now.values.contains_key("read_at") {
        now.values.insert("read_at".to_owned(), self::now());
    }
    for field in &now.command.fields {
        if field.parameter.name == "print_id" && now.values.contains_key("print_id") {
            now.values.insert(
                field.parameter.name.clone(),
                print_about(world, &now.command.name, &world.print_id()),
            );
        }
        if field.parameter.located == Located::Path && field.parameter.name == "spool_id" {
            now.values.insert(
                field.parameter.name.clone(),
                spool_about(world, &now.command.name),
            );
        }
    }
    if now.command.name == "context" && now.values.contains_key("since") {
        now.values.insert(
            "since".to_owned(),
            world.an_earlier_event_of(&world.print_id()),
        );
    }
    now
}

/// These arguments, naming the print the world is about now wherever they
/// name a print — a close's own record for a close — and the spool a
/// retirement is about now, and reading the fans now; the same reason as
/// [`about_now`]. A request asked against the print that ended before the
/// walk, or the spool already retired, keeps naming that one.
///
/// It names and does nothing else: a caller about to run them puts the ledger
/// where their command needs it first, with [`World::prepare_ledger_for`].
#[must_use]
pub fn naming_the_print_and_spool_now(arguments: &[String], world: &World) -> Vec<String> {
    let mut now = arguments.to_vec();
    let command = now.first().cloned().unwrap_or_default();
    for index in 1..now.len() {
        if now[index - 1] == "--print-id" && !world.is_the_ended_print(&now[index]) {
            now[index] = print_about(world, &command, &world.print_id());
        }
        if now[index - 1] == "--read-at" {
            now[index] = self::now();
        }
        if now[index - 1] == "--since" && command == "context" {
            let print_id = now
                .iter()
                .position(|word| word == "--print-id")
                .and_then(|at| now.get(at + 1))
                .cloned()
                .unwrap_or_else(|| world.print_id());
            now[index] = world.an_earlier_event_of(&print_id);
        }
        if now[index - 1] == "--spool-id"
            && command == "retire-spool"
            && now[index] != world.retired_spool_id()
        {
            now[index] = world.retiring_spool_id();
        }
    }
    now
}

/// The file this world's printer can be asked for.
fn printable(world: &World) -> String {
    world.printable_file()
}

/// The reason each command gives, distinct from every other command's.
pub fn reason_of(command: &str) -> String {
    format!("this walk is asking `{command}` for exactly this")
}

/// The manifest a command that carries one drives.
///
/// The slicer profile names the command that drove it, so a manifest that
/// arrived from a neighbouring command is one this walk can see.
pub fn manifest_of(command: &str, feedrate_max: f64, file: &str) -> Value {
    json!({
        "file_name": file,
        "material": "PLA",
        "nozzle_diameter_mm": 0.4,
        "slicer_profile": format!("the profile `{command}` drove"),
        "sheet": "smooth-pei",
        "allowed": { "feedrate": { "min": 0.9, "max": feedrate_max } },
        "metadata": {},
    })
}

/// Every command of the walk, with the values distinct to it.
fn ordered(world: &World) -> Vec<Entry> {
    let mut found = vec![
        // First, while this world's own print is the one open print carrying
        // the file the machine is running: the listing names it rather than
        // opening another.
        named("prints", Reports::Printing, vec![]),
        named("status", Reports::Printing, vec![]),
        // Since an event of the print's own, named again whenever the print
        // the walk is about moves on.
        named(
            "context",
            Reports::Printing,
            vec![("since".to_owned(), world.event_id.clone())],
        ),
        named(
            "image",
            Reports::Printing,
            vec![("image_id".to_owned(), world.image_id.clone())],
        ),
        named(
            "history",
            Reports::Printing,
            vec![("limit".to_owned(), "7".to_owned())],
        ),
        // A look at once: nothing arrives for a print no turn is running for,
        // so a wait would only be the walk's own time spent.
        named(
            "look",
            Reports::Printing,
            vec![("wait_s".to_owned(), "0".to_owned())],
        ),
        // The print's events after a registration the world made for the
        // walk, of one kind and never another, at once: a wait would only be
        // the walk's own time spent.
        named(
            "events",
            Reports::Printing,
            vec![
                ("print_id".to_owned(), world.print_id()),
                ("after".to_owned(), world.register_history_cursor()),
                ("kinds".to_owned(), EVENTS_KIND.to_owned()),
                ("exclude_kinds".to_owned(), "spool_retired".to_owned()),
                ("wait_s".to_owned(), "0".to_owned()),
                ("limit".to_owned(), "7".to_owned()),
            ],
        ),
        // A check of the supervising agent's harness asks nothing of the
        // machine, so it is answered wherever the machine is.
        named("check-harness", Reports::Printing, vec![]),
        // A check of the failure detector's record asks nothing of the machine
        // either, and needs no print.
        named("check-detector", Reports::Printing, vec![]),
        // A check before a resume asks nothing of the machine either, and is
        // answered for a printing print too: there is nothing to resume.
        named(
            "check-resume",
            Reports::Printing,
            vec![("print_id".to_owned(), world.print_id())],
        ),
    ];
    found.extend(kept_and_reported());
    found.extend(recovery());
    found.extend(actions(world));
    found.push(named(
        "manifest-set",
        Reports::Operational,
        vec![
            ("reason".to_owned(), reason_of("manifest-set")),
            (
                "manifest".to_owned(),
                manifest_of("manifest-set", 1.4, &printable(world)).to_string(),
            ),
        ],
    ));
    found.push(named("manifest-get", Reports::Operational, vec![]));
    found.extend(ledger(world));
    found
}

/// The spool ledger's four reads and five commands, each with values no
/// other command drives, asked with the machine idle: none of them asks it
/// for anything.
fn ledger(world: &World) -> Vec<Entry> {
    // The cursor is an event written after the walk's own spool was
    // registered, so a history read before it reaches that registration.
    let spool = world.spool_id();
    let cursor = world.register_history_cursor();
    let acting = |command: &str, mut rest: Vec<(String, String)>| {
        rest.push(("actor".to_owned(), "operator".to_owned()));
        rest.push(("reason".to_owned(), reason_of(command)));
        named(command, Reports::Operational, rest)
    };
    let value = |field: &str, given: &str| (field.to_owned(), given.to_owned());
    vec![
        named(
            "spools",
            Reports::Operational,
            vec![value("include_retired", "true")],
        ),
        named("spool", Reports::Operational, vec![]),
        named(
            "printer-history",
            Reports::Operational,
            vec![
                value("kinds", "spool_registered"),
                value("since", HISTORY_SINCE),
                value("until", HISTORY_UNTIL),
                value("spool_id", &spool),
                value("before", &cursor),
                value("limit", "5"),
            ],
        ),
        named(
            "preflight",
            Reports::Operational,
            vec![
                value("file_name", &printable(world)),
                value("sheet", "smooth-pei"),
            ],
        ),
        acting(
            "register-spool",
            vec![
                value("name", REGISTERED_NAME),
                value("material", "PETG"),
                value("color", "black"),
                value("diameter_mm", "1.75"),
                value("density_g_cm3", "1.27"),
                value("initial_g", "750"),
                value("remaining_g", "700"),
                value("tare_g", "180"),
            ],
        ),
        acting("load-spool", vec![value("tool", "0")]),
        acting("unload-spool", vec![]),
        acting("adjust-spool", vec![value("remaining_g", "640")]),
        acting("adjust-spool", vec![value("gross_g", "900")]),
        acting("retire-spool", vec![]),
    ]
}

/// A setting the operator keeps for the print and a report of the chamber's
/// fans, neither of which asks anything of the machine. The report is read when
/// its command is run: see [`about_now`].
fn kept_and_reported() -> Vec<Entry> {
    let value = |field: &str, given: &str| (field.to_owned(), given.to_owned());
    vec![
        named(
            "hold-setting",
            Reports::Printing,
            vec![
                value("actor", "operator"),
                value("setting", "chamber_fan"),
                value("held", "true"),
                value("reason", &reason_of("hold-setting")),
            ],
        ),
        named(
            "report-fans",
            Reports::Printing,
            vec![
                value("actor", "operator"),
                value("read_at", &now()),
                value("chamber_1_percent", "41"),
                value("chamber_1_rpm", "0"),
                value("chamber_2_percent", "42"),
                value("chamber_2_rpm", "912"),
                value("filtration_percent", "53"),
                value("filtration_rpm", "1787"),
            ],
        ),
    ]
}

/// This instant, as a caller writes one.
fn now() -> String {
    printobserver_types::Timestamp::now().to_string()
}

/// The recovery read, the operator's word that the bed is clear, a recheck of
/// the print's camera and a check of the camera on the empty sheet — which ask
/// nothing of the machine either — and the seven
/// recovery actions, each with values no other command drives, asked of an idle machine before anything this
/// supervisor did trusts Z: the lift reads no position then, and the Z home
/// is what trusts it before the three moves over the part, each carried out
/// on the operator's word that the nozzle is clear.
fn recovery() -> Vec<Entry> {
    let acting = |command: &str, mut rest: Vec<(String, String)>| {
        rest.push(("actor".to_owned(), "operator".to_owned()));
        rest.push(("reason".to_owned(), reason_of(command)));
        named(command, Reports::Operational, rest)
    };
    let value = |field: &str, given: &str| (field.to_owned(), given.to_owned());
    let asserted = || value("clearance_asserted", "true");
    vec![
        named("recover-status", Reports::Operational, vec![]),
        acting("bed-clear", vec![]),
        acting("recheck-camera", vec![]),
        named(
            "check-camera",
            Reports::Operational,
            vec![value("sheet", "textured-pei"), value("bed_z_mm", "30.5")],
        ),
        acting("recover-lift", vec![value("mm", "3")]),
        acting("recover-cool", vec![]),
        acting("recover-fan", vec![value("percent", "37")]),
        acting("recover-home-z", vec![value("bed_clear_asserted", "true")]),
        acting(
            "recover-heat",
            vec![value("tool", "0"), value("target_c", "131"), asserted()],
        ),
        acting("recover-park", vec![asserted()]),
        acting("recover-home-xy", vec![asserted()]),
    ]
}

/// The one kind the walk's events read passes.
pub const EVENTS_KIND: &str = "spool_registered";

/// The earliest instant the walk's printer history read reads from.
pub const HISTORY_SINCE: &str = "2020-01-01T00:00:00Z";

/// The latest instant it reads to.
pub const HISTORY_UNTIL: &str = "2999-12-31T23:59:59Z";

/// The name the walk's registration gives its spool.
pub const REGISTERED_NAME: &str = "a spool the walk registers";

/// One entry of the walk: a command, what the machine reports for it, and the
/// values distinct to it.
pub type Entry = (String, Reports, Vec<(String, String)>);

/// One entry of the walk.
fn named(command: &str, reports: Reports, values: Vec<(String, String)>) -> Entry {
    (command.to_owned(), reports, values)
}

/// The eleven actions of the vocabulary, each with values no other command
/// drives.
///
/// A close is asked with the machine printing a file of its own, about a
/// record printobserver left open for another: no read of the machine finds
/// that record over, so it is still open when the close is asked.
fn actions(world: &World) -> Vec<Entry> {
    // Long enough that no intervention the walk opens expires while the walk is
    // still reading it back: a command's two renderings are two runs, and on
    // Windows each traced run pays for starting and reading a trace session, so
    // a minute ran out between them. The journey about expiry sets its own.
    let bounded = ("duration_s".to_owned(), "600".to_owned());
    let acting = |command: &str, reports: Reports, mut rest: Vec<(String, String)>| {
        rest.push(("actor".to_owned(), "operator".to_owned()));
        rest.push(("reason".to_owned(), reason_of(command)));
        named(command, reports, rest)
    };
    vec![
        acting("pause", Reports::Printing, vec![]),
        acting(
            "resume",
            Reports::Paused,
            vec![("user_approved".to_owned(), "true".to_owned())],
        ),
        acting("cancel", Reports::Printing, vec![]),
        acting(
            "set-feedrate-factor",
            Reports::Printing,
            vec![("factor".to_owned(), "1.11".to_owned()), bounded.clone()],
        ),
        acting(
            "set-flowrate-factor",
            Reports::Printing,
            vec![("factor".to_owned(), "0.97".to_owned()), bounded.clone()],
        ),
        acting(
            "set-tool-target-c",
            Reports::Printing,
            vec![
                ("tool".to_owned(), "0".to_owned()),
                ("target_c".to_owned(), "207".to_owned()),
                bounded.clone(),
            ],
        ),
        acting(
            "set-bed-target-c",
            Reports::Printing,
            vec![("target_c".to_owned(), "57".to_owned()), bounded.clone()],
        ),
        acting(
            "set-fan-percent",
            Reports::Printing,
            vec![("percent".to_owned(), "43".to_owned()), bounded.clone()],
        ),
        acting(
            "set-chamber-fan",
            Reports::Printing,
            vec![("percent".to_owned(), "37".to_owned()), bounded],
        ),
        acting("restore-chamber", Reports::Printing, vec![]),
        acting(
            "acknowledge-failure",
            Reports::Printing,
            vec![
                ("event_id".to_owned(), world.event_id.clone()),
                ("disposition".to_owned(), "watch".to_owned()),
            ],
        ),
        acting(
            "close-print",
            Reports::Printing,
            vec![("outcome".to_owned(), "interrupted".to_owned())],
        ),
        acting(
            "start-print",
            Reports::Operational,
            vec![
                ("file_name".to_owned(), world.printable_file()),
                (
                    "manifest".to_owned(),
                    manifest_of("start-print", 1.3, &world.printable_file()).to_string(),
                ),
                ("override_filament_check".to_owned(), "true".to_owned()),
                ("override_material_check".to_owned(), "true".to_owned()),
                ("override_sheet_check".to_owned(), "true".to_owned()),
            ],
        ),
    ]
}

/// Every invocation of one command: the whole cross-product.
pub fn invocations(driven: &Driven, world: &World) -> Vec<Invocation> {
    let mut found = vec![Invocation {
        arguments: vec![driven.command.name.clone()],
        environment: Vec::new(),
        machine_readable: false,
        explicit_config: false,
        options: BTreeSet::new(),
    }];
    for field in &driven.command.fields {
        let Some(text) = driven.given(&field.parameter.name) else {
            continue;
        };
        found = found
            .into_iter()
            .flat_map(|so_far| {
                let text = text.clone();
                field.forms.iter().map(move |form| {
                    let mut next = so_far.clone();
                    let given = match form.supply {
                        Supply::Value => text.clone(),
                        Supply::File => {
                            written(world, &driven.command.name, &field.parameter.name, &text)
                        }
                    };
                    next.arguments.push(form.option.clone());
                    next.arguments.push(given);
                    next.options.insert(form.option.clone());
                    next
                })
            })
            .collect();
    }
    found
        .into_iter()
        .flat_map(|so_far| [true, false].map(|machine| with_output(&so_far, machine)))
        .flat_map(|so_far| [true, false].map(|explicit| with_config(&so_far, world, explicit)))
        .collect()
}

/// The invocations of one command a walk over a real machine runs, by their
/// index in [`invocations`]: taken in that order, each one that spells
/// something no earlier choice did, so between them they give every option
/// form, both renderings and both ways of being configured.
///
/// Each of a command's invocations asks the machine for the same thing in its
/// own spelling, so a real machine proves nothing more of the command for being
/// asked it once per spelling: what a spelling changes is this program's own
/// handling of it, which the walk over a socket proves for every point of the
/// cross-product. The command, every form of each of its options, `--json` and
/// its absence, and `--config` and the environment are each still driven
/// against the real machine at least once.
pub fn covering(invocations: &[Invocation]) -> Vec<usize> {
    let mut seen = BTreeSet::new();
    let mut chosen = Vec::new();
    for (index, one) in invocations.iter().enumerate() {
        let given = spellings(one);
        if !given.is_subset(&seen) {
            seen.extend(given);
            chosen.push(index);
        }
    }
    chosen
}

/// What one invocation spells, for [`covering`]: each option it gives, its
/// rendering and where its configuration came from.
fn spellings(one: &Invocation) -> BTreeSet<String> {
    let mut given = one.options.clone();
    given.insert(format!("machine-readable: {}", one.machine_readable));
    given.insert(format!("explicit configuration: {}", one.explicit_config));
    given
}

/// One invocation, with machine-readable output asked for or left alone.
fn with_output(so_far: &Invocation, machine_readable: bool) -> Invocation {
    let mut next = so_far.clone();
    if machine_readable {
        next.arguments.push(JSON_OPTION.to_owned());
        next.options.insert(JSON_OPTION.to_owned());
        next.machine_readable = true;
    }
    next
}

/// One invocation, configured by a file it names or by the environment.
fn with_config(so_far: &Invocation, world: &World, explicit: bool) -> Invocation {
    let mut next = so_far.clone();
    if explicit {
        next.arguments.push(CONFIG_OPTION.to_owned());
        next.arguments
            .push(world.client_config().display().to_string());
        next.options.insert(CONFIG_OPTION.to_owned());
        next.explicit_config = true;
    } else {
        next.environment = world.environment(CREDENTIAL);
    }
    next
}

/// One value written into a file, for the form that carries a path.
fn written(world: &World, command: &str, field: &str, text: &str) -> String {
    let directory = world.root.path().join("values");
    std::fs::create_dir_all(&directory).expect("a directory for the values a walk writes");
    let path: PathBuf = directory.join(format!("{command}-{field}"));
    std::fs::write(&path, text).expect("a value is writable");
    path.display().to_string()
}

/// Every option the surface declares and every option this walk drives.
///
/// The walk cannot fall behind the surface: an option or a form added to a
/// command is either refused by the closed-surface tier or driven here.
pub fn covers(driven: &[Driven], world: &World) -> Vec<String> {
    let mut findings = Vec::new();
    let client: BTreeSet<String> = surface()
        .into_iter()
        .filter(printobserver::surface::Command::is_client)
        .map(|command| command.name)
        .collect();
    let walked: BTreeSet<String> = driven
        .iter()
        .map(|found| found.command.name.clone())
        .collect();
    findings.extend(
        client
            .difference(&walked)
            .map(|missing| format!("`{missing}` is a client command this walk does not run")),
    );
    // Every option one command accepts, against every option any entry of it
    // drives: two entries for two alternatives cover the command together.
    let mut given: BTreeMap<String, (printobserver::surface::Command, BTreeSet<String>)> =
        BTreeMap::new();
    for found in driven {
        given
            .entry(found.command.name.clone())
            .or_insert_with(|| (found.command.clone(), BTreeSet::new()))
            .1
            .extend(
                invocations(found, world)
                    .into_iter()
                    .flat_map(|invocation| invocation.options),
            );
    }
    for (name, (command, driven_here)) in given {
        let declared: BTreeSet<String> = command.options().into_iter().collect();
        findings.extend(
            declared.difference(&driven_here).map(|missing| {
                format!("`{name}` accepts `{missing}` and this walk never drives it")
            }),
        );
    }
    findings
}

/// The JSON one value of one kind is sent as.
pub fn as_sent(kind: ValueKind, text: &str) -> Value {
    match kind {
        ValueKind::Text => Value::String(text.to_owned()),
        ValueKind::Number => json!(text.parse::<f64>().expect("a number")),
        ValueKind::Integer => json!(text.parse::<i64>().expect("a whole number")),
        ValueKind::Boolean => json!(text.parse::<bool>().expect("true or false")),
        ValueKind::Structured => printobserver_types::serde_json::from_str(text)
            .unwrap_or_else(|_| Value::String(text.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{Invocation, covering, spellings};

    /// One point of a cross-product of two options, each spelt two ways, by
    /// both renderings and both ways of being configured.
    fn point(
        first: &str,
        second: &str,
        machine_readable: bool,
        explicit_config: bool,
    ) -> Invocation {
        Invocation {
            arguments: Vec::new(),
            environment: Vec::new(),
            machine_readable,
            explicit_config,
            options: [first, second].map(str::to_owned).into_iter().collect(),
        }
    }

    #[test]
    fn the_covering_points_spell_everything_the_whole_cross_product_does() {
        let mut every = Vec::new();
        for first in ["--manifest", "--manifest-file"] {
            for second in ["--file-name", "--file-name-file"] {
                for machine_readable in [true, false] {
                    for explicit_config in [true, false] {
                        every.push(point(first, second, machine_readable, explicit_config));
                    }
                }
            }
        }
        let chosen = covering(&every);
        let spelt = |indices: &[usize]| -> BTreeSet<String> {
            indices
                .iter()
                .flat_map(|&index| spellings(&every[index]))
                .collect()
        };

        assert_eq!(spelt(&chosen), spelt(&(0..every.len()).collect::<Vec<_>>()));
        assert!(
            chosen.len() < every.len(),
            "{chosen:?} is the whole of {}",
            every.len()
        );
        assert!(
            chosen.windows(2).all(|pair| pair[0] < pair[1]),
            "{chosen:?} out of order"
        );
    }

    #[test]
    fn a_command_with_one_spelling_is_still_driven_once() {
        let only = [point("--print-id", "--reason", true, true)];

        assert_eq!(covering(&only), vec![0]);
    }
}
