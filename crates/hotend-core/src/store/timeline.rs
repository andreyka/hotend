//! The timeline: how long each step of a run and of a version took, kept per project.
//!
//! Guarantees:
//! - Durations are measured with a monotonic clock ([`Instant`]); the wall clock is only a
//!   label (`at_ms`). A step's `start_ms` is its offset from the start of its run, when it
//!   belongs to a run this process started; `None` otherwise.
//! - A row holds identifiers, a kind of a closed list, a name of a closed list, two flags and
//!   numbers. No message text, code, path, argument or key is ever stored: a name is a
//!   `&'static str` chosen by the core (a tool's name from the core's own registry, a job's
//!   operation, a worker phase), never a string an agent or a file wrote.
//! - At most [`MAX_TIMELINE_ROWS`] rows per project are kept: the oldest are deleted and
//!   counted (`dropped`).
//! - Writing never fails a caller: [`Store::timeline_record`] returns nothing. A write that
//!   fails is counted ([`Store::timeline_write_failures`]) and the step is lost.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::{Store, StoreError};
use crate::util::now_ms;

/// Rows kept per project; older ones are dropped and counted.
pub const MAX_TIMELINE_ROWS: i64 = 5_000;
/// Run clocks kept at once; past this the oldest is dropped (a run whose end was never
/// recorded cannot grow the map). A process runs one run per project at a time.
pub const MAX_RUN_CLOCKS: usize = 32;
/// The name of a tool call whose name is not one of the core's registry.
pub const OTHER: &str = "other";

/// What a step is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    /// A whole agent run, from its start to its end.
    Run,
    /// The first text of the model in a run (a point: its duration is 0).
    FirstText,
    /// One tool call (`auto` for the core's own calls, such as the look review's views).
    Tool,
    /// One job of the engine worker, named by its operation.
    Job,
    /// A phase inside a worker job (build, checks, tessellation, render, ...), as the worker
    /// timed it. Its `start_ms` is that of its job: the worker does not time when a phase
    /// started.
    Phase,
    /// Laying a version out on plates.
    Prepare,
    /// Computing a plate's print plan.
    Plan,
    /// Slicing a plate, the slicer's proof included.
    Slice,
    /// The slicer's proof of a sliced file against the print settings.
    Proof,
    /// The G-code check of a sliced file.
    GcodeCheck,
    /// A print job queued for a person.
    Proposal,
}

impl StepKind {
    pub const ALL: [StepKind; 11] = [
        StepKind::Run,
        StepKind::FirstText,
        StepKind::Tool,
        StepKind::Job,
        StepKind::Phase,
        StepKind::Prepare,
        StepKind::Plan,
        StepKind::Slice,
        StepKind::Proof,
        StepKind::GcodeCheck,
        StepKind::Proposal,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            StepKind::Run => "run",
            StepKind::FirstText => "first_text",
            StepKind::Tool => "tool",
            StepKind::Job => "job",
            StepKind::Phase => "phase",
            StepKind::Prepare => "prepare",
            StepKind::Plan => "plan",
            StepKind::Slice => "slice",
            StepKind::Proof => "proof",
            StepKind::GcodeCheck => "gcode_check",
            StepKind::Proposal => "proposal",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == text)
    }
}

/// One step to record.
#[derive(Debug, Clone)]
pub struct Step {
    pub project_id: String,
    pub run_id: Option<String>,
    pub version: Option<u32>,
    pub kind: StepKind,
    /// Chosen by the core from a closed list; see the module documentation.
    pub name: &'static str,
    pub auto: bool,
    pub ok: bool,
    pub duration: Duration,
}

impl Step {
    pub fn new(project_id: &str, kind: StepKind, name: &'static str, duration: Duration) -> Self {
        Self {
            project_id: project_id.to_owned(),
            run_id: None,
            version: None,
            kind,
            name,
            auto: false,
            ok: true,
            duration,
        }
    }

    pub fn run(mut self, run_id: Option<&str>) -> Self {
        self.run_id = run_id.map(str::to_owned);
        self
    }

    pub fn version(mut self, version: Option<u32>) -> Self {
        self.version = version;
        self
    }

    pub fn ok(mut self, ok: bool) -> Self {
        self.ok = ok;
        self
    }

    pub fn auto(mut self, auto: bool) -> Self {
        self.auto = auto;
        self
    }
}

/// A stored step.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TimelineRow {
    pub seq: i64,
    pub run_id: Option<String>,
    pub version: Option<u32>,
    pub kind: StepKind,
    pub name: String,
    pub auto: bool,
    pub ok: bool,
    /// Offset of the step's start from the start of its run, in ms.
    pub start_ms: Option<u64>,
    pub duration_ms: u64,
    /// Wall-clock label of when the step was recorded; never used to measure.
    pub at_ms: i64,
}

/// The timeline of a project: its rows, oldest first, and how many were dropped.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Timeline {
    pub project_id: String,
    pub rows: Vec<TimelineRow>,
    pub dropped: u64,
}

