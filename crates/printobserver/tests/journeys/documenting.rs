//! Every command example the reference documents show, run against a real
//! server and compared with what the document shows beside it.
//!
//! # What a reader copies is what this ran
//!
//! An example is a fenced `console` block. A line beginning `$ ` is a command,
//! and every line after it up to the next command is what that command printed
//! — standard output first and then standard error, which is the order a
//! terminal shows them in. `$ echo $?` is a command of the example like any
//! other and prints the status the one before it exited with, so a documented
//! failure shows its exit without the document carrying an annotation nobody
//! could run.
//!
//! # Placeholders, and why there are any
//!
//! Every identifier this system mints is a UUID version 7 and every instant is
//! the instant it happened, so an example printed with the ones one run
//! produced would be an example that never matched again. The commands and the
//! outputs are written with placeholders instead: before a command runs each is
//! replaced with this world's own value, and after it runs the same
//! substitution is undone over what it printed. The comparison is byte-for-byte
//! over everything that is not an identifier or an instant, and a reader running
//! the command with their own print's identifier sees the same document with
//! theirs in it.
//!
//! # Written rather than transcribed
//!
//! Run under `PRINTOBSERVER_DOCS=write` — which is what `just docs-generate`
//! does — this **rewrites** each block with what the command actually printed.
//! Nothing in a document is typed out by hand, so a document cannot show an
//! output the program has never produced.
//!
//! # One section runs over a print of its own
//!
//! The section of [`OUTSIDE`] is about a print at its milestones — its layers,
//! what each lays, and a look at the printer beside it — which this walk's
//! world, running no slice, has none of. So this walk hands it to
//! `supervising_outside`, which runs every example of it over a print reading a
//! real slice, and refuses a tree in which that section carries no example for
//! that journey to run. There each block shows the lines of its output a reader
//! acts on, and they are held to what the command printed, in its order.
//!
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use printobserver_types::serde_json::Value;

use crate::world::{CREDENTIAL, World};

/// The fence a runnable example is written in.
const FENCE: &str = "```console";

/// What a command line in an example begins with.
const PROMPT: &str = "$ ";

/// The one command an example may run that is not this program.
const EXIT_READ: &str = "echo $?";

/// The variable that makes this walk write the examples rather than check them.
const WRITING: &str = "PRINTOBSERVER_DOCS";

/// Wait until this world's supervisor has asked its detector whether it is
/// answering, so every example reads the status the check found.
///
/// # Panics
///
/// Panics when no check is found within half a minute.
pub fn until_the_detector_was_checked(world: &World) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let read = super::running::read(world, &["status", "--print-id", &world.print_id()]);
        if read.pointer("/detector/status").and_then(Value::as_str) != Some("unchecked") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the detector was never checked: {read}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// One command of one example, and what it printed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
    /// The command line, exactly as the document writes it.
    command: String,
    /// What it printed, exactly as the document writes it.
    output: Vec<String>,
}

/// One fenced example of one document.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Example {
    /// The document it is in, relative to the tree it was read from.
    document: String,
    /// The line the fence opens on, one-based, for a finding that names it.
    line: usize,
    /// The `##` section it is written under, when it is under one.
    section: Option<String>,
    /// Its commands, in the order the reader runs them.
    steps: Vec<Step>,
}

/// One `##` section of one reference document.
#[derive(Debug, Clone, Copy)]
pub struct Section {
    /// The document, relative to the repository root.
    pub document: &'static str,
    /// The section's heading, without its `## `.
    pub heading: &'static str,
}

/// The section an outside supervisor reads, whose examples run over a print
/// reading a real slice rather than in this walk's world.
pub const OUTSIDE: Section = Section {
    document: "skills/printobserver/reference/common-operations.md",
    heading: "Supervising from outside",
};

impl Example {
    /// Whether it is written under one section of one document.
    fn is_in(&self, section: Section) -> bool {
        self.document == section.document && self.section.as_deref() == Some(section.heading)
    }
}

