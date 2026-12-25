//! What a check's image line says of colour after a planned colour change.
//!
//! The server knows which image a check is shown and how much has printed
//! since the change it carries on from, so the line settles which colour rule
//! holds rather than leaving the agent to pick: the change's own check is told
//! its new layers are too few to judge and to answer disposition watch; a
//! later three-panel check is told colour is judged; a whole frame is told to
//! answer watch until the new layers pass 5 mm and that colour is judged past
//! them. Every three-panel check is told panel 2 has nothing drawn. A check before
//! any colour change is told none of it.
//!
//! The server is the real composition over the scripted `OctoPrint` and a
//! scripted camera, as the camera-checked journeys run it, the slice and the
//! frames the 2026-11-28 two-colour print's own: a change to white at layer 20
//! (Z 4) and back to black at layer 40 (Z 8). The planned change is reached
//! and carried on from by the job's own position, as the watch reads it. Each
//! check is held open while the journey moves the job on, so each reads
//! exactly the position the journey means.

use core::time::Duration;
use std::path::PathBuf;

use printobserver_types::PrintId;
use printobserver_types::serde_json::{Value, json};

use printobserver_core::{CHANGE_WASTE_CLAUSE, WHOLE_FRAME_WASTE_CLAUSE};

use crate::camera_checked::{CASE, checked_and_started, history, payloads, serving, situation};
use crate::camera_host::{Scripted, ScriptedHost};
use crate::composite_checks::{Camera, Journey, adopted, frame, slice};

/// The installer whose template the journeys run.
const INSTALLER: &str = "scripts/install.sh";

/// The seconds between two scheduled checks.
const INTERVAL_S: i64 = 2;

/// How long a journey waits for something the server does on its own.
const PATIENCE: Duration = Duration::from_secs(60);

/// A position before either change, at layer 10.
const BEFORE_ANY: u64 = 24_174;

/// The first `M600`'s offset: the change to white, at layer 20.
const TO_WHITE: u64 = 35_454;

/// The second `M600`'s offset: the change back to black, at layer 40.
const TO_BLACK: u64 = 57_998;

/// Frames of the print, each a different picture.
const FRAMES: [&str; 3] = [
    "070026-94b6cef20a02.jpg",
    "070721-f07bf91246a3.jpg",
    "070922-de189020b6f6.jpg",
];

/// What the change's own check is told: too few new layers to judge.
const WATCHED_AT_CHANGE: &str = "these new layers are too few to judge, so colour is not judged on this check: answer disposition watch, whatever the colour looks, pausing on no colour and naming no colour for them";

/// What a whole frame within 5 mm of the change is told.
const WATCHED_ON_WHOLE_FRAME: &str = "on a whole frame colour is not judged until the new layers pass 5 mm: answer disposition watch, whatever the colour looks, pausing on no colour and naming no colour for them";

/// What every three-panel check is told of panel 2.
const PANEL_TWO_SAID: &str =
    "panel 2 a close-up of the part with nothing drawn, so any colour in it is plastic";

/// What a three-panel check colour is judged on is told, for a change loading
/// `colour`: the panel and the layers to judge.
fn judged(colour: &str) -> String {
    format!(
        "colour is judged on this check, in panel 2, where red is plastic too, by the part's top layers, never the band under them: those plainly not {colour} are a wrong spool: pause"
    )
}

/// What a whole frame colour is judged on is told, for a change loading `colour`.
fn judged_whole(colour: &str) -> String {
    format!(
        "colour is judged on this check: new layers in view plainly not {colour} are a wrong spool: pause"
    )
}

/// The change numbered `number`, starting `layer` and loading `colour`,
/// named whole, as a check is told to quote it.
fn change_named(number: u32, layer: u32, colour: &str) -> String {
    format!("planned colour change {number}, at layer {layer}, to {colour}")
}