/// The clock of a run this process started.
#[derive(Debug)]
pub(super) struct RunClock {
    started: Instant,
    first_text: bool,
}

pub(super) type RunClocks = BTreeMap<String, RunClock>;

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

impl Store {
    fn clocks(&self) -> std::sync::MutexGuard<'_, RunClocks> {
        self.run_clocks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Notes that run `run_id` started at `started` (where the person's wait began); later
    /// steps of the run are placed from there. At most [`MAX_RUN_CLOCKS`] clocks are kept:
    /// the oldest is dropped first.
    pub fn timeline_run_started(&self, run_id: &str, started: Instant) {
        let mut clocks = self.clocks();
        while clocks.len() >= MAX_RUN_CLOCKS {
            let Some(oldest) = clocks
                .iter()
                .min_by_key(|(_, clock)| clock.started)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            clocks.remove(&oldest);
        }
        clocks.insert(
            run_id.to_owned(),
            RunClock {
                started,
                first_text: false,
            },
        );
    }

    /// Forgets the clock of a run that will record no end (its start failed).
    pub fn timeline_run_forget(&self, run_id: &str) {
        self.clocks().remove(run_id);
    }

    /// How many run clocks are held.
    pub fn timeline_open_runs(&self) -> usize {
        self.clocks().len()
    }

    /// Records the first text of a run, once; later calls for the run do nothing.
    pub fn timeline_first_text(&self, project_id: &str, run_id: &str) {
        let first = {
            let mut clocks = self.clocks();
            match clocks.get_mut(run_id) {
                Some(clock) if !clock.first_text => {
                    clock.first_text = true;
                    true
                }
                _ => false,
            }
        };
        if first {
            self.timeline_record(
                Step::new(
                    project_id,
                    StepKind::FirstText,
                    "first_text",
                    Duration::ZERO,
                )
                .run(Some(run_id)),
            );
        }
    }

    /// Records the whole run and forgets its clock.
    pub fn timeline_run_ended(&self, project_id: &str, run_id: &str, ok: bool) {
        let Some(clock) = self.clocks().remove(run_id) else {
            return;
        };
        let step = Step::new(project_id, StepKind::Run, "run", clock.started.elapsed())
            .run(Some(run_id))
            .ok(ok);
        self.write_step(&step, Some(0));
    }

    /// Records a step that ends now. Never fails: a failed write is counted.
    pub fn timeline_record(&self, step: Step) {
        let start = step.run_id.as_deref().and_then(|run| {
            let clocks = self.clocks();
            let clock = clocks.get(run)?;
            let began = Instant::now().checked_sub(step.duration)?;
            Some(millis(began.saturating_duration_since(clock.started)))
        });
        self.write_step(&step, start);
    }

    /// Records a step that started when an enclosing step of length `enclosing` that ends
    /// now started (a worker phase inside its job).
    pub fn timeline_record_at(&self, step: Step, enclosing: Duration) {
        let start = step.run_id.as_deref().and_then(|run| {
            let clocks = self.clocks();
            let clock = clocks.get(run)?;
            let began = Instant::now().checked_sub(enclosing)?;
            Some(millis(began.saturating_duration_since(clock.started)))
        });
        self.write_step(&step, start);
    }

    fn write_step(&self, step: &Step, start_ms: Option<u64>) {
        if self.insert_step(step, start_ms).is_err() {
            self.timeline_failures.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn insert_step(&self, step: &Step, start_ms: Option<u64>) -> Result<(), StoreError> {
        let mut connection = self.lock();
        let transaction = connection.transaction()?;
        transaction.execute(
            "INSERT INTO timeline (project_id, run_id, version, kind, name, auto, ok, start_ms, \
             duration_ms, at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                step.project_id,
                step.run_id,
                step.version,
                step.kind.as_str(),
                step.name,
                step.auto,
                step.ok,
                start_ms.map(|ms| i64::try_from(ms).unwrap_or(i64::MAX)),
                i64::try_from(millis(step.duration)).unwrap_or(i64::MAX),
                now_ms()
            ],
        )?;
        // The oldest rows past the bound are deleted and counted.
        let cut: Option<i64> = transaction
            .query_row(
                "SELECT id FROM timeline WHERE project_id = ?1 ORDER BY id DESC \
                 LIMIT 1 OFFSET ?2",
                params![step.project_id, MAX_TIMELINE_ROWS],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(cut) = cut {
            let removed = transaction.execute(
                "DELETE FROM timeline WHERE project_id = ?1 AND id <= ?2",
                params![step.project_id, cut],
            )?;
            transaction.execute(
                "INSERT INTO timeline_dropped (project_id, dropped) VALUES (?1, ?2) \
                 ON CONFLICT(project_id) DO UPDATE SET dropped = dropped + ?2",
                params![step.project_id, removed as i64],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// The timeline of a project, oldest step first.
    pub fn timeline(&self, project_id: &str) -> Result<Timeline, StoreError> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT id, run_id, version, kind, name, auto, ok, start_ms, duration_ms, at_ms \
             FROM timeline WHERE project_id = ?1 ORDER BY id",
        )?;
        let rows = statement
            .query_map(params![project_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<u32>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, bool>(5)?,
                    row.get::<_, bool>(6)?,
                    row.get::<_, Option<i64>>(7)?,
                    row.get::<_, i64>(8)?,
                    row.get::<_, i64>(9)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let rows = rows
            .into_iter()
            .filter_map(
                |(seq, run_id, version, kind, name, auto, ok, start, duration, at_ms)| {
                    Some(TimelineRow {
                        seq,
                        run_id,
                        version,
                        kind: StepKind::parse(&kind)?,
                        name,
                        auto,
                        ok,
                        start_ms: start.and_then(|ms| u64::try_from(ms).ok()),
                        duration_ms: u64::try_from(duration).unwrap_or(0),
                        at_ms,
                    })
                },
            )
            .collect();
        let dropped: Option<i64> = connection
            .query_row(
                "SELECT dropped FROM timeline_dropped WHERE project_id = ?1",
                params![project_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(Timeline {
            project_id: project_id.to_owned(),
            rows,
            dropped: dropped.and_then(|n| u64::try_from(n).ok()).unwrap_or(0),
        })
    }

    /// Timeline writes that failed since this store was opened.
    pub fn timeline_write_failures(&self) -> u64 {
        self.timeline_failures.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("hotend.db")).unwrap();
        (dir, store)
    }

    #[test]
    fn steps_are_placed_in_their_run_and_bounded_per_project() {
        let (_dir, store) = store();
        // The synthetic two-millisecond tool call has already finished when
        // we record it, even if the store writes take less than a millisecond.
        let measured = Duration::from_millis(2);
        store.timeline_run_started("r1", Instant::now().checked_sub(measured).unwrap());
        store.timeline_first_text("p", "r1");
        store.timeline_first_text("p", "r1");
        store.timeline_record(Step::new("p", StepKind::Tool, "measure", measured).run(Some("r1")));
        store.timeline_record(Step::new("p", StepKind::Prepare, "prepare", Duration::ZERO));
        store.timeline_run_ended("p", "r1", true);
        let timeline = store.timeline("p").unwrap();
        let kinds: Vec<StepKind> = timeline.rows.iter().map(|row| row.kind).collect();
        assert_eq!(
            kinds,
            [
                StepKind::FirstText,
                StepKind::Tool,
                StepKind::Prepare,
                StepKind::Run
            ]
        );
        let run = timeline.rows.last().unwrap();
        for row in &timeline.rows {
            if row.run_id.is_some() {
                let start = row.start_ms.unwrap();
                assert!(start + row.duration_ms <= run.duration_ms + 1, "{row:?}");
            }
        }
        // Outside a run there is no offset.
        assert_eq!(timeline.rows[2].start_ms, None);
        assert_eq!(timeline.dropped, 0);
        assert!(store.timeline("other").unwrap().rows.is_empty());

        for _ in 0..MAX_TIMELINE_ROWS + 3 {
            store.timeline_record(Step::new("q", StepKind::Plan, "plan", Duration::ZERO));
        }
        let timeline = store.timeline("q").unwrap();
        assert_eq!(timeline.rows.len() as i64, MAX_TIMELINE_ROWS);
        assert_eq!(timeline.dropped, 3);
        assert_eq!(store.timeline_write_failures(), 0);
    }

    #[test]
    fn a_write_that_fails_is_counted_and_never_returned() {
        let (_dir, store) = store();
        store.lock().execute_batch("DROP TABLE timeline").unwrap();
        store.timeline_record(Step::new("p", StepKind::Plan, "plan", Duration::ZERO));
        store.timeline_run_started("r", Instant::now());
        store.timeline_run_ended("p", "r", true);
        assert_eq!(store.timeline_write_failures(), 2);
    }

    #[test]
    fn a_run_is_timed_from_where_the_wait_began_and_its_clock_never_stays() {
        let (_dir, store) = store();
        // The wait began before the run was started (settings, grant, history, the agent).
        let began = Instant::now()
            .checked_sub(Duration::from_millis(80))
            .unwrap();
        store.timeline_run_started("r", began);
        store.timeline_run_ended("p", "r", true);
        let run = &store.timeline("p").unwrap().rows[0];
        assert!(run.duration_ms >= 80, "{run:?}");
        assert_eq!(store.timeline_open_runs(), 0);
        // A start that failed forgets its clock.
        store.timeline_run_started("failed", Instant::now());
        store.timeline_run_forget("failed");
        assert_eq!(store.timeline_open_runs(), 0);
        // Runs whose end is never recorded cannot grow the map: the oldest is dropped.
        for n in 0..MAX_RUN_CLOCKS + 5 {
            store.timeline_run_started(&format!("lost-{n}"), Instant::now());
        }
        assert_eq!(store.timeline_open_runs(), MAX_RUN_CLOCKS);
        store.timeline_run_ended("p", "lost-0", true);
        assert_eq!(
            store.timeline("p").unwrap().rows.len(),
            1,
            "lost-0 was dropped"
        );
    }
}
