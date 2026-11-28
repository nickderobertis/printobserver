//! The camera checked on the empty build sheet from the command line, before a
//! print, and a start held to the check it names.
//!
//! The supervisor runs on a stood-in machine sitting idle, calibrated by the
//! committed `core-one-2026-11-27.json`, its camera a host on the loopback
//! address showing whichever frame the journey puts in front of it: the
//! 2026-11-28 empty-sheet frames, each with the bed height the printer read
//! back with `M114` (plain copies from `printobserver-panels`' fixtures), that
//! day's print's frames with the head over the part, and copies of them moved
//! as a camera knocked on its mount would move them. Everything is asked and
//! read back through this program's own `check-camera`, `start-print`,
//! `printer-history` and `events`.

use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use printobserver_types::serde_json::{Value, json};

use crate::machine::Reports;
use crate::world::{Printer, STOOD_IN, World, committed_skill};

use super::running;

/// The repository's root.
fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The calibration the frames were taken under.
fn calibration() -> Value {
    printobserver_types::serde_json::from_slice(
        &std::fs::read(root().join("tests/real-prints/cameras/core-one-2026-11-27.json"))
            .expect("the committed calibration"),
    )
    .expect("JSON")
}

/// Every bed height the empty sheets were captured at, as the printer read
/// each back with `M114` while idle.
const HEIGHTS_MM: [u32; 7] = [2, 15, 30, 45, 60, 100, 150];

/// The two sheets.
const SHEETS: [&str; 2] = ["smooth-pei", "textured-pei"];

/// One empty-sheet frame.
fn empty(sheet: &str, z: u32) -> Vec<u8> {
    fixture("empty-sheets", &format!("{sheet}-z{z:03}.jpg"))
}

/// One plain fixture frame.
fn fixture(case: &str, file: &str) -> Vec<u8> {
    std::fs::read(
        root()
            .join("crates/printobserver-panels/tests/fixtures/frames")
            .join(case)
            .join(file),
    )
    .unwrap_or_else(|error| panic!("{case}/{file}: {error}"))
}

/// A frame encoded as a JPEG.
///
/// Through `image`'s own writer to a file rather than an encoder over a
/// buffer, whose writer type would compile the whole encoder into this
/// unoptimised test: here it runs at the optimisation the dependency is built
/// with, a few hundred times faster.
fn encoded(frame: &image::RgbImage) -> Vec<u8> {
    let held = tempfile::TempDir::new().expect("a directory for the frame");
    let path = held.path().join("frame.jpg");
    image::save_buffer_with_format(
        &path,
        frame.as_raw(),
        frame.width(),
        frame.height(),
        image::ExtendedColorType::Rgb8,
        image::ImageFormat::Jpeg,
    )
    .expect("a frame encodes");
    std::fs::read(&path).expect("the frame reads back")
}

/// Each row of a frame moved right by `by(row)` whole pixels, the uncovered
/// end filled from the nearest edge pixel.
fn rows_shifted(frame: &mut image::RgbImage, by: impl Fn(f32) -> f32) {
    let width = frame.width() as usize;
    let raw: &mut [u8] = frame;
    for (y, line) in raw.chunks_exact_mut(width * 3).enumerate() {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            reason = "a shift of at most a frame's width, of a row of a frame"
        )]
        let shift = by(y as f32).round() as isize;
        let by = shift.unsigned_abs().min(width - 1);
        let edge: [u8; 3];
        if shift >= 0 {
            edge = [line[0], line[1], line[2]];
            line.copy_within(..(width - by) * 3, by * 3);
            for pixel in line[..by * 3].chunks_exact_mut(3) {
                pixel.copy_from_slice(&edge);
            }
        } else {
            let last = (width - 1) * 3;
            edge = [line[last], line[last + 1], line[last + 2]];
            line.copy_within(by * 3.., 0);
            for pixel in line[(width - by) * 3..].chunks_exact_mut(3) {
                pixel.copy_from_slice(&edge);
            }
        }
    }
}