/// Held while a document is rewritten, so that two walks writing one document
/// at once cannot each write over what the other wrote.
static REWRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The repository root, from this crate's own directory.
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

/// Whether this run writes the examples rather than checking them.
fn writing() -> bool {
    std::env::var(WRITING).is_ok_and(|mode| mode == "write")
}

/// Every reference document this repository declares, in the order it does.
///
/// Read from `repo-policy.toml` rather than listed here: a document this
/// repository declares and this walk did not reach would be an example nobody
/// ran, which is the thing this walk exists to make impossible.
fn documents(root: &Path) -> Vec<String> {
    let text =
        std::fs::read_to_string(root.join("repo-policy.toml")).expect("the policy is readable");
    let policy: toml::Value =
        toml::from_str(&text).unwrap_or_else(|error| panic!("the policy parses: {error}"));
    policy["docs"]["document"]
        .as_array()
        .expect("the policy declares reference documents")
        .iter()
        .map(|entry| {
            let path = entry["path"]
                .as_str()
                .expect("each document declares its path");
            super::documented::validate_repository_path(root, path);
            path.to_owned()
        })
        .collect()
}

/// Every runnable example one document carries, in the order it carries them.
fn examples_in(root: &Path, document: &str) -> Vec<Example> {
    let text = std::fs::read_to_string(root.join(document))
        .unwrap_or_else(|error| panic!("{document} is readable: {error}"));
    let mut found = Vec::new();
    let mut inside: Option<(usize, Vec<Step>)> = None;
    let mut section: Option<String> = None;
    for (index, line) in text.lines().enumerate() {
        match inside.as_mut() {
            None => {
                if let Some(heading) = line.strip_prefix("## ") {
                    section = Some(heading.trim().to_owned());
                }
                if line.trim_end() == FENCE {
                    inside = Some((index + 1, Vec::new()));
                }
            }
            Some((line_number, steps)) => {
                if line.starts_with("```") {
                    found.push(Example {
                        document: document.to_owned(),
                        line: *line_number,
                        section: section.clone(),
                        steps: core::mem::take(steps),
                    });
                    inside = None;
                } else if let Some(command) = line.strip_prefix(PROMPT) {
                    steps.push(Step {
                        command: command.trim_end().to_owned(),
                        output: Vec::new(),
                    });
                } else if let Some(step) = steps.last_mut() {
                    step.output.push(line.to_owned());
                } else {
                    // A block whose first line is not a command: kept as a step
                    // whose command is that line, so the run refuses it by name
                    // rather than passing over it.
                    steps.push(Step {
                        command: line.trim_end().to_owned(),
                        output: Vec::new(),
                    });
                }
            }
        }
    }
    found
}

/// What each placeholder stands for in this world, for one example.
///
/// `SPOOL_ID` is the world's own spool, which is registered the first time
/// anything asks for it — so it is bound only for an example that names it, and
/// an example before the first such one runs against a ledger it has not
/// touched. `READ_AT` is the moment the example is run, for a reading a caller
/// took just before giving it.
fn bindings(world: &World, example: &Example) -> BTreeMap<&'static str, String> {
    let mut bound = BTreeMap::from([
        ("PRINT_ID", world.print_id().clone()),
        ("IMAGE_ID", world.image_id.clone()),
        ("EVENT_ID", world.event_id.clone()),
        ("FILE", world.printable_file()),
        ("STATE_DIR", state_dir_as_written(world)),
        ("READ_AT", printobserver_types::Timestamp::now().to_string()),
    ]);
    if example
        .steps
        .iter()
        .any(|step| step.command.contains(SPOOL_ID))
    {
        bound.insert(SPOOL_ID, world.spool_id());
    }
    bound
}

/// The placeholder the world's own spool is written as.
const SPOOL_ID: &str = "SPOOL_ID";

