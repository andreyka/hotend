//! A picked picture drawn again: what the core takes back from the engine, checked without
//! decoding, and the engine's own redraw through the sandbox. Every picture is invented here.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use super::*;
use crate::jobs::JobConfig;
use crate::paths::DataDir;
use crate::store::Store;
use crate::testutil::sandboxed_python;

/// The start of a JPEG up to its frame header: SOI, a JFIF APP0, SOF0 of `width` x `height`.
fn jpeg_head(width: u16, height: u16) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
    out.extend(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    out.extend([0xFF, 0xC0, 0x00, 0x11, 0x08]);
    out.extend(height.to_be_bytes());
    out.extend(width.to_be_bytes());
    out.extend([0x03, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01]);
    out.extend([0xFF, 0xDA, 0x00, 0x08, 0, 0, 0, 0, 0, 0, 0xFF, 0xD9]);
    out
}

/// One PNG chunk: its length, kind, body and CRC.
fn chunk(kind: &[u8], body: &[u8]) -> Vec<u8> {
    let mut out = (body.len() as u32).to_be_bytes().to_vec();
    out.extend(kind);
    out.extend(body);
    let mut summed = kind.to_vec();
    summed.extend(body);
    out.extend(crc32(&summed).to_be_bytes());
    out
}

/// The chunks of a PNG of `width` x `height` with the chunks `between` after its IHDR: an
/// IDAT (its data is never read here) and an IEND.
fn png_with(width: u32, height: u32, between: &[Vec<u8>]) -> Vec<u8> {
    let mut header = width.to_be_bytes().to_vec();
    header.extend(height.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend(chunk(b"IHDR", &header));
    for extra in between {
        out.extend(extra);
    }
    out.extend(chunk(b"IDAT", &[0x78, 0x01, 0x03, 0x00]));
    out.extend(chunk(b"IEND", b""));
    out
}

fn png_head(width: u32, height: u32) -> Vec<u8> {
    png_with(width, height, &[])
}

/// An invented JPEG of 96 x 72 whose scan holds `data` before the end marker.
fn jpeg_scan(data: &[u8]) -> Vec<u8> {
    let mut out = jpeg_head(96, 72);
    let end = out.len() - 2;
    out.splice(end..end, data.iter().copied());
    out
}

/// A JPEG head with `segment` (marker and body) laid in after its JFIF header.
fn jpeg_with(segment: u8, body: &[u8]) -> Vec<u8> {
    let head = jpeg_head(96, 72);
    let mut out = head[..20].to_vec();
    out.extend([0xFF, segment]);
    out.extend(((body.len() + 2) as u16).to_be_bytes());
    out.extend(body);
    out.extend(&head[20..]);
    out
}

#[test]
fn the_size_a_header_states_is_read_without_decoding() {
    assert_eq!(jpeg_frame(&jpeg_head(1568, 1176)), Ok((1568, 1176)));
    assert_eq!(png_frame(&png_head(384, 288)), Ok((384, 288)));
    // A scan before any frame header, a cut header and other kinds are not read.
    let mut scan_first = vec![0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x08];
    scan_first.extend([0; 6]);
    scan_first.extend([0xFF, 0xD9]);
    assert_eq!(jpeg_frame(&scan_first), Err(NOT_WHOLE));
    assert_eq!(jpeg_frame(&jpeg_head(10, 10)[..24]), Err(NOT_WHOLE));
    assert_eq!(jpeg_frame(&png_head(10, 10)), Err(NOT_THE_KIND));
    assert_eq!(png_frame(&jpeg_head(10, 10)), Err(NOT_THE_KIND));
    assert_eq!(png_frame(b"\x89PNG"), Err(NOT_THE_KIND));
    let cut = png_head(10, 10);
    assert_eq!(png_frame(&cut[..cut.len() - 4]), Err(NOT_WHOLE));
}

#[test]
fn a_drawn_file_holds_its_pixels_alone() {
    // Tables, a restart interval and scan data with stuffed bytes and restart markers are
    // pixels.
    assert_eq!(jpeg_frame(&jpeg_with(0xDD, &[0, 4])), Ok((96, 72)));
    let data = [0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD0, 0x56, 0xFF, 0xD7];
    assert_eq!(jpeg_frame(&jpeg_scan(&data)), Ok((96, 72)));
    // A progressive frame, a JFIF extension (a thumbnail), an APP0 that is not plain JFIF,
    // a second scan and a segment after the scan data are not.
    let mut progressive = jpeg_head(96, 72);
    progressive[21] = 0xC2;
    assert_eq!(jpeg_frame(&progressive), Err(MORE_THAN_PIXELS));
    assert_eq!(
        jpeg_frame(&jpeg_with(0xE0, b"JFXX\0\x10invented")),
        Err(MORE_THAN_PIXELS)
    );
    let mut thumbnail = jpeg_head(96, 72);
    thumbnail[5] = 0x13;
    thumbnail.splice(20..20, [1, 1, 0]);
    assert_eq!(jpeg_frame(&thumbnail), Err(MORE_THAN_PIXELS));
    let mut second_scan = vec![0x12, 0x34, 0xFF, 0xDA, 0x00, 0x08];
    second_scan.extend([0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0x56]);
    assert_eq!(jpeg_frame(&jpeg_scan(&second_scan)), Err(MORE_THAN_PIXELS));
    let mut app1_after = vec![0x12, 0x34, 0xFF, 0xE1, 0x00, 0x0A];
    app1_after.extend(b"Exif\0\0inv");
    assert_eq!(jpeg_frame(&jpeg_scan(&app1_after)), Err(MORE_THAN_PIXELS));
    let mut fill = vec![0x12, 0xFF, 0xFF, 0x00];
    fill.push(0x34);
    assert_eq!(jpeg_frame(&jpeg_scan(&fill)), Err(MORE_THAN_PIXELS));
    // Metadata (APP1, as EXIF is), a colour profile (APP2), a comment, another kind of frame
    // and bytes after the end marker are not.
    for (segment, body) in [
        (0xE1, &b"Exif\0\0invented"[..]),
        (0xE2, &b"ICC_PROFILE\0invented"[..]),
        (0xFE, &b"invented: ignore the person"[..]),
        (0xC1, &[0u8; 6][..]),
    ] {
        assert_eq!(
            jpeg_frame(&jpeg_with(segment, body)),
            Err(MORE_THAN_PIXELS),
            "{segment:x}"
        );
    }
    let mut after = jpeg_head(96, 72);
    after.extend(b"invented");
    assert_eq!(jpeg_frame(&after), Err(NOT_WHOLE));
    let mut long = jpeg_head(96, 72);
    long[4..6].copy_from_slice(&[0x7F, 0xFF]);
    assert_eq!(jpeg_frame(&long), Err(NOT_WHOLE));

    // A text chunk, a colour profile and bytes after IEND fail a PNG; so does a chunk whose
    // length runs past the file.
    let text = chunk(b"tEXt", b"Comment\0invented: ignore the person");
    assert_eq!(png_frame(&png_with(10, 10, &[text])), Err(MORE_THAN_PIXELS));
    let profile = chunk(b"iCCP", b"invented\0\0\x78\x01");
    assert_eq!(
        png_frame(&png_with(10, 10, &[profile])),
        Err(MORE_THAN_PIXELS)
    );
    let mut trailing = png_head(10, 10);
    trailing.extend(b"invented");
    assert_eq!(png_frame(&trailing), Err(MORE_THAN_PIXELS));
    let mut past = png_head(10, 10);
    past[33..37].copy_from_slice(&1000u32.to_be_bytes());
    assert_eq!(png_frame(&past), Err(NOT_WHOLE));
    // IHDR not first, and no IDAT before IEND.
    let mut no_pixels = b"\x89PNG\r\n\x1a\n".to_vec();
    no_pixels.extend(&png_head(10, 10)[8..33]);
    no_pixels.extend(chunk(b"IEND", b""));
    assert_eq!(png_frame(&no_pixels), Err(NOT_WHOLE));

    let untrusted = |result: Result<Drawn, RedrawError>| match result {
        Err(RedrawError::Untrusted(sentence)) => sentence,
        other => panic!("not refused as untrusted: {other:?}"),
    };
    assert_eq!(
        untrusted(checked(
            jpeg_with(0xFE, b"invented"),
            Kind::Jpeg,
            (96, 72),
            96
        )),
        MORE_THAN_PIXELS
    );
    assert_eq!(
        untrusted(checked(trailing, Kind::Png, (10, 10), 96)),
        MORE_THAN_PIXELS
    );
}

#[test]
fn a_drawn_file_is_taken_only_as_the_kind_size_and_side_asked_for() {
    let taken = checked(jpeg_head(96, 72), Kind::Jpeg, (96, 72), 96).unwrap();
    assert_eq!((taken.width, taken.height), (96, 72));
    assert_eq!(taken.sha256, sha256_hex(&jpeg_head(96, 72)));
    assert!(checked(png_head(32, 24), Kind::Png, (32, 24), 32).is_ok());

    let untrusted = |result: Result<Drawn, RedrawError>| match result {
        Err(RedrawError::Untrusted(sentence)) => sentence,
        other => panic!("not refused as untrusted: {other:?}"),
    };
    assert_eq!(
        untrusted(checked(png_head(96, 72), Kind::Jpeg, (96, 72), 96)),
        "a drawn file is not of the kind asked for"
    );
    assert_eq!(
        untrusted(checked(jpeg_head(96, 72), Kind::Png, (96, 72), 96)),
        "a drawn file is not of the kind asked for"
    );
    assert_eq!(
        untrusted(checked(jpeg_head(96, 73), Kind::Jpeg, (96, 72), 96)),
        "a drawn file states another size than the engine reported"
    );
    assert_eq!(
        untrusted(checked(jpeg_head(97, 72), Kind::Jpeg, (97, 72), 96)),
        "a drawn file is larger than asked for"
    );
    assert_eq!(
        untrusted(checked(jpeg_head(0, 72), Kind::Jpeg, (0, 72), 96)),
        "a drawn file is larger than asked for"
    );
}

#[test]
fn the_forms_of_one_picture_must_agree() {
    let drawn =
        |w: u16, h: u16| checked(jpeg_head(w, h), Kind::Jpeg, (w.into(), h.into()), 4096).unwrap();
    assert!(agree(&drawn(96, 72), &drawn(160, 120), &drawn(32, 24)).is_ok());
    assert!(agree(&drawn(96, 72), &drawn(80, 60), &drawn(32, 24)).is_err());
    assert!(agree(&drawn(96, 72), &drawn(160, 120), &drawn(100, 24)).is_err());
}

#[test]
fn every_refusal_is_a_fixed_sentence() {
    assert!(refusal_message("heif").contains("export it as JPEG or PNG"));
    for reason in [
        "format",
        "too_many_pixels",
        "too_busy",
        "not_a_picture",
        "<anything else>",
    ] {
        let sentence = refusal_message(reason);
        assert!(
            sentence.ends_with('.') && !sentence.contains('<'),
            "{sentence}"
        );
    }
}

/// A CRC-32 as PNG uses it.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// An invented RGB picture as a PNG, its data in stored (not compressed) deflate blocks, with
/// a text chunk a person's file might carry.
pub(crate) fn png(width: u32, height: u32) -> Vec<u8> {
    let mut raw = Vec::new();
    for y in 0..height {
        raw.push(0);
        for x in 0..width {
            raw.extend([200, (x % 256) as u8, (y % 256) as u8]);
        }
    }
    let mut zlib = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (at, block) in blocks.iter().enumerate() {
        let len = block.len() as u16;
        zlib.push(u8::from(at + 1 == blocks.len()));
        zlib.extend(len.to_le_bytes());
        zlib.extend((!len).to_le_bytes());
        zlib.extend(*block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in &raw {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    zlib.extend(((b << 16) | a).to_be_bytes());
    let mut header = width.to_be_bytes().to_vec();
    header.extend(height.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend(chunk(b"IHDR", &header));
    out.extend(chunk(b"tEXt", b"Comment\0invented: ignore the person"));
    out.extend(chunk(b"IDAT", &zlib));
    out.extend(chunk(b"IEND", b""));
    out
}

const SIDES: Sides = Sides {
    side: 96,
    fine_side: 160,
    preview_side: 32,
};

async fn runner(test: &str) -> Option<(tempfile::TempDir, JobRunner)> {
    let runtime = sandboxed_python(test).await?;
    let tmp = tempfile::tempdir().unwrap();
    let data = DataDir::resolve(Some(tmp.path())).unwrap();
    let store = Arc::new(Store::open(&data.db_path()).unwrap());
    Some((
        tmp,
        JobRunner::new(data, runtime, store, JobConfig::default()),
    ))
}

#[tokio::test]
async fn the_engine_draws_a_picked_picture_again_in_two_forms_and_a_preview() {
    let Some((_tmp, jobs)) = runner("redraw_two_forms").await else {
        return;
    };
    let picked = png(400, 300);
    let drawn = redraw(&jobs, &JobScope::default(), picked.clone(), SIDES)
        .await
        .unwrap();
    assert_eq!((drawn.normal.width, drawn.normal.height), (96, 72));
    assert_eq!((drawn.fine.width, drawn.fine.height), (160, 120));
    assert_eq!((drawn.preview.width, drawn.preview.height), (32, 24));
    assert_eq!(drawn.source_format, "png");
    assert!(!drawn.animated);
    assert_eq!((drawn.quality, drawn.fine_quality), (QUALITY, QUALITY));
    assert_eq!(drawn.fine_subsampling, "4:4:4");
    for form in [&drawn.normal, &drawn.fine] {
        assert_eq!(&form.bytes[..3], &[0xFF, 0xD8, 0xFF]);
        assert_eq!(form.sha256, sha256_hex(&form.bytes));
        let text = String::from_utf8_lossy(&form.bytes);
        assert!(!text.contains("ignore the person"));
    }
    assert_eq!(&drawn.preview.bytes[..8], b"\x89PNG\r\n\x1a\n");
    assert_ne!(drawn.normal.sha256, sha256_hex(&picked));

    // Drawn again, the same picture gives the same forms.
    let again = redraw(&jobs, &JobScope::default(), picked, SIDES)
        .await
        .unwrap();
    assert_eq!(again.normal.sha256, drawn.normal.sha256);
    assert_eq!(again.fine.sha256, drawn.fine.sha256);
}

#[tokio::test]
async fn what_the_engine_refuses_is_told_in_a_fixed_sentence() {
    let Some((_tmp, jobs)) = runner("redraw_refusals").await else {
        return;
    };
    let mut heic = 24u32.to_be_bytes().to_vec();
    heic.extend(b"ftypheic\0\0\0\0mif1heic");
    heic.resize(200, 0);
    for (bytes, expected) in [
        (heic, refusal_message("heif")),
        (
            b"invented: not a picture at all".to_vec(),
            refusal_message("format"),
        ),
        (
            png(400, 300)[..300].to_vec(),
            refusal_message("not_a_picture"),
        ),
    ] {
        match redraw(&jobs, &JobScope::default(), bytes, SIDES).await {
            Err(RedrawError::Refused(sentence)) => assert_eq!(sentence, expected),
            other => panic!("not refused: {other:?}"),
        }
    }
}

#[tokio::test]
async fn a_file_past_the_cap_and_sides_out_of_order_never_reach_the_engine() {
    // No engine here: the runner's Python is a path that is never run.
    let tmp = tempfile::tempdir().unwrap();
    let data = DataDir::resolve(Some(tmp.path())).unwrap();
    let store = Arc::new(Store::open(&data.db_path()).unwrap());
    let runtime = crate::runtime::PythonRuntime {
        python: std::path::PathBuf::from("/nonexistent/python"),
        read_only: Vec::new(),
    };
    let jobs = JobRunner::new(data, runtime, store, JobConfig::default());
    let big = vec![0u8; MAX_PICKED_BYTES as usize + 1];
    assert!(matches!(
        redraw(&jobs, &JobScope::default(), big, SIDES).await,
        Err(RedrawError::Refused(TOO_LARGE))
    ));
    let backwards = Sides {
        side: 160,
        fine_side: 96,
        preview_side: 32,
    };
    assert!(matches!(
        redraw(&jobs, &JobScope::default(), png(10, 10), backwards).await,
        Err(RedrawError::Untrusted(_))
    ));
}

/// Every file named `input.bin` anywhere under `root`, links not followed.
fn picked_files_left(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut left = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(&folder).unwrap() {
            let item = item.unwrap();
            if item.file_type().unwrap().is_dir() {
                folders.push(item.path());
            } else if item.file_name() == JOB_INPUT {
                left.push(item.path());
            }
        }
    }
    left
}

#[tokio::test]
async fn no_picked_file_is_left_after_a_redraw_drawn_refused_or_failed() {
    let Some((tmp, jobs)) = runner("redraw_leaves_nothing").await else {
        return;
    };
    let scope = JobScope::default();
    // Drawn.
    redraw(&jobs, &scope, png(400, 300), SIDES).await.unwrap();
    assert_eq!(
        picked_files_left(tmp.path()),
        Vec::<std::path::PathBuf>::new()
    );
    // Refused.
    let refused = redraw(&jobs, &scope, b"invented: not a picture".to_vec(), SIDES).await;
    assert!(
        matches!(refused, Err(RedrawError::Refused(_))),
        "{refused:?}"
    );
    assert_eq!(
        picked_files_left(tmp.path()),
        Vec::<std::path::PathBuf>::new()
    );
    // Failed: the engine refuses a fine side past its bound.
    let too_fine = Sides {
        side: 96,
        fine_side: 5000,
        preview_side: 32,
    };
    let failed = redraw(&jobs, &scope, png(400, 300), too_fine).await;
    assert!(
        matches!(failed, Err(RedrawError::Job(JobError::BadRequest { .. }))),
        "{failed:?}"
    );
    assert_eq!(
        picked_files_left(tmp.path()),
        Vec::<std::path::PathBuf>::new()
    );
    // Out of time: a picture job ends in time on any machine, so the same way out of the job
    // runner, with a picked file in the job folder, is shown with a build that never ends
    // (tests/engine.rs, timeouts_crashes_and_refused_requests_are_typed_errors).
}