/// A frame's rows made its columns, read and written as whole pixels of its
/// raw buffer.
fn transposed(frame: &image::RgbImage) -> image::RgbImage {
    let (width, height) = (frame.width() as usize, frame.height() as usize);
    let raw = frame.as_raw();
    let mut out = vec![0_u8; raw.len()];
    for (y, line) in raw.chunks_exact(width * 3).enumerate() {
        for (x, pixel) in line.chunks_exact(3).enumerate() {
            let at = (x * height + y) * 3;
            out[at..at + 3].copy_from_slice(pixel);
        }
    }
    image::RgbImage::from_raw(frame.height(), frame.width(), out).expect("the same pixels")
}

/// A frame moved down `by` whole rows, the uncovered rows filled from the
/// nearest edge row.
fn moved_down(frame: &mut image::RgbImage, by: f32) {
    let row = frame.width() as usize * 3;
    let height = frame.height() as usize;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a shift of at most a frame's height"
    )]
    let shift = by.round() as isize;
    let raw: &mut [u8] = frame;
    let source = raw.to_vec();
    for (y, line) in raw.chunks_exact_mut(row).enumerate() {
        let from = (y.cast_signed() - shift).clamp(0, height.cast_signed() - 1);
        let from = from.cast_unsigned() * row;
        line.copy_from_slice(&source[from..from + row]);
    }
}

/// A copy of a frame rotated `degrees` about its centre and shifted
/// `[dx, dy]` pixels, its uncovered border filled from the nearest edge: the
/// camera turned on its mount, or knocked sideways. The rotation is Paeth's
/// three shears, each a shift of whole rows or columns, which the test makes
/// at its own optimisation in a moment rather than resampling every pixel.
fn moved(bytes: &[u8], degrees: f32, [dx, dy]: [f32; 2]) -> Vec<u8> {
    let mut frame = image::load_from_memory(bytes).expect("a frame").to_rgb8();
    if degrees != 0.0 {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a frame's size is a few thousand pixels"
        )]
        let (cx, cy) = (frame.width() as f32 / 2.0, frame.height() as f32 / 2.0);
        let theta = degrees.to_radians();
        let (along, across) = (-(theta / 2.0).tan(), theta.sin());
        rows_shifted(&mut frame, |y| along * (y - cy));
        let mut turned = transposed(&frame);
        rows_shifted(&mut turned, |x| across * (x - cx));
        frame = transposed(&turned);
        rows_shifted(&mut frame, |y| along * (y - cy));
    }
    rows_shifted(&mut frame, |_| dx);
    moved_down(&mut frame, dy);
    encoded(&frame)
}

/// What the journey's camera answers.
#[derive(Debug, Clone)]
enum Shows {
    /// This frame.
    Frame(Vec<u8>),
    /// `404`, with no frame.
    Nothing,
    /// Nothing at all, for longer than a look waits.
    Silence,
}

/// A camera on the loopback address answering every request as the journey
/// last told it to.
struct Camera {
    address: SocketAddr,
    shows: Arc<Mutex<Shows>>,
}

impl Camera {
    /// Start one showing `frame`.
    fn showing(frame: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let address = listener.local_addr().expect("the bound address");
        let shows = Arc::new(Mutex::new(Shows::Frame(frame)));
        let answering = Arc::clone(&shows);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let answering = Arc::clone(&answering);
                std::thread::spawn(move || {
                    let mut head = Vec::new();
                    let mut byte = [0_u8; 1];
                    while !head.ends_with(b"\r\n\r\n")
                        && stream.read(&mut byte).is_ok_and(|n| n == 1)
                    {
                        head.push(byte[0]);
                    }
                    let answer = answering.lock().expect("what is shown").clone();
                    match answer {
                        Shows::Frame(body) => {
                            let _ = write!(
                                stream,
                                "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(&body);
                        }
                        Shows::Nothing => {
                            let _ = stream.write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                        }
                        Shows::Silence => {
                            std::thread::sleep(std::time::Duration::from_secs(8));
                        }
                    }
                });
            }
        });
        Self { address, shows }
    }

    /// Answer `shows` from now on.
    fn shows(&self, shows: Shows) {
        *self.shows.lock().expect("what is shown") = shows;
    }

    /// Where it answers.
    fn url(&self) -> String {
        format!("http://{}/api/frame.jpeg", self.address)
    }
}