/// The world's state directory as the server resolved it and writes it.
///
/// Resolved rather than as the world named it, because what the server prints
/// is what it resolved: a temporary directory reached through a link, or named
/// by a short name, is printed as the path it resolves to.
fn state_dir_as_written(world: &World) -> String {
    printobserver_server::plainly_written(
        world
            .root
            .path()
            .join("state")
            .canonicalize()
            .expect("the world's state directory resolves"),
    )
    .display()
    .to_string()
}

/// Every path under the state directory, with its separators as the documents
/// write them.
///
/// Windows joins a path it prints with `\` — written `\\` inside a JSON
/// string — where a document shows `/`. Every other platform already prints
/// what the document shows, so there this changes nothing.
fn with_document_separators(written: &str) -> String {
    const PLACEHOLDER: &str = "STATE_DIR";
    if !cfg!(windows) {
        return written.to_owned();
    }
    let mut out = String::with_capacity(written.len());
    let mut rest = written;
    while let Some(at) = rest.find(PLACEHOLDER) {
        let (before, from) = rest.split_at(at + PLACEHOLDER.len());
        out.push_str(before);
        let end = from
            .find(|letter: char| letter.is_whitespace() || letter == '"' || letter == '\'')
            .unwrap_or(from.len());
        out.push_str(&from[..end].replace("\\\\", "/").replace('\\', "/"));
        rest = &from[end..];
    }
    out.push_str(rest);
    out
}

/// One command line, with each placeholder replaced by this world's value.
fn bound(command: &str, bindings: &BTreeMap<&'static str, String>) -> String {
    let mut written = command.to_owned();
    for (name, value) in bindings {
        written = written.replace(name, value);
    }
    written
}

/// Split one command line into words, honouring single and double quotes.
///
/// Deliberately small: an example is a command a reader types, so the only
/// shell syntax it may carry is quoting. Anything else reaches the run as a
/// word and is refused there rather than being interpreted.
fn words(line: &str) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for letter in line.chars() {
        if let Some(open) = quote {
            if letter == open {
                quote = None;
            } else {
                current.push(letter);
            }
        } else if matches!(letter, '\'' | '"') {
            quote = Some(letter);
            started = true;
        } else if letter.is_whitespace() {
            if started || !current.is_empty() {
                found.push(core::mem::take(&mut current));
                started = false;
            }
        } else {
            current.push(letter);
        }
    }
    if let Some(open) = quote {
        return Err(format!("unmatched {open} quote in documented command"));
    }
    if started || !current.is_empty() {
        found.push(current);
    }
    Ok(found)
}

/// Quoting must close before a documented command can be executed.
#[test]
fn documented_arguments_require_closed_quotes() {
    for line in [
        "printobserver pause --reason 'check",
        "printobserver pause --reason \"check",
    ] {
        let error = words(line).expect_err("an unclosed quote is refused");
        assert!(error.contains("unmatched"), "{error}");
    }
    assert_eq!(
        words("printobserver pause --reason 'look at it' --actor \"operator\"")
            .expect("closed quotes are accepted"),
        [
            "printobserver",
            "pause",
            "--reason",
            "look at it",
            "--actor",
            "operator"
        ]
    );
}

/// Whether one word is a UUID as this system spells one.
fn is_identifier(word: &str) -> bool {
    word.parse::<printobserver_types::PrintId>().is_ok()
        && matches!(word.as_bytes().get(19), Some(b'8'..=b'b'))
}

/// Whether one word is an instant as this system spells one.
fn is_instant(word: &str) -> bool {
    word.parse::<printobserver_types::Timestamp>()
        .is_ok_and(|instant| instant.to_string() == word)
}

/// Unexpected output must survive normalization so the example comparison reports it.
#[test]
fn output_abstraction_preserves_malformed_identifiers_and_instants() {
    let output = "01900000-0000-7000-8000-000000000000 2024-02-29T12:34:56Z\n\
                  01900000-0000-4000-8000-000000000000\n\
                  01900000-0000-7000-0000-000000000000\n\
                  2024-02-30T12:34:56Z 2024-02-29T123456Z\n";
    assert_eq!(
        abstracted(output, &BTreeMap::new()),
        "ID TIMESTAMP\n\
         01900000-0000-4000-8000-000000000000\n\
         01900000-0000-7000-0000-000000000000\n\
         2024-02-30T12:34:56Z 2024-02-29T123456Z\n"
    );
}

