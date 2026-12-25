//! The server's own tier: its API, its ingress, its record and its service.
//!
//! Every journey here drives the real surface over HTTP. What a journey stands
//! in for is the two external systems on the far side of a port — the machine
//! and the supervising agent — and the same declared operation list is walked
//! against the real ones by `tests/integration.rs`.

#[path = "support/agent.rs"]
mod agent;
#[path = "support/camera_host.rs"]
mod camera_host;
#[path = "support/checks.rs"]
mod checks;
#[path = "support/committing_store.rs"]
mod committing_store;
#[path = "support/correcting.rs"]
mod correcting;
#[path = "support/failing_store.rs"]
mod failing_store;
#[path = "support/held_events.rs"]
mod held_events;
#[path = "support/http_host.rs"]
mod http_host;
#[path = "support/minted.rs"]
mod minted;
#[path = "support/obico_api.rs"]
mod obico_api;
#[path = "support/printer.rs"]
mod printer;
#[path = "support/printer_stop_fixture.rs"]
mod printer_stop_fixture;
#[path = "support/probes.rs"]
mod probes;
#[path = "support/refusing_prints.rs"]
mod refusing_prints;
#[path = "support/stalling_firmware.rs"]
mod stalling_firmware;
#[path = "support/world.rs"]
mod world;

#[path = "journeys/agent_correction.rs"]
mod agent_correction;
#[path = "journeys/aligning.rs"]
mod aligning;
#[path = "journeys/authenticating.rs"]
mod authenticating;
#[path = "journeys/bed_clear.rs"]
mod bed_clear;
#[path = "journeys/binding.rs"]
mod binding;
// The responder binary this journey runs is built only under the feature this
// crate's own test target is run with.
#[cfg(feature = "test-responder")]
#[path = "journeys/camera_checked.rs"]
mod camera_checked;
#[path = "journeys/chamber.rs"]
mod chamber;
#[path = "journeys/checking.rs"]
mod checking;
#[path = "journeys/coherent_ledger.rs"]
mod coherent_ledger;
// The responder binary this journey runs is built only under the feature this
// crate's own test target is run with.
#[cfg(feature = "test-responder")]
#[path = "journeys/colour_change_images.rs"]
mod colour_change_images;
// The responder binary this journey runs is built only under the feature this
// crate's own test target is run with.
#[cfg(feature = "test-responder")]
#[path = "journeys/compacting.rs"]
mod compacting;
// The responder binary this journey runs is built only under the feature this
// crate's own test target is run with.
#[cfg(feature = "test-responder")]
#[path = "journeys/camera_view.rs"]
mod camera_view;
// The responder binary this journey runs is built only under the feature this
// crate's own test target is run with.
#[cfg(feature = "test-responder")]
#[path = "journeys/composite_checks.rs"]
mod composite_checks;
#[path = "journeys/configuration.rs"]
mod configuration;
#[path = "journeys/degrading.rs"]
mod degrading;
#[path = "journeys/detecting.rs"]
mod detecting;
#[path = "journeys/detector.rs"]
mod detector;
#[path = "journeys/failing.rs"]
mod failing;
#[path = "journeys/finding.rs"]
mod finding;
#[path = "journeys/following.rs"]
mod following;
#[path = "journeys/holding.rs"]
mod holding;
#[path = "journeys/images.rs"]
mod images;
#[path = "journeys/indexing.rs"]
mod indexing;
#[path = "journeys/ingress.rs"]
mod ingress;
#[path = "journeys/installed_detector.rs"]
mod installed_detector;
#[cfg(feature = "test-responder")]
#[path = "journeys/part_place.rs"]
mod part_place;
// The responder binary this journey runs is built only under the feature this
// crate's own test target is run with.
#[cfg(feature = "test-responder")]
#[path = "journeys/lean_checks.rs"]
mod lean_checks;
#[path = "journeys/ledger_restarts.rs"]
mod ledger_restarts;
#[path = "journeys/looking.rs"]
mod looking;
// The responder binary this journey runs is built only under the feature this
// crate's own test target is run with.
#[cfg(feature = "test-responder")]
#[path = "journeys/lowered_bed.rs"]
mod lowered_bed;
#[path = "journeys/observing.rs"]
mod observing;
#[path = "journeys/operating.rs"]
mod operating;
#[path = "journeys/outside_resuming.rs"]
mod outside_resuming;
#[path = "journeys/pairing.rs"]
mod pairing;
#[path = "journeys/planned_changing.rs"]
mod planned_changing;
#[path = "journeys/printer_looking.rs"]
mod printer_looking;
#[path = "journeys/printer_stopping.rs"]
mod printer_stopping;
#[path = "journeys/reconciling.rs"]
mod reconciling;
// The responder binary this journey runs is built only under the feature this
// crate's own test target is run with.
#[cfg(feature = "test-responder")]
#[path = "journeys/recorded_prints.rs"]
mod recorded_prints;
#[path = "journeys/recovering.rs"]
mod recovering;
#[path = "journeys/refusing.rs"]
mod refusing;
#[path = "journeys/scoring.rs"]
mod scoring;
#[path = "journeys/speed_and_temperature.rs"]
mod speed_and_temperature;
// The responder binary this journey runs is built only under the feature this
// crate's own test target is run with.
#[cfg(feature = "test-responder")]
#[path = "journeys/responding.rs"]
mod responding;
#[path = "journeys/restarting.rs"]
mod restarting;
#[path = "journeys/resume_restoring.rs"]
mod resume_restoring;
#[path = "journeys/resuming.rs"]
mod resuming;
#[path = "journeys/retrying.rs"]
mod retrying;
#[cfg(feature = "test-responder")]
#[path = "journeys/skilled.rs"]
mod skilled;
#[path = "journeys/spooling.rs"]
mod spooling;
#[path = "journeys/surface.rs"]
mod surface;
// The responder binary this journey runs is built only under the feature this
// crate's own test target is run with.
#[cfg(feature = "test-responder")]
#[path = "journeys/turn_images.rs"]
mod turn_images;
#[path = "journeys/turn_launcher.rs"]
mod turn_launcher;
#[path = "journeys/watching.rs"]
mod watching;
