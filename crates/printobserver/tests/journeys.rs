//! Every client command, against a real supervisor the server command started.
//!
//! # What each run is held to
//!
//! Every invocation of the cross-product carries all of it: the request the
//! server received is the one that command is supposed to make **carrying the
//! caller's own values**, the effect is confirmed by reading it back through
//! this same surface with those same values in the record, and the process
//! tree connected to no endpoint but the configured one. Three assertions on
//! the same run rather than one chosen invocation per command, because an
//! alternate input form that sent the wrong request would otherwise pass for
//! having been driven only against the destination.
//!
//! # Every assertion here is proven to bite
//!
//! `tests/journeys/tainting.rs` drives this program with one defect in it —
//! substituting a value, substituting a reason, connecting to the machine
//! directly, connecting only under one combination of options, and putting
//! image bytes in the output — through these same assertions, and each is
//! refused. A tier whose assertions cannot catch a violation is a tier nobody
//! has proven catches one.
//!
//! What is on the far side of the printer port here is a socket rather than a
//! printer, which is the one thing this tier does not have for real and is what
//! lets it run in every gate. `tests/integration.rs` runs the same walk over
//! the `OctoPrint` `just octoprint-up` provisioned.

#[path = "support/announced.rs"]
mod announced;
#[cfg(unix)]
#[path = "journeys/checking_harness.rs"]
mod checking_harness;
#[cfg(unix)]
#[path = "support/harness.rs"]
mod harness;
#[cfg(unix)]
#[path = "journeys/harness_turn.rs"]
mod harness_turn;
#[path = "support/host.rs"]
mod host;
#[path = "support/machine.rs"]
mod machine;
#[path = "support/obico.rs"]
mod obico;
#[path = "support/proxy.rs"]
mod proxy;
#[path = "support/scripted.rs"]
mod scripted;
#[path = "support/slicing.rs"]
mod slicing;
#[path = "support/standalone.rs"]
mod standalone;
#[path = "support/traced.rs"]
mod traced;
#[path = "support/walk.rs"]
mod walk;
#[cfg(unix)]
#[path = "journeys/watching.rs"]
mod watching;
#[path = "support/world.rs"]
mod world;

#[path = "journeys/announcing.rs"]
mod announcing;
#[path = "journeys/answers.rs"]
mod answers;
#[path = "journeys/bed_clearing.rs"]
mod bed_clearing;
#[path = "journeys/camera_checking.rs"]
mod camera_checking;
#[path = "journeys/carrying.rs"]
mod carrying;
#[path = "journeys/closing.rs"]
mod closing;
#[path = "journeys/colour_changing.rs"]
mod colour_changing;
#[path = "journeys/confirming.rs"]
mod confirming;
#[path = "journeys/contexting.rs"]
mod contexting;
#[path = "journeys/detector_checking.rs"]
mod detector_checking;
#[path = "journeys/documented.rs"]
mod documented;
#[path = "journeys/documenting.rs"]
mod documenting;
#[path = "journeys/durations.rs"]
mod durations;
#[path = "journeys/failures.rs"]
mod failures;
#[path = "journeys/falling_back.rs"]
mod falling_back;
#[path = "journeys/finding.rs"]
mod finding;
#[path = "journeys/first_starting.rs"]
mod first_starting;
#[path = "journeys/formats.rs"]
mod formats;
#[path = "journeys/looking.rs"]
mod looking;
#[path = "journeys/materializing.rs"]
mod materializing;
#[path = "journeys/pairing.rs"]
mod pairing;
#[path = "journeys/rechecking.rs"]
mod rechecking;
#[path = "journeys/redaction.rs"]
mod redaction;
#[path = "journeys/running.rs"]
mod running;
#[path = "journeys/serving.rs"]
mod serving;
#[path = "journeys/spooling.rs"]
mod spooling;
#[path = "journeys/starting.rs"]
mod starting;
#[path = "journeys/streaming.rs"]
mod streaming;
#[path = "journeys/supervising_outside.rs"]
mod supervising_outside;
#[path = "journeys/tainting.rs"]
mod tainting;
#[path = "journeys/tier.rs"]
mod tier;
#[cfg(unix)]
#[path = "journeys/turn_images.rs"]
mod turn_images;
#[path = "support/unreachable.rs"]
mod unreachable;
#[path = "journeys/upgrading.rs"]
mod upgrading;

use world::World;

