//! A chat's attachments in the data folder: kept once each, at most four, listed with their
//! previews, read back only as the bytes their hash names, removed; ids and hashes checked
//! before any path; no link followed; a crash between the steps leaves nothing half-kept.
//! Every picture here is invented bytes.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::redraw::Drawn;

const P1: &str = "00000000-0000-4000-8000-000000000001";
const C1: &str = "00000000-0000-4000-8000-0000000000c1";
const C2: &str = "00000000-0000-4000-8000-0000000000c2";

fn data() -> (tempfile::TempDir, DataDir) {
    let dir = tempfile::tempdir().unwrap();
    let data = DataDir::resolve(Some(dir.path())).unwrap();
    (dir, data)
}

fn jpeg_head(width: u16, height: u16, seed: u8) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
    out.extend(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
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
    // An empty IDAT and IEND, their CRCs not read.
    out.extend([0, 0, 0, 0]);
    out.extend(b"IDAT\0\0\0\0");
    out.extend([0, 0, 0, 0]);
    out.extend(b"IEND\0\0\0\0");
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

/// An invented picture drawn again: distinct bytes per `seed`.
pub(crate) fn redrawn(seed: u8) -> Redrawn {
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

fn keep_seed(data: &DataDir, chat: &str, seed: u8) -> (AttachmentEntry, bool) {
    keep(
        data,
        P1,
        chat,
        redrawn(seed),
        sha256_hex(&[seed]),
        format!("photo {seed}.jpg"),
    )
    .unwrap()
}

fn message(error: AttachmentError) -> String {
    match error {
        AttachmentError::Invalid(message) => message,
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn a_picture_is_kept_once_listed_read_back_and_removed() {
    let (_tmp, data) = data();
    let (kept, new) = keep_seed(&data, C1, 1);
    assert!(new);
    assert_eq!(kept.sha256, sha256_hex(&jpeg_head(96, 72, 1)));
    assert_eq!(kept.fine_sha256, sha256_hex(&jpeg_head(160, 120, 1)));
    assert_eq!((kept.width, kept.height, kept.fine_width), (96, 72, 160));
    assert_eq!(kept.detail, Detail::Normal);
    let (again, new) = keep_seed(&data, C1, 1);
    assert!(!new);
    assert_eq!(again, kept);

    let listed = list(&data, P1, C1).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].sha256, kept.sha256);
    assert_eq!(listed[0].name, "photo 1.jpg");
    let preview = base64::engine::general_purpose::STANDARD
        .decode(&listed[0].preview_png_base64)
        .unwrap();
    assert_eq!(preview, png_head(32, 24, 1));

    for (detail, bytes) in [
        (Detail::Normal, jpeg_head(96, 72, 1)),
        (Detail::Fine, jpeg_head(160, 120, 1)),
    ] {
        assert_eq!(
            read_form(&data, P1, C1, &kept, detail).unwrap(),
            Some(bytes)
        );
    }
    // Another chat of the project holds nothing.
    assert!(list(&data, P1, C2).unwrap().is_empty());
    assert_eq!(entry(&data, P1, C2, &kept.sha256).unwrap(), None);

    let removed = remove(&data, P1, C1, &kept.sha256).unwrap();
    assert_eq!(removed, kept);
    assert!(list(&data, P1, C1).unwrap().is_empty());
    let dir = data.root().join("attachments").join(P1).join(C1);
    let left: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, ["index.json"]);
    assert_eq!(
        message(remove(&data, P1, C1, &kept.sha256).unwrap_err()),
        "That attachment is not with this chat."
    );
}

#[test]
fn a_chat_holds_at_most_four_waiting_pictures() {
    let (_tmp, data) = data();
    for seed in 1..=4 {
        keep_seed(&data, C1, seed);
    }
    assert_eq!(waiting_count(&data, P1, C1).unwrap(), 4);
    let refused = keep(&data, P1, C1, redrawn(5), String::new(), String::new()).unwrap_err();
    assert_eq!(
        message(refused),
        "A message takes at most four pictures: remove one before adding another."
    );
    // The same picture again is not a fifth.
    assert!(!keep_seed(&data, C1, 2).1);
    assert_eq!(list(&data, P1, C1).unwrap().len(), 4);
}

#[test]
fn ids_and_hashes_are_checked_before_any_path_is_built() {
    let (_tmp, data) = data();
    for (project, chat) in [("../x", C1), (P1, "../../etc"), (P1, ""), ("P1", C1)] {
        assert_eq!(
            message(list(&data, project, chat).unwrap_err()),
            "a project or chat id is a Hotend id; this one is not"
        );
    }
    for hash in [
        "../index.json",
        &"A".repeat(64),
        &"a".repeat(63),
        &format!("{}/", "a".repeat(63)),
    ] {
        assert_eq!(
            message(remove(&data, P1, C1, hash).unwrap_err()),
            "an attachment is named by a SHA-256; this is not one"
        );
        assert!(entry(&data, P1, C1, hash).is_err());
    }
    assert!(
        !data.root().join("attachments").exists(),
        "nothing was made"
    );
}

#[cfg(unix)]
#[test]
fn no_step_follows_a_link() {
    let (_tmp, data) = data();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("keep.txt"), b"not Hotend's").unwrap();

    // A folder on the way that is a link is refused, for every step.
    std::fs::create_dir_all(data.root().join("attachments")).unwrap();
    std::os::unix::fs::symlink(outside.path(), data.root().join("attachments").join(P1)).unwrap();
    assert_eq!(
        message(keep(&data, P1, C1, redrawn(1), String::new(), String::new()).unwrap_err()),
        "the attachments folder is not as Hotend left it"
    );
    assert!(list(&data, P1, C1).is_err());
    assert!(remove(&data, P1, C1, &"a".repeat(64)).is_err());
    std::fs::remove_file(data.root().join("attachments").join(P1)).unwrap();

    // A kept file replaced by a link: it is not read, and removing removes the link only.
    let (entry, _) = keep_seed(&data, C1, 1);
    let dir = data.root().join("attachments").join(P1).join(C1);
    let normal = dir.join(format!("{}.jpg", entry.sha256));
    std::fs::remove_file(&normal).unwrap();
    std::os::unix::fs::symlink(outside.path().join("keep.txt"), &normal).unwrap();
    assert_eq!(
        read_form(&data, P1, C1, &entry, Detail::Normal).unwrap(),
        None
    );
    let preview = dir.join(format!("{}.preview.png", entry.sha256));
    std::fs::remove_file(&preview).unwrap();
    std::os::unix::fs::symlink(outside.path().join("keep.txt"), &preview).unwrap();
    assert!(
        list(&data, P1, C1).unwrap().is_empty(),
        "a linked preview is not shown"
    );
    remove(&data, P1, C1, &entry.sha256).unwrap();
    assert_eq!(
        std::fs::read(outside.path().join("keep.txt")).unwrap(),
        b"not Hotend's"
    );
    // An index that is a link is not read either.
    let index = dir.join("index.json");
    std::fs::remove_file(&index).unwrap();
    std::fs::write(outside.path().join("index.json"), b"[]").unwrap();
    std::os::unix::fs::symlink(outside.path().join("index.json"), &index).unwrap();
    assert_eq!(
        message(list(&data, P1, C1).unwrap_err()),
        "the list of this chat's attachments is damaged"
    );
}