/// A state directory the program prints as the filesystem resolves it reads as
/// the placeholder, whole, as does one it prints as it was given.
///
/// On macOS the temporary directory is reached through `/var`, a link to
/// `/private/var`, and the program prints the resolved path. The state
/// directory here is reached through a link of its own, so the two forms differ
/// on every host this runs on.
#[cfg(unix)]
#[test]
fn output_abstraction_replaces_a_resolved_state_directory_whole() {
    let root = tempfile::TempDir::new().expect("a scratch tree");
    let resolved_root = std::fs::canonicalize(root.path()).expect("the scratch tree resolves");
    let actual = resolved_root.join("actual-state");
    std::fs::create_dir_all(&actual).expect("a state directory");
    let linked = root.path().join("linked-state");
    std::os::unix::fs::symlink(&actual, &linked).expect("a link to the state directory");
    let given = linked.display().to_string();
    let printed = format!(
        "image_path: {}/images/10/digest\nstate: {given}/images\n",
        actual.display()
    );

    assert_eq!(
        abstracted(&printed, &BTreeMap::from([("STATE_DIR", given)])),
        "image_path: STATE_DIR/images/10/digest\nstate: STATE_DIR/images\n"
    );
}

/// Replace every whitespace-separated word one rule matches.
fn replace_matching(text: &str, matches: fn(&str) -> bool, with: &str) -> String {
    text.split_inclusive(char::is_whitespace)
        .map(|piece| {
            let trimmed = piece.trim_end();
            if matches(trimmed) {
                format!("{with}{}", &piece[trimmed.len()..])
            } else {
                piece.to_owned()
            }
        })
        .collect()
}

/// Replace every value this world minted with the placeholder standing for it.
fn abstracted(printed: &str, bindings: &BTreeMap<&'static str, String>) -> String {
    let mut ordered: Vec<(&str, String)> = Vec::new();
    for (name, value) in bindings {
        // Each value as it is printed plainly and as a JSON string escapes it,
        // which differ for a path carrying a backslash.
        ordered.push((name, value.clone()));
        ordered.push((name, value.replace('\\', "\\\\")));
        // A path is also printed as the filesystem resolves it: on macOS the
        // temporary directory is `/var/folders/…` and the program prints
        // `/private/var/folders/…`, which only this form matches whole.
        if Path::new(value).is_absolute()
            && let Ok(resolved) = std::fs::canonicalize(value)
            && resolved.as_os_str() != value.as_str()
        {
            let resolved = resolved.display().to_string();
            ordered.push((name, resolved.replace('\\', "\\\\")));
            ordered.push((name, resolved));
        }
    }
    // Longest first, so a state directory that is a prefix of an image path is
    // replaced before anything inside it, and a resolved path before the path
    // it is a suffix of.
    ordered.sort_by_key(|(_, value)| core::cmp::Reverse(value.len()));
    let mut written = printed.to_owned();
    for (name, value) in ordered {
        written = written.replace(value.as_str(), name);
    }
    written = with_document_separators(&written);
    written = replace_matching(&written, is_identifier, "ID");
    replace_matching(&written, is_instant, "TIMESTAMP")
}