/// The tier's walk and the journeys after it, over one supervisor.
///
/// One world rather than one per journey: the supervisor is a process and the
/// store is a file, and starting sixteen of each to walk sixteen commands would
/// spend the tier's time on process startup rather than on what it proves. The
/// three tests after it are the tier's longest journeys, each over a world of
/// its own so that they run beside this one rather than after it.
#[test]
fn every_client_command_is_proven_against_a_real_supervisor() {
    let world = World::open(world::STOOD_IN);

    tier::run(&world, tier::WALK);
}

/// Every assertion the tier makes refuses the defect it is about, driven over
/// the tainted variant of this program.
#[test]
fn every_assertion_of_the_tier_refuses_the_defect_it_is_about() {
    let world = World::open(world::STOOD_IN);

    tier::run(&world, tier::DEFECTS);
}

/// Every adjustment the tier drives is a bounded intervention that puts the
/// prior value back.
#[test]
fn every_adjustment_of_the_tier_is_a_bounded_intervention() {
    let world = World::open(world::STOOD_IN);

    tier::run(&world, tier::INTERVENTIONS);
}

/// No run of the tier's walk prints the credential it authenticated with.
#[test]
fn no_run_of_the_tiers_walk_prints_the_credential() {
    let world = World::open(world::STOOD_IN);

    tier::run(&world, tier::CREDENTIAL);
}

/// An operator closes a record printobserver left open, and every close the
/// record might still be live for is refused.
///
/// A world of its own, because the journey ends the print every other journey
/// here acts on.
#[test]
fn an_operator_closes_a_record_left_open() {
    let world = World::open(world::HOLDING_TURNS);

    tier::run(&world, tier::CLOSING);
}

/// A record left open with the machine idle is ended by the operator's close,
/// not by the printer watch, however long after the close comes.
#[test]
fn a_record_left_open_past_a_default_poll_is_ended_by_its_close() {
    let world = World::open(world::STOOD_IN);

    tier::run(&world, tier::CLOSE_PAST_A_POLL);
}

/// A print started at the printer is found with `printobserver prints`, read
/// by the identifier that names, and joined by the first alert about it.
///
/// A world of its own, because the journey ends the print every other journey
/// here acts on.
#[test]
fn a_print_started_at_the_printer_is_found_and_joined_by_its_alert() {
    let world = World::open(world::STOOD_IN);

    finding::a_print_started_at_the_printer_is_found_read_and_joined_by_its_alert(&world);
}

/// An operator says once that the bed is clear, and recovery honours it until
/// the next print starts.
///
/// A world of its own, because the journey starts a print and leaves a word
/// recorded that every other journey's recovery would otherwise be decided on.
#[test]
fn the_operators_word_that_the_bed_is_clear_is_honoured_until_a_print_starts() {
    let world = World::open(world::STOOD_IN);

    bed_clearing::the_operators_word_is_honoured_until_a_print_starts(&world);
}

/// `printobserver recheck-camera` judges a print's camera again on a fresh
/// frame and sends the machine nothing, and every look says which image it
/// was shown and why.
///
/// A world of its own, whose machine runs a recorded print's slice under that
/// print's own stale calibration.
#[test]
fn a_recheck_judges_a_fresh_frame_and_each_look_says_which_image_and_why() {
    rechecking::a_recheck_judges_a_fresh_frame_and_each_look_says_which_image_and_why();
}

/// `printobserver status` says, for every reason a check of a print can fall
/// back to the plain camera frame for, that it has, the reason and its
/// message, in its labelled lines, its `--json` document and the supervisor's
/// own answer, and says nothing of it once the three-panel image is back.
///
/// A world per reason, over the healthy jar top's slice and the committed
/// calibration that draws on it unshifted.
#[test]
fn the_status_says_while_checks_are_shown_the_plain_frame_and_why() {
    falling_back::the_status_says_while_checks_are_shown_the_plain_frame_and_why();
}

/// `printobserver check-detector`, the first thing a freshly started
/// supervisor is asked with `Obico` configured and no printer named, finds the
/// one live printer `Obico` lists beside an archived one and answers ready on a
/// read of its record, sending the machine nothing and opening no print.
///
/// A supervisor of its own, over an empty store and an idle machine.
#[test]
fn check_detector_on_a_fresh_server_finds_the_only_live_obico_printer() {
    detector_checking::a_fresh_server_finds_the_only_live_printer_and_answers_ready();
}

