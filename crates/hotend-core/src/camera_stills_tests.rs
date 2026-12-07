//! The camera's stills of a print: asked for after the first layer, on the interval, at the
//! last layer and at the end; kept once each under the print's folder, listed with their
//! previews, read back only as the bytes their hash names, removed all at once; a run of
//! failed check-ins makes the camera rest. Every picture here is invented bytes.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::redraw::Drawn;

const J1: &str = "00000000-0000-4000-8000-0000000000b1";
const J2: &str = "00000000-0000-4000-8000-0000000000b2";
const MINUTE: i64 = 60 * 1000;

fn data() -> (tempfile::TempDir, DataDir) {
    let dir = tempfile::tempdir().unwrap();
    let data = DataDir::resolve(Some(dir.path())).unwrap();
    (dir, data)
}

fn jpeg_head(width: u16, height: u16, seed: u8) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
    out.extend(b"JFIF");
    out.extend([0, 1, 1, 0, 0, 1, 0, 1, 0, 0]);
    out.extend([0xFF, 0xC0, 0x00, 0x11, 0x08]);
    out.extend(height.to_be_bytes());
    out.extend(width.to_be_bytes());
    out.extend([0x03, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01]);
    out.extend([0xFF, 0xDA, 0x00, 0x08, seed, 0, 0, 0, 0, 0, 0xFF, 0xD9]);
    out
}

fn png_head(width: u32, height: u32, seed: u8) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend([0, 0, 0, 13]);
    out.extend(b"IHDR");
    out.extend(width.to_be_bytes());
    out.extend(height.to_be_bytes());
    out.extend([8, 2, 0, 0, 0, seed, 0, 0, 0]);
    out.extend([0, 0, 0, 0]);
    out.extend(b"IDAT");
    out.extend([0, 0, 0, 0]);
    out.extend([0, 0, 0, 0]);
    out.extend(b"IEND");
    out.extend([0, 0, 0, 0]);
    out
}

fn drawn(bytes: Vec<u8>, width: u32, height: u32) -> Drawn {
    Drawn {
        sha256: sha256_hex(&bytes),
        bytes,
        width,
        height,
    }
}

fn redrawn(seed: u8) -> Redrawn {
    Redrawn {
        normal: drawn(jpeg_head(96, 54, seed), 96, 54),
        fine: drawn(jpeg_head(160, 90, seed), 160, 90),
        preview: drawn(png_head(32, 18, seed), 32, 18),
        source_format: "png".to_owned(),
        animated: false,
        quality: 88,
        fine_quality: 88,
        fine_subsampling: "4:4:4".to_owned(),
    }
}

fn request(job_id: &str, moment: Moment, layer: u32) -> StillRequest {
    StillRequest {
        job_id: job_id.to_owned(),
        moment,
        layer: Some(layer),
        total_layers: Some(100),
    }
}

fn printing(layer: u32, total: u32, remaining_minutes: u32) -> Seen {
    Seen {
        printing: true,
        layer: Some(layer),
        total_layers: Some(total),
        remaining_minutes: Some(remaining_minutes),
        ended: false,
    }
}