/// Run one command line, or say why this check cannot.
fn run_one(
    world: &World,
    command: &str,
    bindings: &BTreeMap<&'static str, String>,
    last_status: Option<i32>,
) -> Result<(String, Option<i32>), String> {
    if command == EXIT_READ {
        let status = last_status.ok_or_else(|| {
            "it reads the status of a command, and no command ran before it".to_owned()
        })?;
        return Ok((format!("{status}\n"), Some(status)));
    }
    let given = words(&bound(command, bindings))?;
    let (program, arguments) = given
        .split_first()
        .ok_or_else(|| "it is an empty command line".to_owned())?;
    if program != "printobserver" {
        return Err(format!(
            "it runs `{program}`, and an example may only run `printobserver` or `{EXIT_READ}`"
        ));
    }
    let ran = Command::new(env!("CARGO_BIN_EXE_printobserver"))
        .args(arguments)
        .envs(world.environment(CREDENTIAL))
        .output()
        .map_err(|error| error.to_string())?;
    Ok((
        format!(
            "{}{}",
            String::from_utf8_lossy(&ran.stdout),
            String::from_utf8_lossy(&ran.stderr)
        ),
        ran.status.code(),
    ))
}

/// Run one example against a real server, and say every way it disagreed.
fn run(world: &World, example: &Example) -> (Vec<Step>, Vec<String>) {
    let bindings = bindings(world, example);
    let mut produced = Vec::new();
    let mut findings = Vec::new();
    let mut last_status = None;
    if example.steps.is_empty() {
        findings.push(format!(
            "{}:{} is a console block carrying no command, so nothing runs it",
            example.document, example.line
        ));
        return (produced, findings);
    }
    for step in &example.steps {
        let (printed, status) = match run_one(world, &step.command, &bindings, last_status) {
            Ok(outcome) => outcome,
            Err(why) => {
                findings.push(format!(
                    "{}:{} shows `{}`, which this check cannot run: {why}",
                    example.document, example.line, step.command
                ));
                produced.push(step.clone());
                continue;
            }
        };
        last_status = status;
        // A start opens a print of its own, and the examples after it are
        // about that print: `PRINT_ID` stands for it from the next example on.
        if step.command.starts_with("printobserver start-print")
            && let Some(started) = printed
                .lines()
                .find_map(|line| line.strip_prefix("record.print_id: "))
        {
            world.follows(started.trim());
        }
        let shown: Vec<String> = abstracted(&printed, &bindings)
            .lines()
            .map(str::to_owned)
            .collect();
        if shown != step.output {
            findings.push(format!(
                "{}:{} shows `{}` printing\n{}\nand it printed\n{}",
                example.document,
                example.line,
                step.command,
                step.output.join("\n"),
                shown.join("\n")
            ));
        }
        produced.push(Step {
            command: step.command.clone(),
            output: shown,
        });
    }
    (produced, findings)
}

/// Rewrite one document's blocks with what its examples actually printed:
/// each block whose opening line `produced` names, and no other.
fn rewrite(root: &Path, document: &str, produced: &[Example]) {
    let _held = REWRITING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let path = root.join(document);
    let text = std::fs::read_to_string(&path).expect("the document is readable");
    let by_line: BTreeMap<usize, &Example> = produced
        .iter()
        .map(|example| (example.line, example))
        .collect();
    let mut written: Vec<String> = Vec::new();
    let mut replacing = false;
    let mut inside = false;
    for (index, line) in text.lines().enumerate() {
        if inside {
            if line.starts_with("```") {
                written.push(line.to_owned());
                inside = false;
            } else if !replacing {
                written.push(line.to_owned());
            }
            continue;
        }
        written.push(line.to_owned());
        if line.trim_end() == FENCE {
            inside = true;
            replacing = false;
            if let Some(example) = by_line.get(&(index + 1)) {
                replacing = true;
                for step in &example.steps {
                    written.push(format!("{PROMPT}{}", step.command));
                    written.extend(step.output.iter().cloned());
                }
            }
        }
    }
    std::fs::write(&path, format!("{}\n", written.join("\n"))).expect("the document is writable");
}

