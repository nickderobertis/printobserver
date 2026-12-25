//! One measurement does not condemn a print.
//!
//! A check whose frame is measured as showing the part moved takes one more
//! frame, once the head has moved on, before its turn, and that one is measured
//! against the same earlier check's frame as the first. Each journey runs the
//! real composition over the scripted `OctoPrint` and a scripted camera
//! answering a recorded print's own frames: the jar top in its place for one
//! check, then the frame of it pushed off its walls that raises the doubt, then
//! whatever the camera gives when it is asked again.
//!
//! Which earlier frame the second is measured against is seen two ways. The part
//! gone from both frames, measured against the first of them, would read as in
//! its place, having no edge there to lose. And with the earlier frame taken
//! from the store after the first is measured, a second frame showing the part
//! in its place reads as nothing, because there is nothing to measure it against.

use core::time::Duration;
use std::path::{Path, PathBuf};

use printobserver_server::check_images::{
    BETWEEN, READ_IN_PLACE, moved_finding, unconfirmed_finding,
};
use printobserver_server::{PrintAlignment, Running};
use printobserver_types::serde_json::{Value, json};
use printobserver_types::{PrintId, Timestamp};
use tempfile::TempDir;

use crate::camera_host::{Scripted, ScriptedHost};
use crate::composite_checks::{
    Camera, DETACHED, Journey, adopted, alert, aligned, committed, frame,
    handed_first_then_refused_until_escalated, index_of, measured_section, position_at,
    read_handed, shifted, slice, stdin_text,
};
use crate::installed_detector::INSTALLERS;
use crate::lowered_bed::parked_at;
use crate::printer_stop_fixture::{BUSY_PAUSED_FOR_USER, PARKED, STALL};
use crate::recorded_prints::job_at;

/// Where the job stood at the frame of the loose jar top pushed off its walls
/// (`crates/printobserver-panels/tests/fixtures/frames.json`, as every
/// position here).
const MOVED_AT: u64 = 1_889_117;

/// The jar top that came loose, still in its place.
const IN_PLACE: &str = "agent-020-obs-193110-p34.3.jpg";
/// The same, 1 mm higher.
const STILL_IN_PLACE: &str = "agent-024-look-193624.jpg";
/// It pushed off its walls.
const MOVED: &str = "agent-026-obs-193913-p40.2.jpg";
/// It 48 seconds later, dragged partly back over its place.
const DRAGGED_BACK: &str = "agent-027-look-194001.jpg";