#[test]
fn a_crash_between_the_steps_leaves_nothing_half_kept() {
    let (_tmp, data) = data();
    let dir = data.root().join("attachments").join(P1).join(C1);

    // Files written, the index not yet: no attachment is there, and keeping again works.
    std::fs::create_dir_all(&dir).unwrap();
    let picture = redrawn(1);
    std::fs::write(dir.join(format!("{}.jpg", picture.normal.sha256)), b"half").unwrap();
    std::fs::write(dir.join(".index.json.partial"), b"[{\"cut").unwrap();
    assert!(list(&data, P1, C1).unwrap().is_empty());
    let (entry, new) = keep_seed(&data, C1, 1);
    assert!(new);
    assert_eq!(
        read_form(&data, P1, C1, &entry, Detail::Normal).unwrap(),
        Some(jpeg_head(96, 72, 1)),
        "the half file was written over whole"
    );
    assert!(
        !dir.join(".index.json.partial").exists() || {
            // A partial index of an earlier crash may stay; it is never read.
            list(&data, P1, C1).unwrap().len() == 1
        }
    );

    // A form changed or gone after it was kept is not read as that form.
    std::fs::write(dir.join(format!("{}.jpg", entry.fine_sha256)), b"changed").unwrap();
    assert_eq!(
        read_form(&data, P1, C1, &entry, Detail::Fine).unwrap(),
        None
    );
    std::fs::remove_file(dir.join(format!("{}.jpg", entry.sha256))).unwrap();
    assert_eq!(
        read_form(&data, P1, C1, &entry, Detail::Normal).unwrap(),
        None
    );

    // A preview gone or not the PNG the index describes: left out of the list, not broken.
    std::fs::write(
        dir.join(format!("{}.preview.png", entry.sha256)),
        png_head(33, 24, 1),
    )
    .unwrap();
    assert!(list(&data, P1, C1).unwrap().is_empty());

    // A damaged index is said, not guessed at.
    std::fs::write(dir.join("index.json"), b"{not a list").unwrap();
    assert_eq!(
        message(list(&data, P1, C1).unwrap_err()),
        "the list of this chat's attachments is damaged"
    );
}