/// A world whose idle stood-in machine's camera is `camera`, calibrated by
/// the 2026-11-27 calibration on that camera's stream.
fn world_over(camera: &Camera) -> (World, tempfile::TempDir) {
    let held = tempfile::TempDir::new().expect("a directory for the calibration");
    let file = held.path().join("calibration.json");
    let mut written = calibration();
    written["camera_snapshot_url"] = json!(camera.url());
    std::fs::write(&file, written.to_string()).expect("the calibration is written");
    let url = camera.url();
    let world = World::configured(STOOD_IN, &committed_skill(), None, |document| {
        document["camera"] = json!({
            "snapshot_url": url,
            "calibration": file.display().to_string(),
        });
    });
    // An idle printer: nothing is printing, so nothing but these checks asks
    // the camera for a frame or starts a turn.
    world.wants(Reports::Operational);
    (world, held)
}

/// Check the camera on `sheet` at bed `z` mm, as the operator.
fn check(world: &World, sheet: &str, z: f64) -> Value {
    running::read(
        world,
        &[
            "check-camera",
            "--sheet",
            sheet,
            "--bed-z-mm",
            &z.to_string(),
        ],
    )
}

/// The machine's count of what it was asked to do.
fn commanded(world: &World) -> usize {
    let Printer::StoodIn(machine) = &world.printer else {
        panic!("the camera-check world is not a stood-in machine");
    };
    machine.commanded.load(Ordering::SeqCst)
}

/// Every message a check that cannot say gives names no calibration run.
fn asks_for_no_calibration(answer: &Value) {
    let message = answer["message"].as_str().expect("a message");
    for asking in ["run a calibration", "recalibrat", "calibration run"] {
        assert!(
            !message.contains(asking),
            "an unavailable check asks for a calibration: {answer:#}"
        );
    }
}

/// Every event the log holds, in the order it stored them.
fn logged(world: &World) -> Vec<Value> {
    let mut all: Vec<Value> = Vec::new();
    loop {
        let mut asked = vec!["events".to_owned(), "--limit".to_owned(), "500".to_owned()];
        if let Some(last) = all.last().and_then(|event| event["id"].as_str()) {
            asked.push("--after".to_owned());
            asked.push(last.to_owned());
        }
        let asked: Vec<&str> = asked.iter().map(String::as_str).collect();
        let page = running::read(world, &asked)["events"]
            .as_array()
            .expect("events")
            .clone();
        if page.is_empty() {
            return all;
        }
        all.extend(page);
    }
}

/// The moves within the tolerance, each answered `aligned`: a 4 px shift and a
/// quarter-degree turn.
const WITHIN: [(f32, [f32; 2]); 2] = [(0.0, [4.0, 0.0]), (0.25, [0.0, 0.0])];

/// The moves beyond it, each answered `not_aligned`: from 8 to 60 px along
/// either axis, and turns from half a degree to three.
const BEYOND: [(f32, [f32; 2]); 10] = [
    (0.0, [8.0, 0.0]),
    (0.0, [11.0, 0.0]),
    (0.0, [0.0, -8.0]),
    (0.5, [0.0, 0.0]),
    (1.0, [0.0, 0.0]),
    (0.0, [12.0, 0.0]),
    (0.0, [0.0, -24.0]),
    (0.0, [60.0, 0.0]),
    (1.5, [0.0, 0.0]),
    (3.0, [0.0, 0.0]),
];

/// Every move of [`WITHIN`] and then of [`BEYOND`] made on one frame, in that
/// order. Each copy is a JPEG this unoptimised test encodes in about a second,
/// so the copies of one frame are made side by side rather than one by one.
fn copies_of(frame: &[u8]) -> Vec<Vec<u8>> {
    std::thread::scope(|scope| {
        let making: Vec<_> = WITHIN
            .iter()
            .chain(&BEYOND)
            .map(|(degrees, shift)| scope.spawn(move || moved(frame, *degrees, *shift)))
            .collect();
        making
            .into_iter()
            .map(|copy| copy.join().expect("a copy is made"))
            .collect()
    })
}