/// A recorded print whose check raises a doubt: the frame its alignment
/// passes on and the height that is, and the earlier check's frame and the
/// doubted check's, each with where the job stood.
struct Recorded {
    case: &'static str,
    slice: &'static str,
    first_layer: (&'static str, f64),
    earlier: (&'static str, u64),
    doubted: (&'static str, u64),
}

/// The jar top that came loose, doubted at the frame of it pushed off its
/// walls.
const LOOSE: Recorded = Recorded {
    case: DETACHED,
    slice: "jar-top-brim.gcode",
    first_layer: ("agent-006-obs-191658-p04.3.jpg", 1.8),
    earlier: (IN_PLACE, 1_609_341),
    doubted: (MOVED, MOVED_AT),
};

/// The jar top that never moved, doubted at a frame of its empty sheet, which
/// no check of it was shown: none of its own frames is measured moved.
const HEALTHY: Recorded = Recorded {
    case: "jar-top-petg-healthy",
    slice: "jar-top-petg.gcode",
    first_layer: ("agent-007-obs-121230-p01.3.jpg", 0.6),
    earlier: ("agent-026-look-124827.jpg", 2_123_802),
    doubted: ("agent-001-obs-120024-p00.0.jpg", 2_301_811),
};

/// Stands where an unconfirmed finding says why no second frame confirmed it.
const WHY: &str = "<why>";

/// A server whose print has one check of its part in place behind it and a
/// second, whose frame shows the part gone, just asked for.
struct Doubted {
    journey: Journey,
    server: Running,
    camera: ScriptedHost,
    print_id: PrintId,
    /// Where the job stood at the frame that raises the doubt.
    raised_at: u64,
    /// The print's checked frames before the doubted check.
    checked_before: Option<String>,
    /// How long the printed file is.
    size: usize,
    /// When the frame of the jar top in its place was captured.
    earlier_at: Timestamp,
    _detector: ScriptedHost,
}

impl Doubted {
    /// Bring that server up, its camera answering `second` to the frame asked
    /// for after the one that raised the doubt.
    async fn with(second: Scripted) -> Self {
        Self::over(&LOOSE, second).await
    }

    /// The same over a recorded print of its own.
    async fn over(recorded: &Recorded, second: Scripted) -> Self {
        let shown = |file: &str| Scripted::frame(frame(recorded.case, file));
        let bytes = slice(recorded.slice);
        let calibration = committed();
        let spool = TempDir::new().expect("a spool directory");
        let index = index_of(&bytes, &spool.path().join("index.gcode"));
        let first_layer = position_at(&index, bytes.len(), recorded.first_layer.1);
        let journey = Journey::new(INSTALLERS[0], &bytes, first_layer);
        let (print_id, verdict) = aligned(
            &journey,
            &calibration,
            frame(recorded.case, recorded.first_layer.0),
            first_layer,
        )
        .await;
        assert!(
            matches!(verdict, PrintAlignment::Passed { .. }),
            "the part's first layers pass: {verdict:?}"
        );
        let camera = Camera {
            host: ScriptedHost::answering(vec![
                shown(recorded.earlier.0),
                shown(recorded.doubted.0),
                second,
            ])
            .await,
            calibration: Some(calibration),
            snapshot: true,
        };
        let detector = ScriptedHost::answering(vec![shown(recorded.earlier.0)]).await;
        journey.at(recorded.earlier.1);
        let started = journey.start(&camera, 3600, &json!([])).await;
        assert_eq!(adopted(&started.server).await, print_id);
        alert(&started.server, &detector.url()).await;
        let runs = journey.runs(1).await;
        assert_eq!(measured_section(&runs[0]), None, "the part in its place");
        let earlier_at = read_handed(&runs[0])
            .frame_captured_at
            .expect("the check says when its frame was captured");
        let checked_before = journey.checked_frames(print_id);
        assert!(checked_before.is_some(), "the first check is written down");
        journey.at(recorded.doubted.1);
        alert(&started.server, &detector.url()).await;
        Self {
            journey,
            server: started.server,
            camera: camera.host,
            print_id,
            raised_at: recorded.doubted.1,
            checked_before,
            size: bytes.len(),
            earlier_at,
            _detector: detector,
        }
    }

    /// Wait until the frame that raises the doubt has been measured.
    async fn is_raised(&self) {
        self.journey
            .measures_after(self.print_id, self.checked_before.as_deref())
            .await;
    }

    /// Once the doubt is raised, send the job on until its second frame has
    /// been asked for.
    async fn sends_on(&self) {
        self.sends_on_past(0).await;
    }

    /// [`Self::sends_on`], the job standing `bytes` further on at that second
    /// frame.
    async fn sends_on_past(&self, bytes: u64) {
        self.is_raised().await;
        self.journey
            .sends_on(self.raised_at + bytes, &self.camera, 3)
            .await;
    }

    /// The doubted check's one run: its answer carrying on is taken, so no
    /// other run follows it.
    async fn its_one_run(&self) -> Value {
        let runs = self.journey.runs(2).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(
            self.journey.seen().len(),
            2,
            "the agent carrying on is refused: {}",
            self.journey
                .seen()
                .last()
                .map(stdin_text)
                .unwrap_or_default()
        );
        runs[1].clone()
    }

    /// That the doubted check is handed the finding as unconfirmed for `why`,
    /// told to judge the picture, and taken at its answer carrying on.
    async fn is_unconfirmed(&self, why: &str) {
        let run = self.its_one_run().await;
        let section = measured_section(&run).expect("the check is handed a finding");
        let found = unconfirmed_finding(self.earlier_at, WHY);
        let expected = format!("{}: {}.", found.kind.name(), found.says);
        let (before, after) = expected.split_once(WHY).expect("the finding says why");
        let said = section
            .strip_prefix(before)
            .and_then(|rest| rest.strip_suffix(after))
            .unwrap_or_else(|| panic!("not the unconfirmed finding: {section}"));
        assert!(said.contains(why), "it says why: {said}");
        assert!(
            section.contains("measured once and not confirmed")
                && section.contains("look at the picture again and judge it")
                && section.contains("where bare sheet shows under any of its drawn walls")
                && !section.contains("overrule"),
            "{section}"
        );
        assert!(
            stdin_text(&run).contains("unconfirmed: judge the picture")
                && !stdin_text(&run).contains("not for the eye to overrule"),
            "the finding's heading leaves it to the picture"
        );
    }
}

/// Two frames both showing the part gone from where the earlier check had it
/// give the finding in that same check, in the words it always had.
#[tokio::test(flavor = "multi_thread")]
async fn part_place_gone_from_two_frames_is_found_in_the_same_check() {
    let doubted = Doubted::with(Scripted::frame(frame(DETACHED, MOVED))).await;
    doubted.sends_on().await;
    handed_first_then_refused_until_escalated(
        &doubted.journey,
        &doubted.server,
        doubted.print_id,
        &moved_finding(doubted.earlier_at),
    )
    .await;
    assert_eq!(doubted.camera.exchanges().len(), 3, "one more frame, once");
    doubted.server.stop().await;
}

/// A second frame showing the part in its place demands no pause: the check is
/// told the two frames disagree, and its answer carrying on is taken.
#[tokio::test(flavor = "multi_thread")]
async fn part_place_kept_in_the_second_frame_is_left_to_the_picture() {
    let doubted = Doubted::with(Scripted::frame(frame(DETACHED, STILL_IN_PLACE))).await;
    doubted.sends_on().await;
    doubted.is_unconfirmed(READ_IN_PLACE).await;
    doubted.server.stop().await;
}

/// A jar top that really came loose can read as in its place in the second
/// frame, by where the head stands over it: the check is still told, so a real
/// detachment is never passed over in silence.
#[tokio::test(flavor = "multi_thread")]
async fn part_place_really_left_but_read_in_place_is_still_told() {
    let recorded = Recorded {
        earlier: (STILL_IN_PLACE, 1_702_876),
        ..LOOSE
    };
    let second = Scripted::frame(frame(DETACHED, DRAGGED_BACK));
    let doubted = Doubted::over(&recorded, second).await;
    doubted.sends_on_past(800).await;
    doubted.is_unconfirmed(READ_IN_PLACE).await;
    doubted.server.stop().await;
}

/// A jar top that came loose and, by the second frame, lies partly over its
/// own place again under the head reads between in place and moved: the true
/// finding is handed as unconfirmed.
#[tokio::test(flavor = "multi_thread")]
async fn part_place_dragged_partly_back_is_unconfirmed() {
    let recorded = Recorded {
        earlier: (STILL_IN_PLACE, 1_702_876),
        ..LOOSE
    };
    let second = Scripted::frame(frame(DETACHED, DRAGGED_BACK));
    let doubted = Doubted::over(&recorded, second).await;
    doubted.sends_on().await;
    doubted.is_unconfirmed(BETWEEN).await;
    doubted.server.stop().await;
}

/// A part that never moved, most of it under the head in the second frame,
/// reads between the two as well: unconfirmed, and never found moved.
#[tokio::test(flavor = "multi_thread")]
async fn part_place_kept_but_read_between_is_unconfirmed() {
    let second = Scripted::frame(frame(HEALTHY.case, "agent-029-obs-125301-p40.8.jpg"));
    let doubted = Doubted::over(&HEALTHY, second).await;
    doubted.sends_on().await;
    doubted.is_unconfirmed(BETWEEN).await;
    doubted.server.stop().await;
}

/// A camera that refuses the second frame leaves the finding unconfirmed.
#[tokio::test(flavor = "multi_thread")]
async fn part_place_with_no_second_frame_is_unconfirmed() {
    let doubted = Doubted::with(Scripted::exit_status_69()).await;
    doubted.sends_on().await;
    doubted.is_unconfirmed("refused the request").await;
    doubted.server.stop().await;
}

/// A second frame that cannot be measured, the camera knocked out of place as
/// it was taken, leaves the finding unconfirmed.
#[tokio::test(flavor = "multi_thread")]
async fn part_place_with_a_second_frame_not_measured_is_unconfirmed() {
    let knocked = shifted(&frame(DETACHED, STILL_IN_PLACE), 60);
    let doubted = Doubted::with(Scripted::frame(knocked)).await;
    doubted.sends_on().await;
    doubted.is_unconfirmed("the camera has moved again").await;
    doubted.server.stop().await;
}

/// A camera that answers a frame it took before the first gives nothing newer
/// to measure, and leaves the finding unconfirmed.
#[tokio::test(flavor = "multi_thread")]
async fn part_place_with_a_frame_no_newer_is_unconfirmed() {
    let stale =
        Scripted::frame(frame(DETACHED, STILL_IN_PLACE)).taken("Thu, 29 Oct 2026 19:36:24 GMT");
    let doubted = Doubted::with(stale).await;
    doubted.sends_on().await;
    doubted
        .is_unconfirmed("the camera gave no newer frame")
        .await;
    doubted.server.stop().await;
}

/// A second frame showing the empty sheet and none of the camera's landmarks,
/// its picture blank, cannot be measured, and leaves the finding unconfirmed.
#[tokio::test(flavor = "multi_thread")]
async fn part_place_with_a_blank_second_frame_is_unconfirmed() {
    let blank = shifted(&frame(DETACHED, STILL_IN_PLACE), u32::MAX);
    let doubted = Doubted::with(Scripted::frame(blank)).await;
    doubted.sends_on().await;
    doubted.is_unconfirmed("the frame is blank").await;
    doubted.server.stop().await;
}

/// The printer stopping the print itself while the head is waited on parks the
/// head and lowers the bed, so nothing is measured and no finding is handed:
/// the stop already holds the print.
#[tokio::test(flavor = "multi_thread")]
async fn part_place_at_the_printers_own_stop_meanwhile_is_no_finding() {
    let doubted = Doubted::with(Scripted::frame(frame(DETACHED, MOVED))).await;
    doubted.is_raised().await;
    doubted
        .journey
        .octoprint
        .pushes_logs(&[STALL, BUSY_PAUSED_FOR_USER, PARKED]);
    let run = doubted.its_one_run().await;
    assert_eq!(measured_section(&run), None, "the printer holds the print");
    assert_eq!(doubted.camera.exchanges().len(), 2, "no frame is asked for");
    doubted.server.stop().await;
}

/// A bed lowered while the head is waited on, `OctoPrint` still saying
/// `Printing` and no stop reported, stands off the height the plan draws the
/// walls at: no frame is asked for, and the finding is unconfirmed.
#[tokio::test(flavor = "multi_thread")]
async fn part_place_on_a_bed_lowered_meanwhile_is_unconfirmed() {
    let doubted = Doubted::with(Scripted::frame(frame(DETACHED, MOVED))).await;
    doubted.is_raised().await;
    doubted.journey.octoprint.pushes_logs(&[&parked_at(60.6)]);
    doubted
        .is_unconfirmed("the bed is lowered off the plan's height")
        .await;
    assert_eq!(doubted.camera.exchanges().len(), 2, "no frame is asked for");
    doubted.server.stop().await;
}

/// The frame a second one is measured against is the one its first was: taken
/// from the store in between, a second frame showing the part in its place has
/// nothing to be measured against, and the finding is unconfirmed.
#[tokio::test(flavor = "multi_thread")]
async fn part_place_is_measured_again_against_the_same_earlier_frame() {
    let doubted = Doubted::with(Scripted::frame(frame(DETACHED, STILL_IN_PLACE))).await;
    doubted.is_raised().await;
    let earlier = frame(DETACHED, IN_PLACE);
    let stored: Vec<PathBuf> = files_under(&doubted.journey.root.path().join("state"))
        .into_iter()
        .filter(|path| std::fs::read(path).is_ok_and(|bytes| bytes == earlier))
        .collect();
    assert!(!stored.is_empty(), "the earlier frame is in the store");
    for path in stored {
        std::fs::remove_file(path).expect("the earlier frame is taken away");
    }
    doubted.sends_on().await;
    doubted
        .is_unconfirmed("the earlier check's frame is gone")
        .await;
    doubted.server.stop().await;
}

/// Every file under a directory.
fn files_under(directory: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(directory)
        .expect("a directory")
        .map(|entry| entry.expect("an entry").path())
        .flat_map(|path| {
            if path.is_dir() {
                files_under(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}

/// A head that does not move on is asked for no second frame, whose hidden
/// places would be the first's, and leaves the finding unconfirmed.
#[tokio::test(flavor = "multi_thread")]
async fn part_place_under_a_head_that_stays_is_unconfirmed() {
    let doubted = Doubted::with(Scripted::frame(frame(DETACHED, MOVED))).await;
    doubted
        .is_unconfirmed("the head had not moved on after 30 s")
        .await;
    assert_eq!(doubted.camera.exchanges().len(), 2, "no frame is asked for");
    doubted.server.stop().await;
}

/// A job that crosses into the next layer is counted from that layer's start:
/// a few moves into it no second frame is asked for, the head being where the
/// first could still have had it, and further in one is, and settles the check.
#[tokio::test(flavor = "multi_thread")]
async fn part_place_is_measured_again_in_the_next_layer() {
    let bytes = slice(LOOSE.slice);
    let spool = TempDir::new().expect("a spool directory");
    let index = index_of(&bytes, &spool.path().join("index.gcode"));
    let end = u64::try_from(bytes.len()).expect("a size");
    let next = (MOVED_AT..end)
        .find(|position| index.layer_at(*position) != index.layer_at(MOVED_AT))
        .expect("a layer above");
    let doubted = Doubted::with(Scripted::frame(frame(DETACHED, MOVED))).await;
    doubted.is_raised().await;
    doubted.journey.at(next + 100);
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(doubted.camera.exchanges().len(), 2, "too few moves sent");
    doubted.journey.sends_on(next, &doubted.camera, 3).await;
    handed_first_then_refused_until_escalated(
        &doubted.journey,
        &doubted.server,
        doubted.print_id,
        &moved_finding(doubted.earlier_at),
    )
    .await;
    doubted.server.stop().await;
}

/// A print stopped while the head is waited on is not measured again.
#[tokio::test(flavor = "multi_thread")]
async fn part_place_of_a_print_stopped_meanwhile_is_unconfirmed() {
    let doubted = Doubted::with(Scripted::frame(frame(DETACHED, MOVED))).await;
    doubted.is_raised().await;
    job_at(&doubted.journey, doubted.size, MOVED_AT, true);
    doubted.is_unconfirmed("the print stopped printing").await;
    doubted.server.stop().await;
}