#[test]
fn the_picked_file_is_read_under_its_cap_and_its_name_cleaned() {
    let tmp = tempfile::tempdir().unwrap();
    let small = tmp.path().join("photo.png");
    std::fs::write(&small, png_head(4, 4, 0)).unwrap();
    assert_eq!(read_picked(&small).unwrap(), png_head(4, 4, 0));
    let big = tmp.path().join("big.png");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(redraw::MAX_PICKED_BYTES + 1)
        .unwrap();
    assert_eq!(
        message(read_picked(&big).unwrap_err()),
        "That file is too large: choose a picture of at most 64 MB."
    );
    assert_eq!(
        message(read_picked(tmp.path()).unwrap_err()),
        "That file could not be opened: choose another one."
    );
    let named = Path::new("/somewhere/a\nphoto\u{202e}gnp.exe   of the lid.png");
    let cleaned = clean_name(named);
    assert!(
        !cleaned.contains('\n') && !cleaned.contains('\u{202e}'),
        "{cleaned:?}"
    );
    assert!(cleaned.ends_with("of the lid.png"), "{cleaned:?}");
    assert!(
        clean_name(&Path::new("/x").join("y".repeat(300)))
            .chars()
            .count()
            <= NAME_CHARS
    );
}

#[test]
fn keeping_a_picture_sweeps_what_the_index_does_not_name() {
    let (tmp, data) = data();
    let (kept, _) = keep_seed(&data, C1, 1);
    let dir = data.root().join("attachments").join(P1).join(C1);
    // Left by a crash: a picture removed from the index but not its files, and partial files.
    let stray = format!("{}.jpg", "b".repeat(64));
    std::fs::write(dir.join(&stray), b"invented").unwrap();
    std::fs::write(dir.join(".index.json.partial"), b"invented").unwrap();
    std::fs::write(
        dir.join(format!(".{}.partial", form_file(&"c".repeat(64)))),
        b"x",
    )
    .unwrap();
    std::fs::create_dir(dir.join("a folder")).unwrap();
    // A link: removed itself, its target outside the folder untouched.
    let outside = tmp.path().join("outside.jpg");
    std::fs::write(&outside, b"the person's own file").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, dir.join("link.jpg")).unwrap();

    let (second, new) = keep_seed(&data, C1, 2);
    assert!(new);
    let mut left: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    let mut expected = vec![
        "a folder".to_owned(),
        "index.json".to_owned(),
        form_file(&kept.sha256),
        form_file(&kept.fine_sha256),
        preview_file(&kept.sha256),
        form_file(&second.sha256),
        form_file(&second.fine_sha256),
        preview_file(&second.sha256),
    ];
    expected.sort();
    assert_eq!(left, expected);
    assert_eq!(std::fs::read(&outside).unwrap(), b"the person's own file");
    assert_eq!(list(&data, P1, C1).unwrap().len(), 2);
}

#[test]
fn a_form_is_read_back_only_as_a_jpeg_of_its_pixels_at_its_size() {
    let (_tmp, data) = data();
    // A form that carries a comment segment, kept as if the engine had written it.
    let mut commented = jpeg_head(96, 72, 9);
    commented.splice(20..20, [0xFF, 0xFE, 0x00, 0x0A]);
    commented.splice(24..24, b"invented".iter().copied());
    let mut drawn = redrawn(9);
    drawn.normal = self::drawn(commented, 96, 72);
    let (entry, _) = keep(&data, P1, C1, drawn, "d".repeat(64), "x.png".to_owned()).unwrap();
    assert_eq!(
        read_form(&data, P1, C1, &entry, Detail::Normal).unwrap(),
        None
    );
    // The fine form of the same picture is whole and read.
    assert!(
        read_form(&data, P1, C1, &entry, Detail::Fine)
            .unwrap()
            .is_some()
    );
    // An index that gives another size than the file states.
    let mut other = entry.clone();
    other.fine_width = 161;
    assert_eq!(
        read_form(&data, P1, C1, &other, Detail::Fine).unwrap(),
        None
    );
}