/// What every line after a change says first: the change named whole, to be
/// quoted so, and what has printed since it.
fn printed_since(number: u32, layer: u32, mm: &str, layers: u32, colour: &str) -> String {
    format!(
        "; since {}, quoted so, never by the layer printing now, {mm} mm and {layers} layers \
         have printed; ",
        change_named(number, layer, colour)
    )
}

/// The print's slice as `OctoPrint` printed it, `keep` of its two `M600`
/// lines left as they are and the other made a comment of the same length.
fn box_slice(keep: &[usize]) -> Vec<u8> {
    let bytes = slice("two-colour-box-2026-11-28.gcode");
    let mut seen = 0;
    let lines: Vec<Vec<u8>> = bytes
        .split(|byte| *byte == b'\n')
        .map(|line| {
            if line == b"M600" {
                seen += 1;
                if !keep.contains(&(seen - 1)) {
                    return b";600".to_vec();
                }
            }
            line.to_vec()
        })
        .collect();
    let text = lines.join(&b'\n');
    assert_eq!(text.len(), bytes.len(), "every offset stays the print's");
    text
}

/// A journey's checks, each held open until the journey lets it go.
struct Held<'a> {
    journey: &'a Journey,
    hold: PathBuf,
    count: usize,
}

impl<'a> Held<'a> {
    /// Hold the first check when it comes.
    fn holding(journey: &'a Journey) -> Self {
        let hold = journey.root.path().join("hold");
        std::fs::write(&hold, b"").expect("the hold is writable");
        Self {
            journey,
            hold,
            count: 0,
        }
    }

    /// The first check, at the position the job already stands at.
    async fn first(&mut self) -> Value {
        self.count = 1;
        self.journey.runs(1).await[0].clone()
    }

    /// Let the held check go, and hold the next as it comes.
    async fn let_go(&self) {
        std::fs::remove_file(&self.hold).expect("the hold is removable");
        tokio::time::sleep(Duration::from_millis(400)).await;
        std::fs::write(&self.hold, b"").expect("the hold is writable");
    }

    /// The next check, its job moved to `position` before the held one is
    /// let go.
    async fn next(&mut self, position: u64) -> Value {
        self.journey.at(position);
        self.let_go().await;
        self.count += 1;
        self.journey.runs(self.count).await[self.count - 1].clone()
    }

    /// The check the job's carrying on from a planned change at
    /// `change_offset` is given at `past`: the job is moved onto the change,
    /// which the watch reaches while the held check runs; that check is let
    /// go; and the job is moved past the change's reach, which the watch
    /// records carried on from and checks.
    async fn carried_on(
        &mut self,
        server: &printobserver_server::Running,
        print_id: PrintId,
        change_offset: u64,
        past: u64,
    ) -> Value {
        self.journey.at(change_offset);
        let deadline = tokio::time::Instant::now() + PATIENCE;
        while payloads(
            &history(server, print_id).await,
            "filament_change_planned_reached",
        )
        .is_empty()
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the planned change was never reached"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.let_go().await;
        self.journey.at(past);
        self.count += 1;
        self.journey.runs(self.count).await[self.count - 1].clone()
    }

    /// Let the last check go.
    fn release(self) {
        let _ = std::fs::remove_file(&self.hold);
    }
}

/// The kind of the event a check was handed.
fn event_kind(seen: &Value) -> Value {
    let (prompt, _) = crate::lean_checks::handed(seen);
    crate::composite_checks::block_under(&prompt, "## The event")["kind"].clone()
}

/// That a check before any colour change is told nothing of one made, nor
/// whether colour is judged.
fn told_nothing_of_colour(line: &str) {
    for said in [
        "since planned colour change",
        "colour is judged",
        "colour is not judged",
        "disposition watch",
    ] {
        assert!(
            !line.contains(said),
            "no change made, nothing said of colour: {line}"
        );
    }
}

/// That a check is told nothing of the change's waste.
fn told_nothing_of_waste(line: &str) {
    assert!(
        !line.contains("left by the change"),
        "nothing said of the change's waste: {line}"
    );
}

