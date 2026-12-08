//! How pictures now are audited ([`crate::Core::camera_take_picture`]): one picture alone gets
//! its own line at once; pictures that come in a row (the watch view asks for one every few
//! seconds) get one line at once for the first, then at most one line a minute per outcome,
//! saying how many there were since that outcome's last line. While Hotend runs, what is
//! pending is written when its minute is up, without waiting for another picture; a count
//! still pending when Hotend closes is not written. Lines are only appended.
//!
//! The rule is kept apart from the clock: every call takes the time, so that it is tested with
//! a clock the test controls.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Pictures closer together than this are in a row.
pub const ROW_GAP: Duration = Duration::from_secs(30);
/// The least time between two lines of one outcome while pictures come in a row.
pub const LINE_EVERY: Duration = Duration::from_secs(60);

/// What to do with one picture now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Write its line now.
    Now,
    /// Counted; a line saying how many is due at this time. `schedule` is true when no line of
    /// this outcome was due yet, so the caller arranges for [`PictureAudit::due`] then.
    Later { at: Instant, schedule: bool },
}

/// The audit's memory of pictures now.
#[derive(Debug, Default)]
pub struct PictureAudit {
    last_picture: Option<Instant>,
    /// Per outcome: when its last line was written.
    last_line: BTreeMap<&'static str, Instant>,
    /// Per outcome: how many pictures wait for a line, and when it is due.
    pending: BTreeMap<&'static str, (u32, Instant)>,
}

impl PictureAudit {
    /// One picture now with `outcome` (`ok` or `failed`) at `now`.
    pub fn picture(&mut self, outcome: &'static str, now: Instant) -> Decision {
        let in_row = self
            .last_picture
            .is_some_and(|last| now.saturating_duration_since(last) < ROW_GAP);
        self.last_picture = Some(now);
        if let Some((count, at)) = self.pending.get_mut(outcome) {
            *count += 1;
            return Decision::Later {
                at: *at,
                schedule: false,
            };
        }
        let free_at = self.last_line.get(outcome).map(|last| *last + LINE_EVERY);
        if !in_row || free_at.is_none_or(|free| now >= free) {
            self.last_line.insert(outcome, now);
            return Decision::Now;
        }
        let at = free_at.unwrap_or(now);
        self.pending.insert(outcome, (1, at));
        Decision::Later { at, schedule: true }
    }

    /// The count of `outcome` whose line is due at `now`, taken: `None` when there is none or it
    /// is not due yet.
    pub fn due(&mut self, outcome: &'static str, now: Instant) -> Option<u32> {
        let (count, at) = *self.pending.get(outcome)?;
        if now < at {
            return None;
        }
        self.pending.remove(outcome);
        self.last_line.insert(outcome, now);
        Some(count)
    }
}

#[cfg(test)]
#[path = "camera_audit_tests.rs"]
mod tests;