/// Every empty frame as captured, on both sheets at every height from 2 to
/// 150 mm, is checked `aligned` with a correction; copies of each of those
/// fourteen frames moved within the tolerance are too; every copy of them moved
/// further is `not_aligned`, and every one moved 12 px or more, or turned 1.5°
/// or more, says its landmarks moved whether or not the sheet could be fitted. The machine is sent nothing, no
/// turn is started, and every check is a `camera_checked` event whose payload
/// the committed schema admits.
pub fn every_empty_sheet_is_checked_aligned_and_every_moved_copy_is_refused() {
    let camera = Camera::showing(empty("smooth-pei", 30));
    let (world, _held) = world_over(&camera);
    let before = commanded(&world);
    let logged_before: Vec<Value> = logged(&world)
        .iter()
        .map(|event| event["id"].clone())
        .collect();
    let mut checked = 0;
    for sheet in SHEETS {
        for z in HEIGHTS_MM {
            camera.shows(Shows::Frame(empty(sheet, z)));
            let captured = check(&world, sheet, f64::from(z));
            the_check_is_aligned(&captured, f64::from(z));
            checked += 1;
        }
    }
    for sheet in SHEETS {
        for z in HEIGHTS_MM {
            let copies = copies_of(&empty(sheet, z));
            let z = f64::from(z);
            for ((degrees, shift), copy) in WITHIN.iter().chain(&BEYOND).zip(copies) {
                camera.shows(Shows::Frame(copy));
                let answer = check(&world, sheet, z);
                if WITHIN.contains(&(*degrees, *shift)) {
                    assert_eq!(
                        answer["verdict"], "aligned",
                        "{sheet} at Z {z} moved {degrees}° {shift:?}, within the tolerance: {answer:#}"
                    );
                } else {
                    the_move_is_refused(&answer, *degrees, *shift);
                }
                checked += 1;
            }
        }
    }
    assert_eq!(
        commanded(&world),
        before,
        "a camera check sends the machine nothing"
    );
    the_checks_are_recorded_and_nothing_else_happened(&world, &logged_before, checked);
}

/// One frame as captured is `aligned`, its translation and residual within
/// their limits, with a correction, no landmark moved, the height as given
/// and a drawn frame that opens.
fn the_check_is_aligned(captured: &Value, z: f64) {
    assert_eq!(captured["verdict"], "aligned", "Z {z}: {captured:#}");
    assert_eq!(
        captured["correction"]["model"], "translation",
        "{captured:#}"
    );
    assert!(
        captured["offset_px"]
            .as_f64()
            .is_some_and(|offset| offset <= 10.0)
    );
    assert!(
        captured["residual_px"]
            .as_f64()
            .is_some_and(|residual| residual <= 5.0)
    );
    assert_eq!(
        (
            captured["offset_limit_px"].as_f64(),
            captured["residual_limit_px"].as_f64()
        ),
        (Some(10.0), Some(5.0))
    );
    assert_eq!(captured["landmarks_moved"], 0, "{captured:#}");
    assert_eq!(captured["bed_z_mm"].as_f64(), Some(z));
    assert_eq!(captured["unavailable_reason"], Value::Null);
    assert!(std::fs::read(captured["image_path"].as_str().expect("a drawn frame")).is_ok());
}

/// One copy moved beyond the tolerance is `not_aligned`, carrying no
/// correction and no cause; moved 12 px or more, or turned 1.5° or more, it
/// says two or more landmarks moved and sends the operator to a calibration
/// run.
fn the_move_is_refused(refused: &Value, degrees: f32, shift: [f32; 2]) {
    assert_eq!(
        refused["verdict"], "not_aligned",
        "moved {degrees}° {shift:?}: {refused:#}"
    );
    assert!(refused.get("correction").is_none(), "{refused:#}");
    assert_eq!(refused["unjudgeable_cause"], Value::Null, "{refused:#}");
    if degrees >= 1.5 || shift[0].hypot(shift[1]) >= 12.0 {
        assert!(
            refused["landmarks_moved"]
                .as_u64()
                .is_some_and(|moved| moved >= 2),
            "moved {degrees}° {shift:?} says its landmarks moved: {refused:#}"
        );
        assert!(
            refused["message"]
                .as_str()
                .is_some_and(|message| message.contains("run a calibration")),
            "{refused:#}"
        );
    }
}