/// `printobserver check-camera` answers `aligned` with a correction for every
/// empty-sheet frame as captured and for copies moved within the tolerance,
/// and `not_aligned` for every copy moved further, sending the machine
/// nothing, starting no turn, and recording every check.
///
/// A world of its own, whose idle machine's camera is the 2026-11-28 one.
#[test]
fn every_empty_sheet_is_checked_aligned_and_every_moved_copy_is_refused() {
    camera_checking::every_empty_sheet_is_checked_aligned_and_every_moved_copy_is_refused();
}

/// `printobserver check-camera` answers each reason it cannot say for, and
/// none asks for a calibration run.
#[test]
fn every_reason_a_check_cannot_say_is_answered_and_none_asks_for_a_calibration() {
    camera_checking::every_reason_a_check_cannot_say_is_answered_and_none_asks_for_a_calibration();
}

/// `printobserver check-camera` answers `aligned` for the print's frames with
/// the head over the part, each at its own height.
#[test]
fn the_prints_frames_with_the_head_over_the_part_are_checked_aligned() {
    camera_checking::the_prints_frames_with_the_head_over_the_part_are_aligned();
}

/// `printobserver start-print` is held to the camera check its manifest names.
#[test]
fn a_start_is_held_to_the_camera_check_it_names() {
    camera_checking::a_start_is_held_to_the_camera_check_it_names();
}

/// `printobserver status` renders the same fields both ways when a check of
/// the print is shown its first image between the two reads.
#[test]
fn status_parity_survives_a_check_landing_between_reads() {
    rechecking::status_parity_survives_a_check_landing_between_reads();
}

/// `printobserver recheck-camera` against a supervisor with no camera is
/// refused naming the setting to add, and sends the machine nothing.
///
/// A world of its own, configured with no camera at all.
#[test]
fn a_recheck_with_no_camera_configured_is_refused_naming_the_setting() {
    rechecking::a_recheck_with_no_camera_configured_is_refused_naming_the_setting();
}

/// A first start names no print and is made under one this program mints, and
/// a start naming something that is no print is refused saying what to pass.
///
/// A world of its own, because the journey starts the print every other
/// journey here would otherwise find open.
#[test]
fn a_first_start_names_no_print_and_a_wrong_one_is_refused_saying_what_to_pass() {
    let world = World::open(world::STOOD_IN);

    first_starting::a_first_start_names_no_print(&world);
}

/// A start while a print is open is refused against that print, whether it
/// names it, names none or names a print no record holds.
///
/// A world of its own, so the print it starts is the only one open.
#[test]
fn a_start_while_a_print_is_open_is_refused_against_that_print() {
    let world = World::open(world::STOOD_IN);

    first_starting::a_start_while_a_print_is_open_is_refused_against_it(&world);
}

/// A start whose manifest leaves out a required field is refused naming it.
///
/// A world of its own, so the print no start opened is the only one there is.
#[test]
fn a_start_whose_manifest_lacks_a_field_is_refused_naming_it() {
    let world = World::open(world::STOOD_IN);

    first_starting::a_start_missing_a_manifest_field_names_it(&world);
}

/// A turn reads a print's context, then only what came after the newest
/// event it read, through this program.
///
/// A world of its own, because the journey's adjustments are the only events
/// its reads are held to.
#[test]
fn a_context_read_since_an_event_answers_only_what_came_after_it() {
    let world = World::open(world::STOOD_IN);

    contexting::a_read_since_an_event_answers_only_what_came_after_it(&world);
}

/// An operator keeps the spool ledger through this program, and reads all of
/// it back through the same program.
///
/// A world of its own, because the journey's spools are the only ones the
/// assertions about the listing and the history are about.
#[test]
fn an_operator_keeps_the_spool_ledger_through_this_program() {
    let world = World::open(world::STOOD_IN);

    spooling::an_operator_keeps_the_ledger_through_this_program(&world);
}

/// Every refusal of the spool ledger is answered through this program with
/// its tagged cause, which an automation acts on without reading the message.
///
/// A world of its own, because the journey's spools are the only ones the
/// automation's listing is about.
#[test]
fn every_spool_refusal_is_answered_with_its_cause_through_this_program() {
    let world = World::open(world::STOOD_IN);

    spooling::every_spool_refusal_is_answered_with_its_cause(&world);
}

/// A supervisor of this build started over the store a published release
/// wrote migrates it, says what it changed, and reads every event that release
/// wrote through this program.
#[test]
fn a_store_a_published_release_wrote_is_migrated_and_still_reads() {
    upgrading::a_store_0_4_3_wrote_is_migrated_and_every_event_still_reads(world::STOOD_IN);
}