#[test]
fn a_print_is_looked_at_after_its_first_layer_on_the_interval_at_its_last_layer_and_end() {
    let mut plan = StillPlan::default();
    // Heating and the first layer ask for nothing.
    let heating = Seen {
        printing: false,
        ..printing(0, 100, 120)
    };
    assert_eq!(plan.due(heating, 0), None);
    assert_eq!(plan.due(printing(1, 100, 120), 0), None);
    assert_eq!(plan.due(printing(1, 100, 118), 2 * MINUTE), None);
    // The second layer means the first is done.
    assert_eq!(
        plan.due(printing(2, 100, 115), 5 * MINUTE),
        Some(Moment::FirstLayer)
    );
    assert_eq!(plan.due(printing(3, 100, 114), 6 * MINUTE), None);
    // A two-hour print: its length / 40 is three minutes, so the interval is five.
    assert_eq!(plan.due(printing(4, 100, 112), 9 * MINUTE), None);
    assert_eq!(
        plan.due(printing(5, 100, 110), 10 * MINUTE),
        Some(Moment::Interval)
    );
    assert_eq!(plan.due(printing(6, 100, 106), 14 * MINUTE), None);
    assert_eq!(
        plan.due(printing(7, 100, 105), 15 * MINUTE),
        Some(Moment::Interval)
    );
    // A pause asks for nothing, and the time goes on.
    let paused = Seen {
        printing: false,
        ..printing(7, 100, 105)
    };
    assert_eq!(plan.due(paused, 30 * MINUTE), None);
    assert_eq!(
        plan.due(printing(100, 100, 1), 31 * MINUTE),
        Some(Moment::LastLayer)
    );
    // No interval after the last layer.
    assert_eq!(plan.due(printing(100, 100, 0), 60 * MINUTE), None);
    let end = Seen {
        ended: true,
        printing: false,
        ..Seen::default()
    };
    assert_eq!(plan.due(end, 61 * MINUTE), Some(Moment::End));
    // Nothing after the end.
    assert_eq!(plan.due(end, 62 * MINUTE), None);
    assert_eq!(plan.due(printing(2, 100, 1), 90 * MINUTE), None);
}

#[test]
fn a_long_print_is_looked_at_every_fortieth_of_its_length_and_at_most_sixty_times() {
    let mut plan = StillPlan::default();
    assert_eq!(plan.due(printing(1, 1000, 400), 0), None);
    assert_eq!(
        plan.due(printing(2, 1000, 400), MINUTE),
        Some(Moment::FirstLayer)
    );
    // About 400 minutes in all: an interval of a little more than ten minutes.
    assert_eq!(plan.due(printing(3, 1000, 391), 11 * MINUTE), None);
    assert_eq!(
        plan.due(printing(3, 1000, 390), 12 * MINUTE),
        Some(Moment::Interval)
    );
    // A printer that never reaches the end of its count still stops at sixty.
    let mut plan = StillPlan::default();
    plan.due(printing(2, 1000, 0), 0);
    let mut intervals = 0;
    for minute in 1..2000 {
        if plan.due(printing(5, 1000, 0), minute * MINUTE) == Some(Moment::Interval) {
            intervals += 1;
        }
    }
    assert_eq!(intervals, MAX_INTERVAL_STILLS);
}

#[test]
fn an_end_seen_first_is_looked_at_and_unknown_layers_never_ask_for_the_first_or_last() {
    let mut plan = StillPlan::default();
    let end = Seen {
        ended: true,
        ..Seen::default()
    };
    assert_eq!(plan.due(end, 0), Some(Moment::End));

    let mut plan = StillPlan::default();
    let unknown = Seen {
        printing: true,
        ..Seen::default()
    };
    for minute in 0..30 {
        assert_eq!(plan.due(unknown, minute * MINUTE), None);
    }
}

