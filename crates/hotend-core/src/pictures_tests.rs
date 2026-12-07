//! A report's pictures in the data folder: kept once each, at most three, listed with their
//! previews, read back only as the bytes their hash names, removed; ids and hashes checked
//! before any path; no link followed; a crash between the steps leaves nothing half-kept;
//! every kept file joins the project's known set. Every picture here is invented bytes.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::redraw::Drawn;

const R1: &str = "00000000-0000-4000-8000-0000000000a1";
const R2: &str = "00000000-0000-4000-8000-0000000000a2";
const P1: &str = "00000000-0000-4000-8000-000000000001";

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
        normal: drawn(jpeg_head(96, 72, seed), 96, 72),
        fine: drawn(jpeg_head(160, 120, seed), 160, 120),
        preview: drawn(png_head(32, 24, seed), 32, 24),
        source_format: "png".to_owned(),
        animated: false,
        quality: 88,
        fine_quality: 88,
        fine_subsampling: "4:4:4".to_owned(),
    }
}

fn keep_seed(data: &DataDir, report: &str, seed: u8) -> (PictureEntry, bool) {
    keep(
        data,
        report,
        redrawn(seed),
        sha256_hex(&[seed]),
        format!("print {seed}.jpg"),
    )
    .unwrap()
}

fn folder_of(data: &DataDir, report: &str) -> PathBuf {
    data.root().join("pictures").join(report)
}

#[test]
fn a_report_keeps_both_forms_and_the_preview_once_and_at_most_three() {
    let (_tmp, data) = data();
    assert_eq!(count(&data, R1).unwrap(), 0);
    assert!(list(&data, R1).unwrap().is_empty());
    let (a, added) = keep_seed(&data, R1, 1);
    assert!(added);
    assert_eq!(a.sha256, sha256_hex(&jpeg_head(96, 72, 1)));
    assert_eq!(a.fine_sha256, sha256_hex(&jpeg_head(160, 120, 1)));
    assert_eq!((a.width, a.height), (96, 72));
    assert_eq!((a.fine_width, a.fine_height), (160, 120));
    let (again, added) = keep_seed(&data, R1, 1);
    assert!(!added);
    assert_eq!(again, a);
    keep_seed(&data, R1, 2);
    keep_seed(&data, R1, 3);
    assert_eq!(count(&data, R1).unwrap(), 3);
    let error = keep(&data, R1, redrawn(4), String::new(), String::new()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "A report keeps at most three pictures: remove one before adding another."
    );
    // Another report keeps its own.
    keep_seed(&data, R2, 4);
    assert_eq!(count(&data, R2).unwrap(), 1);

    let shown = list(&data, R1).unwrap();
    assert_eq!(shown.len(), 3);
    assert_eq!(shown[0].sha256, a.sha256);
    assert_eq!(shown[0].name, "print 1.jpg");
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(&shown[0].preview_png_base64)
            .unwrap(),
        png_head(32, 24, 1)
    );
    // The three drawn files of each picture and the index.
    let mut names: Vec<String> = std::fs::read_dir(folder_of(&data, R1))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names.len(), 10, "{names:?}");
    assert!(names.contains(&format!("{}.jpg", a.fine_sha256)));
}

