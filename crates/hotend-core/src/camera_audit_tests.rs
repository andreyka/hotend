//! The audit of pictures now, with a clock the test controls.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

#[test]
fn a_picture_alone_gets_its_line_at_once() {
    let start = Instant::now();
    let mut audit = PictureAudit::default();
    assert_eq!(audit.picture("ok", start), Decision::Now);
    // Long after, another one alone: its own line again.
    assert_eq!(audit.picture("ok", start + secs(600)), Decision::Now);
    assert_eq!(audit.picture("failed", start + secs(1200)), Decision::Now);
    assert_eq!(audit.due("ok", start + secs(2000)), None);
}

#[test]
fn pictures_in_a_row_get_one_line_a_minute_per_outcome_with_how_many() {
    let start = Instant::now();
    let mut audit = PictureAudit::default();
    // An hour of the watch view, a picture every 5 seconds, every tenth one failing.
    let mut lines: Vec<(&str, u32)> = Vec::new();
    let mut due: Vec<(&'static str, Instant)> = Vec::new();
    let mut counted = 0;
    for n in 0..720u64 {
        let now = start + secs(n * 5);
        // Lines that fell due before this picture are written first, as the timer would.
        due.retain(|(outcome, at)| {
            if *at <= now {
                lines.push((outcome, audit.due(outcome, *at).unwrap()));
                false
            } else {
                true
            }
        });
        let outcome = if n % 10 == 9 { "failed" } else { "ok" };
        counted += 1;
        match audit.picture(outcome, now) {
            Decision::Now => lines.push((outcome, 1)),
            Decision::Later { at, schedule } => {
                assert!(at > now && at <= now + LINE_EVERY);
                if schedule {
                    due.push((outcome, at));
                }
            }
        }
    }
    // The view closes: what is pending is written within its minute, and no picture is lost.
    let closed = start + secs(720 * 5);
    for (outcome, at) in due {
        assert!(at <= closed + LINE_EVERY);
        lines.push((outcome, audit.due(outcome, at).unwrap()));
    }
    let total: u32 = lines.iter().map(|(_, count)| count).sum();
    assert_eq!(total, counted);
    for outcome in ["ok", "failed"] {
        let of = lines.iter().filter(|(o, _)| *o == outcome).count();
        assert!((55..=62).contains(&of), "{outcome}: {of} lines in an hour");
    }
    assert!(lines.len() < 130, "{} lines", lines.len());
}

#[test]
fn a_count_is_taken_once_and_only_when_due() {
    let start = Instant::now();
    let mut audit = PictureAudit::default();
    assert_eq!(audit.picture("ok", start), Decision::Now);
    let Decision::Later { at, schedule } = audit.picture("ok", start + secs(5)) else {
        panic!("in a row");
    };
    assert!(schedule);
    assert_eq!(at, start + LINE_EVERY);
    assert_eq!(
        audit.picture("ok", start + secs(10)),
        Decision::Later {
            at,
            schedule: false
        }
    );
    assert_eq!(audit.due("ok", start + secs(30)), None, "not due yet");
    assert_eq!(audit.due("ok", at), Some(2));
    assert_eq!(audit.due("ok", at + secs(1)), None, "taken once");
}