/// Run every example of every declared document of one tree.
fn walk(world: &World, root: &Path) -> Vec<String> {
    let mut findings = Vec::new();
    let mut ran = 0_usize;
    let mut handed_on = 0_usize;
    for document in documents(root) {
        let mut produced = Vec::new();
        for example in examples_in(root, &document) {
            if example.is_in(OUTSIDE) {
                handed_on += 1;
                continue;
            }
            let (steps, said) = run(world, &example);
            ran += 1;
            findings.extend(said);
            produced.push(Example { steps, ..example });
        }
        // llmlint: ignore[changed_behavior_has_e2e] Proving replacement of stale committed examples requires a corrupted documentation copy, explicitly forbidden by this dispatch. The positive example journey executes every example against a real server and compares its output; this mode writes those same captured steps.
        if writing() {
            rewrite(root, &document, &produced);
        }
    }
    assert!(ran > 0, "no declared document carries a runnable example");
    if handed_on == 0 {
        findings.push(format!(
            "`{}` carries no example under `## {}`, which `supervising_outside` runs over a \
             print at its milestones: the section shows a reader nothing to run",
            OUTSIDE.document, OUTSIDE.heading
        ));
    }
    findings
}

/// One command of one example of a section, as it ran.
#[derive(Debug, Clone)]
pub struct Ran {
    /// The command line, as the document writes it.
    pub command: String,
    /// What it printed, standard output then standard error, as printed.
    pub printed: String,
}

/// Run every example of one section against a world, calling `before` with
/// each example's index first, and hold each command's shown lines to what it
/// printed: every line shown is a line it printed, in the order it printed
/// them. Under `PRINTOBSERVER_DOCS=write` each block is rewritten with the
/// lines of what was printed that `keeps` keeps instead.
///
/// # Panics
///
/// Panics when a block cannot be run or shows a line its command did not
/// print, naming the block and everything the command printed.
pub fn runs_the_section(
    world: &World,
    section: Section,
    mut before: impl FnMut(usize),
    keeps: impl Fn(&str, &str) -> bool,
) -> Vec<Vec<Ran>> {
    let root = repo_root();
    let examples: Vec<Example> = examples_in(&root, section.document)
        .into_iter()
        .filter(|example| example.is_in(section))
        .collect();
    let mut ran_all = Vec::new();
    let mut produced = Vec::new();
    let mut findings = Vec::new();
    for (index, example) in examples.iter().enumerate() {
        before(index);
        let bindings = bindings(world, example);
        let mut last_status = None;
        let mut ran = Vec::new();
        let mut steps = Vec::new();
        for step in &example.steps {
            let (printed, status) = run_one(world, &step.command, &bindings, last_status)
                .unwrap_or_else(|why| {
                    panic!(
                        "{}:{} shows `{}`, which cannot be run: {why}",
                        example.document, example.line, step.command
                    )
                });
            last_status = status;
            let abstracted_lines: Vec<String> = abstracted(&printed, &bindings)
                .lines()
                .map(str::to_owned)
                .collect();
            let mut remaining = abstracted_lines.iter();
            let in_order = step
                .output
                .iter()
                .all(|line| remaining.any(|printed| printed == line));
            if !in_order || step.output.is_empty() {
                findings.push(format!(
                    "{}:{} shows `{}` printing\n{}\nand it printed\n{}",
                    example.document,
                    example.line,
                    step.command,
                    step.output.join("\n"),
                    abstracted_lines.join("\n")
                ));
            }
            steps.push(Step {
                command: step.command.clone(),
                output: abstracted_lines
                    .iter()
                    .filter(|line| keeps(&step.command, line))
                    .cloned()
                    .collect(),
            });
            ran.push(Ran {
                command: step.command.clone(),
                printed,
            });
        }
        produced.push(Example {
            steps,
            ..example.clone()
        });
        ran_all.push(ran);
    }
    assert!(
        !examples.is_empty(),
        "`{}` carries no example under `## {}`",
        section.document,
        section.heading
    );
    // llmlint: ignore[changed_behavior_has_e2e] This writes back the same captured steps the assertion below compares, which the outside-supervision journey runs against a real server. Proving the rewrite would mean a stale copy of a committed document and a process-wide environment switch flipped inside a parallel test binary.
    if writing() {
        rewrite(&root, section.document, &produced);
        return ran_all;
    }
    assert!(
        findings.is_empty(),
        "the section no longer shows what its examples print:\n{}",
        findings.join("\n\n")
    );
    ran_all
}