/// A check's image line, and which image it was shown.
fn image_line(seen: &Value) -> (String, Value) {
    let shown = situation(seen);
    (
        shown["image"].as_str().expect("an image line").to_owned(),
        shown["image_kind"].clone(),
    )
}

/// A print started under an aligned camera check is shown the three-panel
/// image throughout. Before any change its line says nothing of colour; on the
/// change back to black's own check it says 1.0 mm and 5 layers have printed,
/// black is planned, and colour is not judged: answer watch; and on the next
/// scheduled check, 1.6 mm up, that colour is judged and new layers plainly
/// not black are a wrong spool to pause for.
#[tokio::test(flavor = "multi_thread")]
async fn a_three_panel_check_after_a_colour_change_is_told_colour_is_judged_but_on_its_own() {
    let slice = box_slice(&[0, 1]);
    let journey = Journey::new(INSTALLER, &slice, 0);
    let (made, print_id) = checked_and_started(
        &journey,
        "smooth-pei",
        vec![frame("empty-sheets", "smooth-pei-z030.jpg")],
        |made| made[0]["id"].clone(),
        BEFORE_ANY,
    )
    .await;
    assert_eq!(made[0]["verdict"], "aligned", "{:#}", made[0]);
    let frames: Vec<Vec<u8>> = FRAMES.iter().map(|file| frame(CASE, file)).collect();
    let mut checks = Held::holding(&journey);
    let (server, _camera) = serving(&journey, frames, INTERVAL_S).await;

    let before = checks.first().await;
    let (line, kind) = image_line(&before);
    assert_eq!(kind, "three_panel", "{line}");
    told_nothing_of_colour(&line);
    // On the bubbler's live print the agent read red walls in panel 2 as the
    // red wall drawn in panel 1, and carried on over a wrong spool: the line
    // says panel 2 has nothing drawn, so its colour is plastic, before any
    // change as after one.
    assert!(
        line.contains(PANEL_TWO_SAID),
        "panel 2 is said to have nothing drawn: {line}"
    );
    told_nothing_of_waste(&line);

    let own = checks.carried_on(&server, print_id, TO_BLACK, 62_800).await;
    assert_eq!(event_kind(&own), "filament_change_planned_resumed");
    let (line, kind) = image_line(&own);
    assert_eq!(kind, "three_panel", "{line}");
    assert!(line.contains(PANEL_TWO_SAID), "{line}");
    assert!(
        line.ends_with(&format!(
            "{}{WATCHED_AT_CHANGE}{CHANGE_WASTE_CLAUSE}",
            printed_since(2, 40, "1.0", 5, "#000000")
        )),
        "the change's own check, panel 3 from before the change: {line}"
    );
    let noticed = situation(&own)["noticed"]
        .as_str()
        .expect("the change's own check says what was noticed")
        .to_owned();
    assert!(
        noticed.contains(&format!(
            "carried on from {} after waiting",
            change_named(2, 40, "#000000")
        )),
        "the change is named whole, never pairing its number with the layer printing now: {noticed}"
    );

    let later = checks.next(66_000).await;
    assert_eq!(event_kind(&later), "periodic_observation");
    let (line, kind) = image_line(&later);
    assert_eq!(kind, "three_panel", "{line}");
    assert!(
        line.ends_with(&format!(
            "{}{}{CHANGE_WASTE_CLAUSE}",
            printed_since(2, 40, "1.6", 8, "#000000"),
            judged("#000000")
        )),
        "a later three-panel check, panel 3 the change's own check: {line}"
    );

    let newer = checks.next(70_500).await;
    assert_eq!(event_kind(&newer), "periodic_observation");
    let (line, kind) = image_line(&newer);
    assert_eq!(kind, "three_panel", "{line}");
    assert!(
        line.ends_with(&format!(
            "{}{}",
            printed_since(2, 40, "2.4", 12, "#000000"),
            judged("#000000")
        )),
        "a three-panel check whose panel 3 is later than the change's own: {line}"
    );
    told_nothing_of_waste(&line);
    checks.release();
    server.stop().await;
}

