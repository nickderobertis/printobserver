//! A first start names no print, and a start naming something that is no print
//! is refused saying what to pass, against a real supervisor the server command
//! started.
//!
//! A start with no print open opens a print of its own, so the operator — or
//! the operator's agent — starting a first print has no print to name. The
//! program mints the identifier the call is made under, and the answer names
//! the print the job runs under, which is the one `prints` lists and the one to
//! act on next.

use printobserver_types::PrintId;
use printobserver_types::serde_json::Value;

use crate::machine::Reports;
use crate::walk::manifest_of;
use crate::world::World;

use super::running;

/// Why the operator starts the print.
const REASON: &str = "the camera's frame shows a clear bed and the sheet the file is sliced for";

/// The values a start takes beside its print, each override given so the
/// start is refused for nothing but what the journey asks about.
fn start(world: &World, print: Option<&str>) -> crate::traced::Ran {
    let file = world.printable_file();
    start_under(world, print, &manifest_of("start-print", 1.3, &file))
}

/// A start of this world's printable file under `manifest`.
fn start_under(world: &World, print: Option<&str>, manifest: &Value) -> crate::traced::Ran {
    let file = world.printable_file();
    let manifest = manifest.to_string();
    let mut asked = vec!["start-print"];
    if let Some(print) = print {
        asked.extend(["--print-id", print]);
    }
    asked.extend([
        "--actor",
        "operator",
        "--reason",
        REASON,
        "--file-name",
        &file,
        "--manifest",
        &manifest,
        "--override-filament-check",
        "true",
        "--override-material-check",
        "true",
        "--override-sheet-check",
        "true",
        "--json",
    ]);
    running::command(world, &asked)
}

/// A start naming no print id starts the print under one this program minted,
/// and its answer names the print `prints` then lists; a start naming
/// something that is no print id is refused, saying what to pass.
pub fn a_first_start_names_no_print(world: &World) {
    world.wants(Reports::Operational);
    for named in ["new", "00000000-0000-0000-0000-000000000000"] {
        let refused = start(world, Some(named));
        assert_ne!(refused.code, Some(0), "a start naming `{named}` went ahead");
        let said = refused.said();
        assert!(
            said.contains("printobserver prints") && said.contains("may name none"),
            "a start naming `{named}` was refused without saying what to pass: {said}"
        );
    }

    let started = start(world, None);
    assert_eq!(
        started.code,
        Some(0),
        "a start naming no print did not start: {}",
        started.said()
    );
    let answer: Value =
        printobserver_types::serde_json::from_str(&started.out).unwrap_or_else(|error| {
            panic!("the start answered no document ({error}): {}", started.out)
        });
    let print = answer["record"]["print_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the start's answer names no print: {answer:#}"));
    print
        .parse::<PrintId>()
        .unwrap_or_else(|error| panic!("the start's answer names no print id: {error}"));
    let listed = running::read(world, &["prints"]);
    assert_eq!(
        listed["active"], print,
        "the print the start answered is not the one `prints` lists: {listed:#}"
    );
}

/// A start whose manifest leaves out a field a manifest must carry is refused,
/// and what this program prints names that field, so whoever asked can send
/// the start again whole rather than read the supervisor as broken.
pub fn a_start_missing_a_manifest_field_names_it(world: &World) {
    world.wants(Reports::Operational);
    let mut manifest = manifest_of("start-print", 1.3, &world.printable_file());
    let fields = manifest
        .as_object_mut()
        .unwrap_or_else(|| panic!("a manifest is a document"));
    for left_out in ["slicer_profile", "allowed", "metadata"] {
        fields.remove(left_out);
    }

    let refused = start_under(world, None, &manifest);
    assert_ne!(
        refused.code,
        Some(0),
        "a start with half a manifest went ahead"
    );
    let said = refused.said();
    assert!(
        said.contains("slicer_profile"),
        "a start whose manifest lacks `slicer_profile` was refused without naming it: {said}"
    );
    assert!(
        !said.contains("cannot read"),
        "the refusal of a start missing a manifest field reached the program unreadable: {said}"
    );
    let listed = running::read(world, &["prints"]);
    assert!(
        listed["active"].is_null(),
        "a refused start left a print open: {listed:#}"
    );
}

/// A start while a print is open is refused as a start against that print is,
/// whether it names that print, names none or names a print no record holds:
/// the answer is recorded against the open print and says what refused it,
/// rather than a store failure over a print that does not exist.
pub fn a_start_while_a_print_is_open_is_refused_against_it(world: &World) {
    world.wants(Reports::Operational);
    let first = start(world, None);
    assert_eq!(
        first.code,
        Some(0),
        "the first start did not start: {}",
        first.said()
    );
    world.wants(Reports::Printing);
    let open = running::read(world, &["prints"])["active"]
        .as_str()
        .unwrap_or_else(|| panic!("the started print is not listed open"))
        .to_owned();

    let answer_of = |ran: &crate::traced::Ran| -> Value {
        printobserver_types::serde_json::from_str(&ran.out).unwrap_or_else(|error| {
            panic!("the start answered no document ({error}): {}", ran.said())
        })
    };
    let against_open = start(world, Some(&open));
    assert_ne!(against_open.code, Some(0), "a second start went ahead");
    let refused_as = answer_of(&against_open)["record"]["decision"].clone();
    assert!(
        !refused_as.is_null(),
        "the start naming the open print was refused with no decision: {}",
        against_open.said()
    );

    let unrecorded = PrintId::new().to_string();
    for (named, ran) in [
        ("no print", start(world, None)),
        ("a print no record holds", start(world, Some(&unrecorded))),
    ] {
        let said = ran.said();
        assert_eq!(
            ran.code, against_open.code,
            "a start naming {named} exited otherwise than one naming the open print: {said}"
        );
        assert!(
            !said.contains("store failed"),
            "a start naming {named} reached the store over a print that does not exist: {said}"
        );
        let answer = answer_of(&ran);
        assert_eq!(
            answer["record"]["print_id"], open,
            "a start naming {named} was recorded against another print than the open one: {answer:#}"
        );
        assert_eq!(
            answer["record"]["decision"], refused_as,
            "a start naming {named} was refused in other words than one naming the open print: {answer:#}"
        );
    }
}