/// The listing opens with one line per spool, and a start the filament check
/// refuses says what to do about the spool or the file it was refused for.
///
/// A world of its own, whose starts wait a second for an analysis rather than
/// the five minutes a supervisor waits by default.
#[test]
fn the_listing_and_a_refused_start_say_what_each_spool_holds() {
    let world = World::configured(
        world::STOOD_IN,
        &world::committed_skill(),
        None,
        |document| {
            document["spools"] = printobserver_types::serde_json::json!({
                "analysis_wait_seconds": spooling::ANALYSIS_WAIT_S,
            });
        },
    );

    spooling::the_listing_and_the_start_say_what_each_spool_holds(&world);
}

/// A start naming no sheet is rejected, and each override gets a start past
/// its own check, through this program.
///
/// A world of its own, whose starts wait a second for an analysis rather than
/// the five minutes a supervisor waits by default, and whose spool is the
/// journey's alone.
#[test]
fn each_override_gets_a_start_past_its_own_check_through_this_program() {
    let world = World::configured(
        world::STOOD_IN,
        &world::committed_skill(),
        None,
        |document| {
            document["spools"] = printobserver_types::serde_json::json!({
                "analysis_wait_seconds": spooling::ANALYSIS_WAIT_S,
            });
        },
    );

    pairing::each_override_gets_a_start_past_its_own_check(&world);
}

/// `printobserver server` refuses a configuration granting the agent
/// `close_print`, naming the action, and serves nothing: closing a print record
/// is the operator's judgement that the print is over.
#[test]
fn a_configuration_granting_the_agent_close_print_is_refused_at_start() {
    let said = starting::refused_start(|document| {
        let agent = &mut document["safety"]["actions"]["agent"];
        *agent = printobserver_types::serde_json::json!(["pause", "close_print"]);
    });

    assert!(
        said.contains("close_print") && said.contains("agent") && said.contains("safety"),
        "the refusal does not name the action, the agent and where it is granted: {said}"
    );
}

/// `printobserver server` refuses a configuration granting the agent
/// `hold_setting`, naming the action, and serves nothing: keeping a setting is
/// what the operator holds against the agent.
#[test]
fn a_configuration_granting_the_agent_hold_setting_is_refused_at_start() {
    let said = starting::refused_start(|document| {
        let agent = &mut document["safety"]["actions"]["agent"];
        *agent = printobserver_types::serde_json::json!(["pause", "hold_setting"]);
    });

    assert!(
        said.contains("hold_setting") && said.contains("agent") && said.contains("safety"),
        "the refusal does not name the action, the agent and where it is granted: {said}"
    );
}

/// The recovery facts of a machine the tier stands in, every key stated.
fn recovery_facts() -> printobserver_types::serde_json::Value {
    printobserver_types::serde_json::json!({
        "away_from_bed": "z_plus",
        "max_z_mm": 200.0,
        "max_lift_mm": 50.0,
        "clearance_margin_mm": 5.0,
        "park_xy": [10.0, 200.0],
        "z_home_xy": [100.0, 100.0],
        "z_home_sweeps_bed": false,
    })
}

/// `printobserver server` refuses a configuration granting the agent
/// `recover_home_z`, or letting the agent's word count as clearance, naming
/// the key, and serves nothing: only a person at the machine can say the bed
/// is clear or the nozzle is.
#[test]
fn a_configuration_granting_the_agent_a_z_home_or_its_own_clearance_is_refused_at_start() {
    use printobserver_types::serde_json::json;
    for (grants, key, named) in [
        (
            json!({ "agent": ["recover_lift", "recover_home_z"] }),
            "policy.recovery.agent",
            "recover_home_z",
        ),
        (
            json!({ "asserting": ["operator", "agent"] }),
            "policy.recovery.asserting",
            "assert clearance",
        ),
        (
            json!({ "asserting": ["operator", "a-robot"] }),
            "policy.recovery.asserting",
            "\"a-robot\" is not an actor whose word can count",
        ),
    ] {
        let said = starting::refused_start(|document| {
            document["recovery"] = recovery_facts();
            document["policy"] = json!({ "recovery": grants });
        });
        assert!(
            said.contains(key) && said.contains(named),
            "the refusal does not name `{key}` and what it grants: {said}"
        );
    }
}