#[test]
fn sent_pictures_do_not_wait_stay_with_the_chat_and_can_wait_again() {
    let (_tmp, data) = data();
    let kept: Vec<AttachmentEntry> = (1..=4).map(|seed| keep_seed(&data, C1, seed).0).collect();
    let sends: Vec<(String, Detail)> = kept
        .iter()
        .enumerate()
        .map(|(i, e)| {
            (
                e.sha256.clone(),
                if i == 0 { Detail::Fine } else { Detail::Normal },
            )
        })
        .collect();
    mark_sent(&data, P1, C1, "run-1", &sends).unwrap();
    assert_eq!(waiting_count(&data, P1, C1).unwrap(), 0);
    let first = entry(&data, P1, C1, &kept[0].sha256).unwrap().unwrap();
    assert!(!first.waiting);
    assert_eq!(first.sent.len(), 1);
    assert_eq!(first.sent[0].run_id, "run-1");
    assert_eq!(first.sent[0].form_sha256, kept[0].fine_sha256);
    // A fifth picture after four were sent is taken.
    assert!(keep_seed(&data, C1, 5).1);
    // A sent picture is not removed.
    assert_eq!(
        message(remove(&data, P1, C1, &kept[1].sha256).unwrap_err()),
        "That picture was sent with a message and stays with the chat."
    );
    // Taken again, it waits again; removed then, it only stops waiting and stays.
    let (again, now_waiting) = keep_seed(&data, C1, 1);
    assert!(now_waiting && again.waiting);
    assert_eq!(waiting_count(&data, P1, C1).unwrap(), 2);
    let off = remove(&data, P1, C1, &kept[0].sha256).unwrap();
    assert!(!off.waiting);
    assert_eq!(off.sent.len(), 1);
    assert_eq!(
        read_form(&data, P1, C1, &off, Detail::Fine).unwrap(),
        Some(jpeg_head(160, 120, 1))
    );
    let listed = list(&data, P1, C1).unwrap();
    assert_eq!(listed.len(), 5);
    assert!(listed.iter().take(4).all(|a| a.sent && !a.waiting));
    assert!(!listed[4].sent && listed[4].waiting);
}

#[test]
fn a_send_is_recorded_only_for_waiting_pictures_and_all_or_nothing() {
    let (_tmp, data) = data();
    let a = keep_seed(&data, C1, 1).0;
    let b = keep_seed(&data, C1, 2).0;
    mark_sent(
        &data,
        P1,
        C1,
        "run-1",
        &[(a.sha256.clone(), Detail::Normal)],
    )
    .unwrap();
    let before = entries(&data, P1, C1).unwrap();
    for sends in [
        vec![
            (b.sha256.clone(), Detail::Normal),
            (a.sha256.clone(), Detail::Normal),
        ],
        vec![(sha256_hex(b"no such picture"), Detail::Normal)],
    ] {
        assert_eq!(
            message(mark_sent(&data, P1, C1, "run-2", &sends).unwrap_err()),
            "That picture no longer waits to be sent with this chat: add it again."
        );
        assert_eq!(entries(&data, P1, C1).unwrap(), before);
    }
    // Another chat's picture is not this chat's to send.
    assert!(
        mark_sent(
            &data,
            P1,
            C2,
            "run-2",
            &[(b.sha256.clone(), Detail::Normal)]
        )
        .is_err()
    );
}

#[test]
fn the_project_knows_every_kept_form_and_preview_of_its_chats() {
    let (_tmp, data) = data();
    assert!(project_known(&data, P1).unwrap().is_empty());
    let a = keep_seed(&data, C1, 1).0;
    let b = keep_seed(&data, C2, 2).0;
    let known = project_known(&data, P1).unwrap();
    let expected: std::collections::BTreeSet<String> = [
        a.sha256.clone(),
        a.fine_sha256.clone(),
        sha256_hex(&png_head(32, 24, 1)),
        b.sha256.clone(),
        b.fine_sha256.clone(),
        sha256_hex(&png_head(32, 24, 2)),
    ]
    .into_iter()
    .collect();
    assert_eq!(known, expected);
    // Another project knows none of them.
    assert!(
        project_known(&data, "00000000-0000-4000-8000-000000000002")
            .unwrap()
            .is_empty()
    );
    assert!(project_known(&data, "../x").is_err());
}