/// Every check is a `camera_checked` event of the printer's, its payload the
/// answer the check gave and one the committed schema admits; and nothing
/// was written beside the checks and their looks: no turn, no print.
fn the_checks_are_recorded_and_nothing_else_happened(
    world: &World,
    logged_before: &[Value],
    checked: usize,
) {
    let schema: Value = printobserver_types::serde_json::from_slice(
        &std::fs::read(root().join("schemas/printobserver-server/CameraCheckedPayload.json"))
            .expect("the committed schema"),
    )
    .expect("JSON");
    let validator = jsonschema::validator_for(&schema).expect("the schema is one");
    let recorded = running::read(
        world,
        &[
            "printer-history",
            "--kinds",
            "camera_checked",
            "--limit",
            "1000",
        ],
    )["events"]
        .as_array()
        .expect("events")
        .clone();
    assert_eq!(recorded.len(), checked, "every check is recorded once");
    for event in &recorded {
        let refused: Vec<String> = validator
            .iter_errors(&event["payload"])
            .map(|error| error.to_string())
            .collect();
        assert!(refused.is_empty(), "{refused:#?}: {event:#}");
        assert_eq!(event["print_id"], Value::Null, "{event:#}");
    }
    let written: Vec<Value> = logged(world)
        .into_iter()
        .filter(|event| !logged_before.contains(&event["id"]))
        .collect();
    for event in &written {
        assert!(
            ["camera_look", "camera_checked"].contains(&event["kind"].as_str().unwrap_or_default()),
            "a camera check wrote something besides its look and its finding: {event:#}"
        );
    }
}

/// The print's three frames with the head over the part are each checked
/// `aligned` at the height the bed stood at when it was taken: a head over the
/// bed is no reason to judge nothing while the sheet's edges and two landmarks
/// stay in view.
pub fn the_prints_frames_with_the_head_over_the_part_are_aligned() {
    let case = "two-colour-box-2026-11-28";
    let camera = Camera::showing(fixture(case, "070026-94b6cef20a02.jpg"));
    let (world, _held) = world_over(&camera);
    for (file, z) in [
        ("070026-94b6cef20a02.jpg", 2.0),
        ("070721-f07bf91246a3.jpg", 4.8),
        ("070922-de189020b6f6.jpg", 6.8),
    ] {
        camera.shows(Shows::Frame(fixture(case, file)));
        let answer = check(&world, "smooth-pei", z);
        assert_eq!(answer["verdict"], "aligned", "{file} at Z {z}: {answer:#}");
    }
}

/// Paint `polygon`'s inside and every landmark's neighbourhood the carrier's
/// dark grey, as a frame with no sheet on the bed and its landmarks hidden.
fn sheet_painted_out(bytes: &[u8]) -> Vec<u8> {
    // Where the 2026-11-27 calibration puts the textured sheet at bed Z 30,
    // its corners pushed 40 px outward: the front-left corner at the frame's
    // foot, the front-right at its right, the back edge above its top, and
    // the back-left at its left.
    let polygon: [[f64; 2]; 5] = [
        [1081.0, 1131.0],
        [1787.0, 303.0],
        [1560.0, -40.0],
        [700.0, -40.0],
        [285.0, 323.0],
    ];
    let inside = |x: f64, y: f64| {
        let mut crossed = false;
        for (at, a) in polygon.iter().enumerate() {
            let b = polygon[(at + 1) % polygon.len()];
            if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
                crossed = !crossed;
            }
        }
        crossed
    };
    let landmarks: Vec<[f64; 2]> = calibration()["landmarks"]
        .as_array()
        .expect("landmarks")
        .iter()
        .map(|landmark| {
            let at = |axis: usize| landmark["center_px"][axis].as_f64().expect("a centre");
            [at(0), at(1)]
        })
        .collect();
    let mut frame = image::load_from_memory(bytes).expect("a frame").to_rgb8();
    for (column, row, pixel) in frame.enumerate_pixels_mut() {
        // A little texture, as a carrier is not a flat field.
        let grain = u8::try_from((column * 31 + row * 17) % 13).unwrap_or(0);
        let (x, y) = (f64::from(column), f64::from(row));
        let hidden = landmarks
            .iter()
            .any(|[u, v]| (x - u).abs() <= 240.0 && (y - v).abs() <= 240.0);
        if inside(x, y) || hidden {
            *pixel = image::Rgb([34 + grain, 34 + grain, 34 + grain]);
        }
    }
    encoded(&frame)
}