#[test]
fn a_still_is_kept_once_listed_with_its_preview_and_read_back_by_its_hash() {
    let (_dir, data) = data();
    let first = redrawn(1);
    assert!(keep(&data, &request(J1, Moment::FirstLayer, 2), &first).unwrap());
    assert!(!keep(&data, &request(J1, Moment::Interval, 9), &first).unwrap());
    assert!(keep(&data, &request(J1, Moment::Interval, 9), &redrawn(2)).unwrap());

    let shown = list(&data, J1).unwrap();
    assert_eq!(shown.job_id, J1);
    assert!(!shown.rested);
    assert_eq!(shown.stills.len(), 2);
    assert_eq!(shown.stills[0].sha256, first.normal.sha256);
    assert_eq!(shown.stills[0].moment, Moment::FirstLayer);
    assert_eq!(shown.stills[0].layer, Some(2));
    assert_eq!(shown.stills[1].moment, Moment::Interval);
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(&shown.stills[0].preview_png_base64)
            .unwrap(),
        first.preview.bytes
    );
    assert!(list(&data, J2).unwrap().stills.is_empty(), "prints apart");

    let form = normal_form(&data, J1, &first.normal.sha256)
        .unwrap()
        .unwrap();
    assert_eq!(form.bytes, first.normal.bytes);
    assert_eq!((form.width, form.height), (96, 54));
    assert!(
        normal_form(&data, J2, &first.normal.sha256)
            .unwrap()
            .is_none()
    );
    // Changed bytes are not the still any more.
    let file = data
        .root()
        .join("camera")
        .join(J1)
        .join(format!("{}.jpg", first.normal.sha256));
    std::fs::write(&file, jpeg_head(96, 54, 9)).unwrap();
    assert!(
        normal_form(&data, J1, &first.normal.sha256)
            .unwrap()
            .is_none()
    );
    // A preview that is not what the index says is left out of the list.
    let preview = data
        .root()
        .join("camera")
        .join(J1)
        .join(format!("{}.preview.png", first.normal.sha256));
    std::fs::write(&preview, png_head(10, 10, 1)).unwrap();
    assert_eq!(list(&data, J1).unwrap().stills.len(), 1);
}

#[test]
fn a_print_keeps_at_most_its_cap() {
    let (_dir, data) = data();
    for seed in 0..MAX_PER_PRINT {
        let seed = u8::try_from(seed).unwrap();
        assert!(keep(&data, &request(J1, Moment::Interval, 5), &redrawn(seed)).unwrap());
    }
    let error = keep(&data, &request(J1, Moment::End, 100), &redrawn(200)).unwrap_err();
    assert!(
        error.to_string().contains("no more camera pictures"),
        "{error}"
    );
}

#[test]
fn three_failed_check_ins_in_a_row_make_the_camera_rest_and_a_still_between_resets_the_run() {
    let (_dir, data) = data();
    assert!(!resting(&data, J1).unwrap());
    assert!(!failed(&data, J1).unwrap());
    assert!(!failed(&data, J1).unwrap());
    keep(&data, &request(J1, Moment::Interval, 5), &redrawn(1)).unwrap();
    assert!(!failed(&data, J1).unwrap());
    assert!(!failed(&data, J1).unwrap());
    assert!(!resting(&data, J1).unwrap());
    assert!(failed(&data, J1).unwrap());
    assert!(resting(&data, J1).unwrap());
    assert!(list(&data, J1).unwrap().rested);
    assert_eq!(list(&data, J1).unwrap().stills.len(), 1, "the still stays");
    assert!(!resting(&data, J2).unwrap(), "prints apart");
}

#[test]
fn removing_a_prints_stills_removes_its_files_and_record_and_nothing_else() {
    let (_dir, data) = data();
    keep(&data, &request(J1, Moment::FirstLayer, 2), &redrawn(1)).unwrap();
    keep(&data, &request(J1, Moment::Interval, 7), &redrawn(2)).unwrap();
    failed(&data, J1).unwrap();
    keep(&data, &request(J2, Moment::FirstLayer, 2), &redrawn(3)).unwrap();
    let leftover = data.root().join("camera").join(J1).join("stray.partial");
    std::fs::write(&leftover, b"x").unwrap();

    assert_eq!(remove_all(&data, J1).unwrap(), 2);
    assert!(!data.root().join("camera").join(J1).exists());
    let after = list(&data, J1).unwrap();
    assert!(after.stills.is_empty() && !after.rested);
    assert_eq!(list(&data, J2).unwrap().stills.len(), 1);
    assert_eq!(remove_all(&data, J1).unwrap(), 0, "nothing left to remove");
}