/// A print checked with no calibration is shown the whole frame throughout,
/// its slice carrying only the change to white. Before it, nothing is said of
/// colour; on its own check colour is watched; 2.8 mm up, a whole frame is
/// told colour is watched until the new layers pass 5 mm; and 6.2 mm up, that
/// colour is judged and new layers plainly not white are a wrong spool. The
/// change's own check and the one after it are told loose filament the check
/// before did not show was left by the change; the next is told nothing of it.
#[tokio::test(flavor = "multi_thread")]
async fn a_whole_frame_after_a_colour_change_is_told_colour_is_judged_only_past_5_mm() {
    let slice = box_slice(&[0]);
    let journey = Journey::new(INSTALLER, &slice, BEFORE_ANY);
    let frames: Vec<Scripted> = FRAMES
        .iter()
        .map(|file| Scripted::frame(frame(CASE, file)))
        .collect();
    let camera = Camera {
        host: ScriptedHost::answering(frames).await,
        calibration: None,
        snapshot: true,
    };
    let mut checks = Held::holding(&journey);
    let started = journey.start(&camera, INTERVAL_S, &json!([])).await;
    let server = started.server;
    let print_id = adopted(&server).await;

    let before = checks.first().await;
    let (line, kind) = image_line(&before);
    assert_eq!(kind, "whole_frame", "{line}");
    told_nothing_of_colour(&line);

    let own = checks.carried_on(&server, print_id, TO_WHITE, 40_000).await;
    assert_eq!(event_kind(&own), "filament_change_planned_resumed");
    let (line, kind) = image_line(&own);
    assert_eq!(kind, "whole_frame", "{line}");
    assert!(
        line.ends_with(&format!(
            "{}{WATCHED_AT_CHANGE}{WHOLE_FRAME_WASTE_CLAUSE}",
            printed_since(1, 20, "1.0", 5, "#FFFFFF")
        )),
        "the change's own check: {line}"
    );

    // The check after the change's own is compared with it, which was taken
    // before the change's purge waste was dropped: on the two-colour print the
    // agent read that waste as grown and paused the planned black.
    let within = checks.next(50_000).await;
    assert_eq!(event_kind(&within), "periodic_observation");
    let (line, kind) = image_line(&within);
    assert_eq!(kind, "whole_frame", "{line}");
    assert!(
        line.ends_with(&format!(
            "{}{WATCHED_ON_WHOLE_FRAME}{WHOLE_FRAME_WASTE_CLAUSE}",
            printed_since(1, 20, "2.8", 14, "#FFFFFF")
        )),
        "a whole frame within 5 mm, the check before it the change's own: {line}"
    );

    let past = checks.next(70_000).await;
    let (line, kind) = image_line(&past);
    assert_eq!(kind, "whole_frame", "{line}");
    assert!(
        line.ends_with(&format!(
            "{}{}",
            printed_since(1, 20, "6.2", 31, "#FFFFFF"),
            judged_whole("#FFFFFF")
        )),
        "a whole frame past 5 mm, the check before it later than the change's own: {line}"
    );
    told_nothing_of_waste(&line);
    checks.release();
    server.stop().await;
}

/// The skill leaves the choice of colour rule to the image line, and carries
/// neither case's rule itself.
#[test]
fn the_skill_leaves_which_colour_rule_holds_to_the_image_line() {
    let skill = std::fs::read_to_string(crate::world::committed_skill()).expect("the skill");
    assert!(
        skill.contains("The image line says whether colour is judged"),
        "the skill points at the image line"
    );
    for gone in [
        "pass 5 mm",
        "On a whole frame, colour",
        "too hidden to judge",
    ] {
        assert!(!skill.contains(gone), "the skill still carries {gone}");
    }
}