/// A frame with everything below its top 30% blacked out.
fn lower_blacked_out(bytes: &[u8]) -> Vec<u8> {
    let mut frame = image::load_from_memory(bytes).expect("a frame").to_rgb8();
    let from = frame.height() * 3 / 10;
    for (_, y, pixel) in frame.enumerate_pixels_mut() {
        if y >= from {
            *pixel = image::Rgb([0, 0, 0]);
        }
    }
    encoded(&frame)
}

/// Every way a check can be unable to say is answered `unavailable` with its
/// own reason: a camera that gives no frame, a look that times out and a
/// frame of another size are the camera's, and name it unavailable; a black
/// frame, a frame with no sheet and its landmarks hidden, and a frame with
/// most of its view blacked out are the fit's, and name what it could not
/// judge. None asks for a calibration run, and none carries a correction.
pub fn every_reason_a_check_cannot_say_is_answered_and_none_asks_for_a_calibration() {
    let base = empty("textured-pei", 30);
    let camera = Camera::showing(base.clone());
    let (world, _held) = world_over(&camera);
    let before = commanded(&world);

    camera.shows(Shows::Nothing);
    let nothing = check(&world, "textured-pei", 30.0);
    camera.shows(Shows::Silence);
    let silent = check(&world, "textured-pei", 30.0);
    let smaller = image::imageops::resize(
        &image::load_from_memory(&base).expect("a frame").to_rgb8(),
        1280,
        720,
        image::imageops::FilterType::Triangle,
    );
    camera.shows(Shows::Frame(encoded(&smaller)));
    let other_size = check(&world, "textured-pei", 30.0);
    for (answer, reason) in [
        (&nothing, "no_frame"),
        (&silent, "look_failed"),
        (&other_size, "frame_mismatch"),
    ] {
        assert_eq!(answer["verdict"], "unavailable", "{answer:#}");
        assert_eq!(answer["unavailable_reason"], reason, "{answer:#}");
        assert_eq!(answer["unjudgeable_cause"], Value::Null, "{answer:#}");
        assert!(
            answer["message"]
                .as_str()
                .is_some_and(|message| message.contains("camera is unavailable")),
            "{answer:#}"
        );
        asks_for_no_calibration(answer);
        assert!(answer.get("correction").is_none(), "{answer:#}");
    }
    assert_eq!(
        (nothing["frame"].clone(), nothing["landmarks_moved"].clone()),
        (Value::Null, Value::Null)
    );
    assert_eq!(silent["image_path"], Value::Null, "{silent:#}");
    assert!(
        other_size["frame"]["sha256"].is_string(),
        "the frame is kept: {other_size:#}"
    );

    let mut black = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut black, 90)
        .encode_image(&image::RgbImage::new(1920, 1080))
        .expect("a black frame encodes");
    camera.shows(Shows::Frame(black));
    let covered = check(&world, "textured-pei", 30.0);
    camera.shows(Shows::Frame(sheet_painted_out(&base)));
    let no_sheet = check(&world, "textured-pei", 30.0);
    camera.shows(Shows::Frame(lower_blacked_out(&base)));
    let mostly_hidden = check(&world, "textured-pei", 30.0);
    for (answer, causes) in [
        (&covered, &["no_sheet_found"][..]),
        (&no_sheet, &["no_sheet_found"][..]),
        (&mostly_hidden, &["sheet_occluded", "landmarks_hidden"][..]),
    ] {
        assert_eq!(answer["verdict"], "unavailable", "{answer:#}");
        assert_eq!(answer["unavailable_reason"], "unjudgeable", "{answer:#}");
        let cause = answer["unjudgeable_cause"].as_str().unwrap_or_default();
        assert!(causes.contains(&cause), "{answer:#}");
        assert!(
            answer["landmarks_moved"]
                .as_u64()
                .is_some_and(|moved| moved < 2),
            "a frame whose landmarks show a move is never unavailable: {answer:#}"
        );
        assert!(
            answer["message"].as_str().is_some_and(
                |message| message.contains("seated") && message.contains("view of it is clear")
            ),
            "{answer:#}"
        );
        asks_for_no_calibration(answer);
        assert!(answer.get("correction").is_none(), "{answer:#}");
    }
    assert!(
        no_sheet["message"]
            .as_str()
            .is_some_and(|message| message.contains("no sheet was found")),
        "{no_sheet:#}"
    );
    assert_eq!(
        commanded(&world),
        before,
        "a camera check sends the machine nothing"
    );
}