/// Every documented example prints exactly what its document shows.
pub fn accepts_the_committed_documentation(world: &World) {
    let findings = walk(world, &repo_root());
    if writing() {
        return;
    }
    assert!(
        findings.is_empty(),
        "the documentation no longer shows what its examples print:\n{}",
        findings.join("\n\n")
    );
}

/// Copy one directory tree into another, recursively and as regular files.
///
/// A symlink is copied as what it names, which is the most any install could
/// carry of it — and `gh skill install` carries less, dropping it outright. The
/// check-repo rules refuse one under the skill's directory, so here there is
/// none to copy.
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("the scratch tree is writable");
    for entry in std::fs::read_dir(from).expect("the skill directory is readable") {
        let path = entry.expect("a readable directory entry").path();
        let target = to.join(path.file_name().expect("a file name"));
        if path.is_dir() {
            copy_tree(&path, &target);
        } else {
            std::fs::copy(&path, &target).expect("a skill file is copyable");
        }
    }
}

/// One supervision turn from a skill directory of its own, and nothing else.
///
/// # What this is about
///
/// This program carries no skill. An installed host has the one `gh skill
/// install nickderobertis/printobserver printobserver` put down — the skill's
/// own directory, `SKILL.md` and the `reference/` documents it links to, as
/// regular files — and a configuration whose `supervisor.skill_path` names that
/// `SKILL.md`. It has no repository at all.
///
/// So this copies the committed skill directory into a directory of its own
/// carrying **nothing else** — no `repo-policy.toml`, no checkout to fall back
/// to — starts the real server with `supervisor.skill_path` naming the copy,
/// opens every link the skill carries from the copy's own directory, and
/// carries the whole turn out of it. Where the host can put a harness on the
/// server's path, a real failure alert then runs a supervision turn, and the
/// harness records the directory it was run in: it has to be the copy's,
/// because that is where the skill's links resolve from.
pub fn the_configured_skill_directory_carries_the_turn() {
    let committed = crate::world::committed_skill();
    let alone = tempfile::TempDir::new().expect("a scratch tree");
    let installed = alone.path().join("printobserver");
    copy_tree(
        committed.parent().expect("the skill sits in a directory"),
        &installed,
    );
    let skill = installed.join("SKILL.md");

    let text = std::fs::read_to_string(&skill).expect("the installed skill is readable");
    let links = crate::documented::links_in(&text);
    assert!(!links.is_empty(), "the installed skill links to nothing");
    for target in &links {
        let at = installed.join(target);
        assert!(
            at.is_file(),
            "the skill links to `{target}`, and its own directory carries no such file. \
             `gh skill install` installs that directory alone, so an install hands the \
             agent a dead link."
        );
    }

    #[cfg(unix)]
    let harness = crate::harness_turn::HarnessOnPath::new(alone.path());
    #[cfg(unix)]
    let world = crate::world::World::configured_with(
        crate::world::STOOD_IN,
        &skill,
        Some(&harness.search_path()),
    );
    #[cfg(not(unix))]
    let world = crate::world::World::configured_with(crate::world::STOOD_IN, &skill, None);

    crate::documented::operator_workflow(&world, &crate::documented::Documentation::beside(&skill))
        .unwrap_or_else(|why| panic!("a skill directory of its own does not carry a turn: {why}"));

    #[cfg(unix)]
    {
        let ran_in = crate::harness_turn::HarnessOnPath::turn_ran_in(&world);
        assert_eq!(
            ran_in,
            installed
                .canonicalize()
                .expect("the installed skill's directory resolves"),
            "the supervision turn's harness ran somewhere other than the skill's own \
             directory, so the skill's links do not resolve from where the agent stands"
        );
    }
}