#[test]
fn the_forms_are_read_back_only_as_the_bytes_their_hashes_name() {
    let (_tmp, data) = data();
    let (a, _) = keep_seed(&data, R1, 1);
    let (entry, drawn) = forms(&data, R1, &a.sha256).unwrap().unwrap();
    assert_eq!(entry, a);
    // Byte for byte what was drawn at add.
    assert_eq!(drawn, redrawn(1));
    // Not with another report, nor by a hash it does not keep.
    assert!(forms(&data, R2, &a.sha256).unwrap().is_none());
    assert!(forms(&data, R1, &"b".repeat(64)).unwrap().is_none());
    assert!(forms(&data, R1, "../index").is_err());
    assert!(forms(&data, "../x", &a.sha256).is_err());
    // A form that is no longer the bytes its name gives is not read.
    let file = folder_of(&data, R1).join(format!("{}.jpg", a.fine_sha256));
    std::fs::write(&file, jpeg_head(160, 120, 9)).unwrap();
    assert!(forms(&data, R1, &a.sha256).unwrap().is_none());
    // Nor one at another size than the index gives.
    let (b, _) = keep_seed(&data, R1, 2);
    let mut index = read_index(&folder_of(&data, R1)).unwrap();
    index
        .iter_mut()
        .find(|e| e.sha256 == b.sha256)
        .unwrap()
        .width = 97;
    write_index(&folder_of(&data, R1), &index).unwrap();
    assert!(forms(&data, R1, &b.sha256).unwrap().is_none());
    // Nor a picture whose preview is gone.
    let (c, _) = keep_seed(&data, R1, 3);
    std::fs::remove_file(folder_of(&data, R1).join(format!("{}.preview.png", c.sha256))).unwrap();
    assert!(forms(&data, R1, &c.sha256).unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn no_link_is_followed() {
    let (_tmp, data) = data();
    let (a, _) = keep_seed(&data, R1, 1);
    let outside = tempfile::tempdir().unwrap();
    let file = folder_of(&data, R1).join(format!("{}.jpg", a.sha256));
    let target = outside.path().join("elsewhere.jpg");
    std::fs::write(&target, jpeg_head(96, 72, 1)).unwrap();
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&target, &file).unwrap();
    assert!(forms(&data, R1, &a.sha256).unwrap().is_none());
    // A report folder that is a link is refused.
    std::os::unix::fs::symlink(outside.path(), folder_of(&data, R2)).unwrap();
    assert!(list(&data, R2).is_err());
    assert!(keep(&data, R2, redrawn(2), String::new(), String::new()).is_err());
    // Removing the picture removes the link, not what it names.
    remove(&data, R1, &a.sha256).unwrap();
    assert!(target.exists());
    assert!(std::fs::symlink_metadata(&file).is_err());
}

#[test]
fn files_left_by_a_crash_are_swept_and_removing_leaves_the_rest() {
    let (_tmp, data) = data();
    let (a, _) = keep_seed(&data, R1, 1);
    let dir = folder_of(&data, R1);
    std::fs::write(dir.join(".x.jpg.partial"), b"half").unwrap();
    std::fs::write(
        dir.join(format!("{}.jpg", "c".repeat(64))),
        b"no index names it",
    )
    .unwrap();
    let (b, _) = keep_seed(&data, R1, 2);
    assert!(!dir.join(".x.jpg.partial").exists());
    assert!(!dir.join(format!("{}.jpg", "c".repeat(64))).exists());
    let left = remove(&data, R1, &a.sha256).unwrap();
    assert_eq!(left, a);
    let shown = list(&data, R1).unwrap();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].sha256, b.sha256);
    assert!(!dir.join(format!("{}.jpg", a.sha256)).exists());
    assert!(!dir.join(format!("{}.jpg", a.fine_sha256)).exists());
    assert!(!dir.join(format!("{}.preview.png", a.sha256)).exists());
    assert_eq!(
        remove(&data, R1, &a.sha256).unwrap_err().to_string(),
        "That picture is not with this report."
    );
    assert!(remove(&data, R1, "nope").is_err());
}

#[test]
fn every_kept_report_file_joins_the_known_set() {
    let (_tmp, data) = data();
    assert!(all_known(&data).unwrap().is_empty());
    let (a, _) = keep_seed(&data, R1, 1);
    let (b, _) = keep_seed(&data, R2, 2);
    // A file no index names counts too.
    let stray = format!("{}.jpg", "d".repeat(64));
    std::fs::write(folder_of(&data, R2).join(&stray), b"stray").unwrap();
    let expected: std::collections::BTreeSet<String> = [
        a.sha256.clone(),
        a.fine_sha256.clone(),
        sha256_hex(&png_head(32, 24, 1)),
        b.sha256.clone(),
        b.fine_sha256.clone(),
        sha256_hex(&png_head(32, 24, 2)),
        "d".repeat(64),
    ]
    .into_iter()
    .collect();
    assert_eq!(all_known(&data).unwrap(), expected);
    // Every project's known set holds the report pictures as well.
    let known = crate::attachments::project_known(&data, P1).unwrap();
    assert!(expected.is_subset(&known));
}