/// A start naming a camera check is refused, as a policy refusal naming
/// which, when the check is unknown, did not find the camera aligned, or was
/// made on another sheet than the manifest declares; and goes ahead naming an
/// aligned check of its sheet, its start record carrying it.
pub fn a_start_is_held_to_the_camera_check_it_names() {
    let frame = empty("smooth-pei", 30);
    let camera = Camera::showing(frame.clone());
    let (world, _held) = world_over(&camera);
    let aligned = check(&world, "smooth-pei", 30.0);
    assert_eq!(aligned["verdict"], "aligned", "{aligned:#}");
    camera.shows(Shows::Frame(moved(&frame, 0.0, [20.0, 0.0])));
    let moved_check = check(&world, "smooth-pei", 30.0);
    assert_eq!(moved_check["verdict"], "not_aligned", "{moved_check:#}");
    camera.shows(Shows::Frame(empty("textured-pei", 30)));
    let textured = check(&world, "textured-pei", 30.0);
    assert_eq!(textured["verdict"], "aligned", "{textured:#}");

    let unknown = printobserver_types::PrintId::new().to_string();
    let named = |id: &Value| id.as_str().expect("an identifier").to_owned();
    for (camera_check, objection) in [
        (unknown.clone(), json!({ "objection": "unknown" })),
        (
            named(&moved_check["id"]),
            json!({ "objection": "not_aligned", "verdict": "not_aligned" }),
        ),
        (
            named(&textured["id"]),
            json!({ "objection": "other_sheet", "checked_on": "textured-pei", "declared": "smooth-pei" }),
        ),
    ] {
        world.wants(Reports::Operational);
        let before = commanded(&world);
        let (code, answer) = started_naming(&world, &camera_check);
        assert_eq!(
            code,
            Some(5),
            "a start naming camera check {camera_check} is a policy refusal: {answer:#}"
        );
        assert_eq!(
            answer["record"]["decision"]["rejected"],
            json!({ "camera_check_refused": { "camera_check": camera_check, "objection": objection } }),
            "{answer:#}"
        );
        assert_eq!(
            commanded(&world),
            before,
            "a refused start sends the machine nothing"
        );
    }

    world.wants(Reports::Operational);
    let (code, answer) = started_naming(&world, &named(&aligned["id"]));
    assert_eq!(
        code,
        Some(0),
        "a start naming an aligned check of its sheet: {answer:#}"
    );
    let print_id = answer["record"]["print_id"]
        .as_str()
        .expect("a print")
        .to_owned();
    let history = running::read(
        &world,
        &["history", "--print-id", &print_id, "--limit", "100"],
    );
    let started = history["events"]
        .as_array()
        .expect("events")
        .iter()
        .find(|event| event["kind"] == "print_started")
        .unwrap_or_else(|| panic!("the start is recorded: {history:#}"))
        .clone();
    assert_eq!(
        started["payload"]["camera_check"], aligned["id"],
        "{started:#}"
    );
}

/// Start the walk's printable file as the operator, its manifest on the
/// smooth sheet naming `camera_check`, every check it may override overridden:
/// the exit and the answer.
fn started_naming(world: &World, camera_check: &str) -> (Option<i32>, Value) {
    let file = world.printable_file();
    let mut manifest = crate::walk::manifest_of("start-print", 1.3, &file);
    manifest["camera_check"] = json!(camera_check);
    let manifest = manifest.to_string();
    let ran = running::command(
        world,
        &[
            "start-print",
            "--actor",
            "operator",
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
            "--reason",
            "the camera was checked on the empty sheet",
            "--json",
        ],
    );
    let answer = printobserver_types::serde_json::from_str(&ran.out)
        .unwrap_or_else(|error| panic!("the start answered a document ({error}): {}", ran.said()));
    (ran.code, answer)
}