#[test]
fn ids_and_hashes_are_checked_before_any_path_and_no_link_is_followed() {
    let (_dir, data) = data();
    for bad in ["", "..", "../x", "a/b", "not-an-id"] {
        assert!(
            matches!(list(&data, bad), Err(StillError::Invalid(_))),
            "{bad}"
        );
        assert!(matches!(
            remove_all(&data, bad),
            Err(StillError::Invalid(_))
        ));
    }
    assert!(matches!(
        normal_form(&data, J1, "../index.json"),
        Err(StillError::Invalid(_))
    ));
    #[cfg(unix)]
    {
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(data.root()).unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), data.root().join("camera")).unwrap();
        assert!(matches!(
            keep(&data, &request(J1, Moment::End, 1), &redrawn(1)),
            Err(StillError::Invalid(_))
        ));
        assert!(matches!(list(&data, J1), Err(StillError::Invalid(_))));
        assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 0);
    }
}

#[test]
fn a_damaged_record_is_said_so_and_can_still_be_removed() {
    let (_dir, data) = data();
    keep(&data, &request(J1, Moment::FirstLayer, 2), &redrawn(1)).unwrap();
    let index = data.root().join("camera").join(J1).join(INDEX);
    std::fs::write(&index, b"{not json").unwrap();
    assert!(matches!(list(&data, J1), Err(StillError::Invalid(_))));
    assert_eq!(remove_all(&data, J1).unwrap(), 0);
    assert!(!data.root().join("camera").join(J1).exists());
}

#[test]
fn the_stills_of_the_jobs_named_are_removed_and_a_bad_name_removes_nothing() {
    let (_dir, data) = data();
    const J3: &str = "00000000-0000-4000-8000-0000000000b3";
    keep(&data, &request(J1, Moment::FirstLayer, 2), &redrawn(1)).unwrap();
    keep(&data, &request(J2, Moment::FirstLayer, 2), &redrawn(2)).unwrap();
    keep(&data, &request(J2, Moment::End, 9), &redrawn(3)).unwrap();
    keep(&data, &request(J3, Moment::End, 9), &redrawn(4)).unwrap();
    let bad = [J1.to_owned(), "../camera".to_owned()];
    assert!(matches!(
        remove_for_jobs(&data, &bad),
        Err(StillError::Invalid(_))
    ));
    assert_eq!(list(&data, J1).unwrap().stills.len(), 1, "nothing removed");
    let named = [J1.to_owned(), J2.to_owned()];
    assert_eq!(remove_for_jobs(&data, &named).unwrap(), 3);
    assert!(!data.root().join("camera").join(J1).exists());
    assert!(!data.root().join("camera").join(J2).exists());
    assert_eq!(
        list(&data, J3).unwrap().stills.len(),
        1,
        "another job keeps its own"
    );
}

#[test]
fn a_look_is_kept_with_its_still_counted_for_the_print_and_shown() {
    let (_dir, data) = data();
    let first = redrawn(1);
    keep(&data, &request(J1, Moment::FirstLayer, 2), &first).unwrap();
    assert_eq!(looks(&data, J1).unwrap(), 0);
    let look = crate::camera_check::CheckRecord {
        outcome: "ok".to_owned(),
        reading: Some(crate::camera_check::Reading {
            reading: "worth_a_look".to_owned(),
            kind: "warping".to_owned(),
            sentence: "A corner may be lifting.".to_owned(),
        }),
        provider: "anthropic".to_owned(),
        model: "m".to_owned(),
        sent_side: 1024,
        sent_bytes: 900_000,
        overview_stills: 0,
        usage: serde_json::json!({}),
        at_ms: 5,
    };
    assert!(record_look(&data, J1, &first.normal.sha256, look.clone()).unwrap());
    assert_eq!(looks(&data, J1).unwrap(), 1);
    let shown = list(&data, J1).unwrap();
    let seen = shown.stills[0].look.clone().unwrap();
    assert_eq!(seen.outcome, "ok");
    assert_eq!(seen.reading.unwrap().kind, "warping");
    // A still the print no longer keeps keeps no look, and it is not counted.
    assert!(!record_look(&data, J1, &redrawn(2).normal.sha256, look).unwrap());
    assert_eq!(looks(&data, J1).unwrap(), 1);
}