/// `printobserver server` refuses each recovery fact out of the range its key
/// admits, naming the key, and serves nothing.
#[test]
fn a_recovery_fact_out_of_range_is_refused_at_start_by_name() {
    use printobserver_types::serde_json::json;
    for (key, value) in [
        ("max_z_mm", json!(-10.0)),
        ("max_lift_mm", json!(0.0)),
        ("max_lift_mm", json!(250.0)),
        ("clearance_margin_mm", json!(-1.0)),
        ("park_xy", json!([10.0])),
        ("z_home_xy", json!([-1.0, 5.0])),
        ("away_from_bed", json!("up")),
    ] {
        let said = starting::refused_start(|document| {
            let mut facts = recovery_facts();
            facts[key] = value.clone();
            document["recovery"] = facts;
        });
        assert!(
            said.contains(&format!("recovery.{key}")),
            "the refusal of `{key}` = {value} does not name `recovery.{key}`: {said}"
        );
    }
}

/// `printobserver server` refuses a `[recovery]` table leaving out any fact
/// the machine has no default for, naming the key, and serves nothing: a
/// direction, a height, a park and a Z home are the machine's to state.
#[test]
fn a_recovery_fact_left_out_is_refused_at_start_by_name() {
    for key in [
        "away_from_bed",
        "max_z_mm",
        "park_xy",
        "z_home_xy",
        "z_home_sweeps_bed",
    ] {
        let said = starting::refused_start(|document| {
            let mut facts = recovery_facts();
            facts
                .as_object_mut()
                .expect("the recovery facts are a table")
                .remove(key);
            document["recovery"] = facts;
        });
        assert!(
            said.contains(&format!("recovery.{key}")),
            "the refusal of a `[recovery]` without `{key}` does not name it: {said}"
        );
    }
}

/// `printobserver server` refuses each of the printer watch's own settings
/// out of the range it admits, naming the field, and serves nothing: a poll
/// under five seconds or over five minutes, an unattended window under a
/// minute or over a day, a blank-frame bound under one or over 128 grey
/// levels, and a detector address that is no web address.
#[test]
fn the_watchs_settings_out_of_range_are_refused_at_start_by_name() {
    use printobserver_types::serde_json::{Value, json};
    /// One edit of the configuration document.
    type Edit = fn(&mut Value);
    let refusals: [(&str, &str, Edit); 7] = [
        ("supervisor", "printer_poll_s", |document| {
            document["supervisor"]["printer_poll_s"] = json!(4);
        }),
        ("supervisor", "printer_poll_s", |document| {
            document["supervisor"]["printer_poll_s"] = json!(301);
        }),
        ("supervisor", "unattended_window_s", |document| {
            document["supervisor"]["unattended_window_s"] = json!(59);
        }),
        ("supervisor", "unattended_window_s", |document| {
            document["supervisor"]["unattended_window_s"] = json!(86_401);
        }),
        ("vision", "blank_frame_max_stddev", |document| {
            document["vision"] = json!({ "blank_frame_max_stddev": 0.5 });
        }),
        ("vision", "blank_frame_max_stddev", |document| {
            document["vision"] = json!({ "blank_frame_max_stddev": 128.5 });
        }),
        ("obico", "ml_api_url", |document| {
            document["obico"] = json!({ "ml_api_url": "ftp://127.0.0.1:3333" });
        }),
    ];
    for (table, field, edit) in refusals {
        let said = starting::refused_start(edit);
        assert!(
            said.contains(&format!("{table}.{field}")),
            "the refusal does not name `{table}.{field}`: {said}"
        );
    }
}

/// `printobserver server` says when it started without accounting the prints
/// the printer counted while nothing watched, because the printer's file list
/// could not be read — and serves.
///
/// The machine this tier stands in answers that read with a document it cannot
/// be read from, so every world here starts this way.
#[test]
fn the_server_says_it_skipped_the_tallies_it_could_not_read_and_serves() {
    let world = World::open(world::STOOD_IN);

    let said = world.said_so_far();
    assert!(
        said.contains("printobserver: the printer could not be read")
            && said.contains("were not accounted on this start"),
        "the server did not say it skipped the accounting: {said}"
    );
    assert_eq!(
        running::read(&world, &["prints"])["active"],
        printobserver_types::serde_json::json!(world.print_id()),
        "the server that skipped the accounting does not serve"
    );
}

/// Every command example the reference documents show, run against a real
/// supervisor and compared with what the document shows beside it.
///
/// Every example of every declared document is run: an example the walk has no
/// way to run is a finding of its own rather than one it steps over, so a
/// document cannot pass by showing something nothing here executes.
#[test]
fn every_documented_example_prints_what_the_document_shows() {
    // The documents show a configured detector, as an installed host's is: its
    // health check asked at a loopback `ml_api` before the first example runs.
    let detector = host::Host::answering(host::Answer {
        status: "200 OK",
        content_type: "text/plain",
        body: b"ok".to_vec(),
    });
    let ml_api_url = detector.url("");
    let world = World::configured(
        world::STOOD_IN,
        &world::committed_skill(),
        None,
        move |document| {
            document["obico"] =
                printobserver_types::serde_json::json!({ "ml_api_url": ml_api_url });
        },
    );
    documenting::until_the_detector_was_checked(&world);

    documenting::accepts_the_committed_documentation(&world);
    drop(detector);
}

/// Every example the outside supervisor's section of the reference shows, run
/// over a print whose machine reads a real slice into the layers they are
/// about; `PRINTOBSERVER_DOCS=write` rewrites what each shows, as the walk
/// above does.
#[test]
fn every_documented_example_of_supervising_from_outside_runs_over_a_print_at_its_milestones() {
    supervising_outside::runs_over_a_print_at_its_milestones();
}

/// The documented operator workflow, carried out from the documentation alone,
/// against a real supervisor over a stood-in machine.
///
/// The printer tier runs the same walk against the `OctoPrint` `just
/// octoprint-up` provisioned; this is the same walk in every gate, so a change
/// that made the documentation unfollowable is refused before the printer tier
/// runs.
#[test]
fn the_documented_operator_workflow_is_carried_out_from_the_documentation_alone() {
    let world = World::open(world::STOOD_IN);

    documented::walk(&world);
}

/// The documented operator workflow from a skill directory of its own, and
/// nothing else.
///
/// This program carries no skill: an installed host has the directory `gh skill
/// install` put down, and a configuration naming its `SKILL.md`. This copies
/// the committed skill directory alone into a directory carrying nothing else,
/// starts the real server configured with it, opens every link the skill
/// carries from there, carries the whole turn out of that copy, and — where a
/// harness can be stood in on the server's path — establishes that a
/// supervision turn's harness ran in that directory.
#[test]
fn the_configured_skill_directory_carries_the_documented_operator_workflow() {
    documenting::the_configured_skill_directory_carries_the_turn();
}

/// A supervisor that never says where it is serving fails the wait within its
/// deadline, stopped, with everything it printed in the failure — rather than
/// holding the whole tier with no verdict.
#[test]
fn a_supervisor_that_never_announces_itself_fails_within_the_deadline() {
    announcing::a_supervisor_that_never_announces_is_stopped_and_reported();
}

#[test]
fn a_supervisor_that_exits_unannounced_fails_when_its_output_ends() {
    announcing::a_supervisor_that_exits_unannounced_is_answered_when_its_output_ends();
}

#[test]
fn a_supervisor_announcing_no_address_fails_naming_it() {
    announcing::a_supervisor_announcing_no_address_is_stopped_and_reported();
}

/// Reading what a stopped supervisor printed is bounded too, even where
/// another process still holds its output open.
#[test]
fn a_stopped_supervisors_output_is_read_no_longer_than_the_drain() {
    announcing::a_stream_held_open_is_read_no_longer_than_the_drain();
}

/// The deadline is a backstop and never the signal: a supervisor that says
/// where it is serving is answered the moment it does.
#[test]
fn a_supervisor_that_announces_itself_is_answered_at_once() {
    announcing::a_supervisor_that_announces_is_answered_at_once();
}

/// A `--json` command whose request the supervisor served under a status this
/// program will not act on prints the document it was answered with.
///
/// A world of its own, because the journey holds the store's write lock while
/// the command runs, and every journey beside it would wait on that lock too.
#[test]
fn a_served_answer_this_program_will_not_act_on_still_prints_its_document() {
    let world = World::open(world::STOOD_IN);

    serving::an_answer_it_will_not_act_on_still_prints_its_document(&world);
}

/// A `--json` command the supervisor refused to authenticate prints the
/// document it was answered with, beside the guidance on where the credential
/// is read from.
#[test]
fn a_refused_credentials_answer_still_prints_its_document() {
    let world = World::open(world::STOOD_IN);

    serving::a_refused_credential_still_prints_the_supervisors_document(&world);
}
