//! The store's print outcomes: how a print whose file left Hotend came out, as the person
//! reported it, and what each print job was decided with.
//!
//! Guarantees:
//! - A job's decision (`pending_print_jobs.decision_json`) is written at most once: the write
//!   asks for a row whose decision is still empty, and a trigger refuses any change of one that
//!   is set. A job confirmed before the decision existed keeps none.
//! - A report is a row of `print_outcomes`, copied whole when it is written (the printer,
//!   plate, material, nozzle, test piece and file of the job), so that it reads alone. Rows are
//!   only ever added: triggers refuse every update and every delete. A slip is corrected by a
//!   newer report, and both stay.
//! - A job takes at most [`MAX_OUTCOMES_PER_JOB`] reports; the count and the insert are one
//!   transaction.
//! - The markers that restart the sticking history of a printer, plate and material
//!   (`print_history_resets`) are only ever added as well.
//! - Reports and markers of one printer, plate and material are ordered by their writing,
//!   not by the clock alone: a marker's time is never before a report of its key, and a
//!   report's time is always after the newest marker of its key. A clock that steps back, or
//!   two writes in one millisecond, cannot put a report on the wrong side of a reset.

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::{Store, StoreError, not_found};
use crate::util::{new_id, now_ms};

/// The most reports one print job takes; the newest counts.
pub const MAX_OUTCOMES_PER_JOB: usize = 4;
/// The largest decision a job can keep, in bytes of JSON.
pub const MAX_DECISION_BYTES: usize = 16 * 1024;
/// The most reports of one project read at once, newest first.
const MAX_PROJECT_OUTCOMES: u32 = 4096;

/// One answer of a report about an entry of the job's decision: a fit, a guessed size or a
/// question, by its reference (`fit:<requirement>`, `size:<name>`, `question:<requirement>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutcomeAnswer {
    #[serde(rename = "ref")]
    pub reference: String,
    /// `fits`, `too_tight`, `too_loose` or `not_tried`.
    pub answer: String,
    /// What the person measured on the print, in the guess's unit; only on a size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<f64>,
    /// On an answer about a characteristic (`use:<id>`, answered `yes`, `no` or `not_tried`):
    /// what the characteristic was when it was printed. Hotend's own facts from the printed
    /// version, never the person's; set by the core whatever a caller sends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printed: Option<PrintedFacts>,
}

/// A characteristic of the printed version as a report keeps it: its words, their hash
/// (the first 16 hex digits of their SHA-256) and its state on the model then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrintedFacts {
    pub what: String,
    pub what_sha256: String,
    pub state: String,
}

/// A report to add, with everything copied from its job.
#[derive(Debug, Clone, PartialEq)]
pub struct NewPrintOutcome {
    pub job_id: String,
    pub project_id: String,
    pub version: u32,
    pub slice_sha256: String,
    /// The test piece the job printed (a region of the version); `None` for the whole part.
    pub test_piece: Option<String>,
    pub printer_id: String,
    /// `None` when the job was sliced without a chosen plate.
    pub plate_type: Option<String>,
    pub material_id: String,
    pub nozzle_mm: f64,
    /// SHA-256 of the printer's calibration table the version was built with, if any.
    pub calibration_sha256: Option<String>,
    /// `simulated_printer`, `bambu_connect` or `export_to_folder`.
    pub delivery: String,
    pub simulated: bool,
    /// `fine`, `defects`, `failed` or `not_printed`.
    pub outcome: String,
    pub defects: Vec<String>,
    pub rows: Vec<OutcomeAnswer>,
    /// The person's own words, already one plain line; empty when none.
    pub words: String,
}

/// A stored report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrintOutcomeRecord {
    pub id: String,
    pub job_id: String,
    pub project_id: String,
    pub version: u32,
    pub slice_sha256: String,
    pub test_piece: Option<String>,
    pub printer_id: String,
    pub plate_type: Option<String>,
    pub material_id: String,
    pub nozzle_mm: f64,
    pub calibration_sha256: Option<String>,
    pub delivery: String,
    pub simulated: bool,
    pub outcome: String,
    pub defects: Vec<String>,
    pub rows: Vec<OutcomeAnswer>,
    pub words: String,
    pub created_at_ms: i64,
}

const OUTCOME_COLUMNS: &str = "SELECT id, job_id, project_id, version, slice_sha256, test_piece, \
     printer_id, plate_type, material_id, nozzle_mm, calibration_sha256, delivery, simulated, \
     outcome, defects_json, rows_json, words, created_at_ms FROM print_outcomes";

type OutcomeRow = (PrintOutcomeRecord, String, String);

fn outcome_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<OutcomeRow> {
    Ok((
        PrintOutcomeRecord {
            id: row.get(0)?,
            job_id: row.get(1)?,
            project_id: row.get(2)?,
            version: row.get(3)?,
            slice_sha256: row.get(4)?,
            test_piece: row.get(5)?,
            printer_id: row.get(6)?,
            plate_type: row.get(7)?,
            material_id: row.get(8)?,
            nozzle_mm: row.get(9)?,
            calibration_sha256: row.get(10)?,
            delivery: row.get(11)?,
            simulated: row.get(12)?,
            outcome: row.get(13)?,
            defects: Vec::new(),
            rows: Vec::new(),
            words: row.get(16)?,
            created_at_ms: row.get(17)?,
        },
        row.get(14)?,
        row.get(15)?,
    ))
}

fn outcome((mut record, defects, rows): OutcomeRow) -> Result<PrintOutcomeRecord, StoreError> {
    let corrupt = |source| StoreError::Corrupt {
        what: "a print outcome",
        source,
    };
    record.defects = serde_json::from_str(&defects).map_err(corrupt)?;
    // Lenient: written by an earlier run, perhaps of a newer build (crate::stored); a
    // report sent in is read strictly (crate::outcomes::PrintOutcomeInput).
    record.rows = crate::stored::from_slice("a print report", rows.as_bytes()).map_err(corrupt)?;
    Ok(record)
}

impl Store {
    /// Writes the decision of a print job, once. Returns false (and changes nothing) when the
    /// job already has one; refused for a job that does not exist and for a decision larger
    /// than [`MAX_DECISION_BYTES`].
    pub fn set_print_decision(&self, job_id: &str, decision: &str) -> Result<bool, StoreError> {
        if decision.len() > MAX_DECISION_BYTES {
            return Err(StoreError::Invalid(format!(
                "a print decision has at most {MAX_DECISION_BYTES} bytes"
            )));
        }
        let changed = self.lock().execute(
            "UPDATE pending_print_jobs SET decision_json = ?2 \
             WHERE id = ?1 AND decision_json IS NULL",
            params![job_id, decision],
        )?;
        if changed == 0 {
            // Either the job has a decision, or there is no such job.
            self.print_job(job_id)?;
        }
        Ok(changed == 1)
    }

    /// The decision a print job was confirmed with, as stored; `None` for a job that was
    /// never confirmed, or was confirmed before decisions were kept or while the write failed.
    pub fn print_decision(&self, job_id: &str) -> Result<Option<String>, StoreError> {
        self.lock()
            .query_row(
                "SELECT decision_json FROM pending_print_jobs WHERE id = ?1",
                [job_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .ok_or_else(|| not_found("print job", job_id))
    }

    /// Adds a report. Refused when the job already has [`MAX_OUTCOMES_PER_JOB`] of them.
    pub fn insert_print_outcome(
        &self,
        new: &NewPrintOutcome,
    ) -> Result<PrintOutcomeRecord, StoreError> {
        let record = PrintOutcomeRecord {
            id: new_id(),
            job_id: new.job_id.clone(),
            project_id: new.project_id.clone(),
            version: new.version,
            slice_sha256: new.slice_sha256.clone(),
            test_piece: new.test_piece.clone(),
            printer_id: new.printer_id.clone(),
            plate_type: new.plate_type.clone(),
            material_id: new.material_id.clone(),
            nozzle_mm: new.nozzle_mm,
            calibration_sha256: new.calibration_sha256.clone(),
            delivery: new.delivery.clone(),
            simulated: new.simulated,
            outcome: new.outcome.clone(),
            defects: new.defects.clone(),
            rows: new.rows.clone(),
            words: new.words.clone(),
            created_at_ms: now_ms(),
        };
        let defects =
            serde_json::to_string(&record.defects).map_err(|source| StoreError::Corrupt {
                what: "a print outcome",
                source,
            })?;
        let rows = serde_json::to_string(&record.rows).map_err(|source| StoreError::Corrupt {
            what: "a print outcome",
            source,
        })?;
        let mut record = record;
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let count: i64 = transaction.query_row(
            "SELECT COUNT(*) FROM print_outcomes WHERE job_id = ?1",
            [&record.job_id],
            |row| row.get(0),
        )?;
        // After the newest reset of its key, whatever the clock says.
        let newest_reset: Option<i64> = transaction.query_row(
            "SELECT MAX(created_at_ms) FROM print_history_resets WHERE printer_id = ?1 \
             AND plate_type IS ?2 AND material_id = ?3",
            params![record.printer_id, record.plate_type, record.material_id],
            |row| row.get(0),
        )?;
        if let Some(reset) = newest_reset {
            record.created_at_ms = record.created_at_ms.max(reset.saturating_add(1));
        }
        if count >= MAX_OUTCOMES_PER_JOB as i64 {
            return Err(StoreError::Invalid(format!(
                "this print already has {MAX_OUTCOMES_PER_JOB} reports, the most one print takes"
            )));
        }
        transaction.execute(
            "INSERT INTO print_outcomes (id, job_id, project_id, version, slice_sha256, \
             test_piece, printer_id, plate_type, material_id, nozzle_mm, calibration_sha256, \
             delivery, simulated, outcome, defects_json, rows_json, words, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, \
             ?17, ?18)",
            params![
                record.id,
                record.job_id,
                record.project_id,
                record.version,
                record.slice_sha256,
                record.test_piece,
                record.printer_id,
                record.plate_type,
                record.material_id,
                record.nozzle_mm,
                record.calibration_sha256,
                record.delivery,
                record.simulated,
                record.outcome,
                defects,
                rows,
                record.words,
                record.created_at_ms
            ],
        )?;
        transaction.commit()?;
        Ok(record)
    }

    /// One report by its id; `None` when there is none.
    pub fn print_outcome(&self, id: &str) -> Result<Option<PrintOutcomeRecord>, StoreError> {
        self.lock()
            .query_row(
                &format!("{OUTCOME_COLUMNS} WHERE id = ?1"),
                [id],
                outcome_row,
            )
            .optional()?
            .map(outcome)
            .transpose()
    }

    /// How many fixes of report `report_id` were sent: the project's
    /// [`crate::outcomes::FIX_AUDIT_NAME`] entries that name it, without those of a run marked
    /// [`crate::outcomes::FIX_NOT_STARTED_NAME`] (its message did not go).
    pub fn fix_requests_of_report(
        &self,
        project_id: &str,
        report_id: &str,
    ) -> Result<u32, StoreError> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT a.detail_json FROM audit a WHERE a.project_id = ?1 AND a.kind = ?2 \
             AND a.name = ?3 AND a.outcome = 'ok' AND NOT EXISTS (SELECT 1 FROM audit b \
             WHERE b.project_id = a.project_id AND b.run_id = a.run_id AND b.kind = ?2 \
             AND b.name = ?4)",
        )?;
        let rows = statement.query_map(
            params![
                project_id,
                crate::outcomes::FIX_AUDIT_KIND,
                crate::outcomes::FIX_AUDIT_NAME,
                crate::outcomes::FIX_NOT_STARTED_NAME
            ],
            |row| row.get::<_, String>(0),
        )?;
        let mut count = 0u32;
        for detail in rows {
            let names = serde_json::from_str::<serde_json::Value>(&detail?)
                .ok()
                .and_then(|detail| {
                    detail
                        .get("report")
                        .and_then(serde_json::Value::as_str)
                        .map(|id| id == report_id)
                })
                .unwrap_or(false);
            if names {
                count = count.saturating_add(1);
            }
        }
        Ok(count)
    }

    /// The report the run that made version `version` of a project was sent to answer: the
    /// run is the one of the version's first successful `version` audit entry (a person's
    /// own change has no run), and the report is named by that run's first
    /// [`crate::outcomes::FIX_AUDIT_NAME`] entry. `None` when either is missing.
    pub fn fix_request_of_version(
        &self,
        project_id: &str,
        version: u32,
    ) -> Result<Option<String>, StoreError> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT run_id, detail_json FROM audit WHERE project_id = ?1 AND kind = 'version' \
             AND outcome = 'ok' AND run_id IS NOT NULL AND name <> 'revert' ORDER BY id",
        )?;
        let rows = statement.query_map([project_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut run = None;
        for row in rows {
            let (run_id, detail) = row?;
            let made = serde_json::from_str::<serde_json::Value>(&detail)
                .ok()
                .and_then(|detail| detail.get("version").and_then(serde_json::Value::as_u64))
                == Some(u64::from(version));
            if made {
                run = Some(run_id);
                break;
            }
        }
        let Some(run_id) = run else {
            return Ok(None);
        };
        let detail: Option<String> = connection
            .query_row(
                "SELECT detail_json FROM audit WHERE project_id = ?1 AND run_id = ?2 \
                 AND kind = ?3 AND name = ?4 AND outcome = 'ok' AND NOT EXISTS (SELECT 1 \
                 FROM audit WHERE project_id = ?1 AND run_id = ?2 AND kind = ?3 AND name = ?5) \
                 ORDER BY id LIMIT 1",
                params![
                    project_id,
                    run_id,
                    crate::outcomes::FIX_AUDIT_KIND,
                    crate::outcomes::FIX_AUDIT_NAME,
                    crate::outcomes::FIX_NOT_STARTED_NAME
                ],
                |row| row.get(0),
            )
            .optional()?;
        Ok(detail
            .and_then(|detail| serde_json::from_str::<serde_json::Value>(&detail).ok())
            .and_then(|detail| {
                detail
                    .get("report")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            }))
    }

    /// The reports of one print job, newest first.
    pub fn print_outcomes_of_job(
        &self,
        job_id: &str,
    ) -> Result<Vec<PrintOutcomeRecord>, StoreError> {
        let connection = self.lock();
        let mut statement = connection.prepare(&format!(
            "{OUTCOME_COLUMNS} WHERE job_id = ?1 ORDER BY created_at_ms DESC, id DESC"
        ))?;
        let rows = statement.query_map([job_id], outcome_row)?;
        rows.map(|row| row.map_err(StoreError::from).and_then(outcome))
            .collect()
    }

    /// The reports of every job of a project, newest first (at most a few thousand).
    pub fn print_outcomes_of_project(
        &self,
        project_id: &str,
    ) -> Result<Vec<PrintOutcomeRecord>, StoreError> {
        let connection = self.lock();
        let mut statement = connection.prepare(&format!(
            "{OUTCOME_COLUMNS} WHERE project_id = ?1 ORDER BY created_at_ms DESC, id DESC \
             LIMIT ?2"
        ))?;
        let rows = statement.query_map(params![project_id, MAX_PROJECT_OUTCOMES], outcome_row)?;
        rows.map(|row| row.map_err(StoreError::from).and_then(outcome))
            .collect()
    }

    /// The reports of every project about prints on one printer, plate and material made
    /// after `after_ms`, newest first (at most a few thousand).
    pub fn print_outcomes_of_key(
        &self,
        printer_id: &str,
        plate_type: &str,
        material_id: &str,
        after_ms: i64,
    ) -> Result<Vec<PrintOutcomeRecord>, StoreError> {
        let connection = self.lock();
        let mut statement = connection.prepare(&format!(
            "{OUTCOME_COLUMNS} WHERE printer_id = ?1 AND plate_type = ?2 AND material_id = ?3 \
             AND created_at_ms > ?4 ORDER BY created_at_ms DESC, id DESC LIMIT ?5"
        ))?;
        let rows = statement.query_map(
            params![
                printer_id,
                plate_type,
                material_id,
                after_ms,
                MAX_PROJECT_OUTCOMES
            ],
            outcome_row,
        )?;
        rows.map(|row| row.map_err(StoreError::from).and_then(outcome))
            .collect()
    }

    /// Adds a marker after which the sticking history of a printer, plate and material starts
    /// again. Markers are never changed or removed.
    pub fn add_history_reset(
        &self,
        printer_id: &str,
        plate_type: &str,
        material_id: &str,
    ) -> Result<HistoryReset, StoreError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Never before a report or a reset of its key, whatever the clock says.
        let newest: Option<i64> = transaction.query_row(
            "SELECT MAX(at) FROM (SELECT created_at_ms AS at FROM print_outcomes \
             WHERE printer_id = ?1 AND plate_type = ?2 AND material_id = ?3 \
             UNION ALL SELECT created_at_ms FROM print_history_resets \
             WHERE printer_id = ?1 AND plate_type = ?2 AND material_id = ?3)",
            params![printer_id, plate_type, material_id],
            |row| row.get(0),
        )?;
        let reset = HistoryReset {
            id: new_id(),
            printer_id: printer_id.to_owned(),
            plate_type: plate_type.to_owned(),
            material_id: material_id.to_owned(),
            created_at_ms: newest.map_or(now_ms(), |newest| now_ms().max(newest)),
        };
        transaction.execute(
            "INSERT INTO print_history_resets (id, printer_id, plate_type, material_id, \
             created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                reset.id,
                reset.printer_id,
                reset.plate_type,
                reset.material_id,
                reset.created_at_ms
            ],
        )?;
        transaction.commit()?;
        Ok(reset)
    }

    /// The newest marker of a printer, plate and material, if any.
    pub fn newest_history_reset(
        &self,
        printer_id: &str,
        plate_type: &str,
        material_id: &str,
    ) -> Result<Option<HistoryReset>, StoreError> {
        Ok(self
            .lock()
            .query_row(
                "SELECT id, printer_id, plate_type, material_id, created_at_ms \
                 FROM print_history_resets WHERE printer_id = ?1 AND plate_type = ?2 \
                 AND material_id = ?3 ORDER BY created_at_ms DESC, id DESC LIMIT 1",
                params![printer_id, plate_type, material_id],
                |row| {
                    Ok(HistoryReset {
                        id: row.get(0)?,
                        printer_id: row.get(1)?,
                        plate_type: row.get(2)?,
                        material_id: row.get(3)?,
                        created_at_ms: row.get(4)?,
                    })
                },
            )
            .optional()?)
    }
}

/// A marker after which the sticking history of a printer, plate and material starts again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryReset {
    pub id: String,
    pub printer_id: String,
    pub plate_type: String,
    pub material_id: String,
    pub created_at_ms: i64,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::collections::BTreeMap;

    use rusqlite::Connection;
    use serde_json::json;

    use super::*;
    use crate::paths::DataDir;
    use crate::store::{MIGRATIONS, NewVersion, SliceRecord, VersionStatus};

    /// A store with an invented project, one version, one slice and one exported job.
    fn fixture() -> (tempfile::TempDir, Store, String) {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::resolve(Some(tmp.path())).unwrap();
        let store = Store::open(&data.db_path()).unwrap();
        let project = store.create_project("shell").unwrap();
        let staged = data.jobs_dir().join("staged");
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::write(staged.join("model.py"), "shell").unwrap();
        store
            .create_version(
                &data,
                &project.id,
                &project.id,
                &staged,
                NewVersion {
                    parent: None,
                    origin: "write_model_code".into(),
                    note: "shell".into(),
                    status: VersionStatus::Ok,
                    code_sha256: "00".into(),
                    params: BTreeMap::from([("cam_w".to_owned(), 60.0)]),
                },
            )
            .unwrap();
        let slice = SliceRecord {
            project_id: project.id.clone(),
            version: 1,
            profile_hash: "ab".into(),
            profile: "0.20mm".into(),
            summary: json!({}),
            job: json!({"plate": 1}),
            created_at_ms: 1,
        };
        store.put_slice(&slice).unwrap();
        let job = store.create_pending_print(&slice, "ff", "").unwrap();
        (tmp, store, job.id)
    }

    fn report(store: &Store, job_id: &str) -> NewPrintOutcome {
        let job = store.print_job(job_id).unwrap();
        NewPrintOutcome {
            job_id: job.id,
            project_id: job.project_id,
            version: job.version,
            slice_sha256: job.slice_sha256,
            test_piece: None,
            printer_id: "bambu-x2d".into(),
            plate_type: Some("textured-pei".into()),
            material_id: "pla-generic".into(),
            nozzle_mm: 0.4,
            calibration_sha256: None,
            delivery: "export_to_folder".into(),
            simulated: false,
            outcome: "defects".into(),
            defects: vec!["lifted".into()],
            rows: vec![OutcomeAnswer {
                reference: "fit:camera_fit".into(),
                answer: "too_tight".into(),
                measured: None,
                printed: None,
            }],
            words: "lid is stiff".into(),
        }
    }

    fn columns(connection: &Connection, table: &str) -> Vec<String> {
        let mut statement = connection
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap();
        statement
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    /// A store written by a build that stopped at migration 7, with an invented job in it,
    /// opens at the newest schema (8 and later): the job is kept, without a decision, and the
    /// tables of migration 8 are there.
    #[test]
    fn a_store_at_version_7_opens_at_8_and_its_old_job_has_no_decision() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("hotend.db");
        {
            let mut connection = Connection::open(&path).unwrap();
            for (index, sql) in MIGRATIONS[..7].iter().enumerate() {
                let transaction = connection.transaction().unwrap();
                transaction.execute_batch(sql).unwrap();
                transaction
                    .pragma_update(None, "user_version", index as i64 + 1)
                    .unwrap();
                transaction.commit().unwrap();
            }
            // Nothing of migration 8 is in the first seven.
            assert!(!columns(&connection, "pending_print_jobs").contains(&"decision_json".into()));
            assert!(columns(&connection, "print_outcomes").is_empty());
            assert!(columns(&connection, "print_history_resets").is_empty());
            connection
                .execute_batch(
                    "INSERT INTO projects VALUES ('p1', 'shell', 1, 1, 1);
                     INSERT INTO versions VALUES ('p1', 1, 1, NULL, 'write_model_code', '',
                         'ok', '00', '{}');
                     INSERT INTO slices (project_id, version, profile_hash, profile,
                         summary_json, created_at_ms) VALUES ('p1', 1, 'ab', '0.20mm', '{}', 1);
                     INSERT INTO pending_print_jobs (id, project_id, version, profile_hash,
                         slice_sha256, note, status, created_at_ms, delivery)
                         VALUES ('j1', 'p1', 1, 'ab', 'ff', '', 'exported', 1,
                         'export_to_folder');",
                )
                .unwrap();
        }
        let store = Store::open(&path).unwrap();
        let version: i64 = store
            .lock()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.len() as i64);
        assert_eq!(store.print_job("j1").unwrap().status, "exported");
        assert_eq!(store.print_decision("j1").unwrap(), None);
        assert!(store.print_outcomes_of_job("j1").unwrap().is_empty());
        let connection = store.lock();
        assert!(columns(&connection, "print_outcomes").contains(&"rows_json".into()));
        assert!(columns(&connection, "print_history_resets").contains(&"plate_type".into()));
    }

    /// Reports and history markers are never changed and never removed, whoever asks.
    #[test]
    fn outcomes_and_history_resets_are_never_changed_or_removed() {
        let (_tmp, store, job) = fixture();
        let first = store.insert_print_outcome(&report(&store, &job)).unwrap();
        assert_eq!(
            store.print_outcomes_of_job(&job).unwrap(),
            vec![first.clone()]
        );
        let connection = store.lock();
        connection
            .execute(
                "INSERT INTO print_history_resets VALUES ('r1', 'bambu-x2d', 'textured-pei', \
                 'pla-generic', 1)",
                [],
            )
            .unwrap();
        for (sql, refused) in [
            (
                "UPDATE print_outcomes SET outcome = 'fine'",
                "never changed",
            ),
            ("UPDATE print_outcomes SET words = ''", "never changed"),
            ("DELETE FROM print_outcomes", "never removed"),
            (
                "UPDATE print_history_resets SET created_at_ms = 2",
                "never changed",
            ),
            ("DELETE FROM print_history_resets", "never removed"),
        ] {
            let error = connection.execute(sql, []).unwrap_err().to_string();
            assert!(error.contains(refused), "{sql}: {error}");
        }
        drop(connection);
        assert_eq!(store.print_outcomes_of_job(&job).unwrap(), vec![first]);
    }

    /// A reset is placed by the order of writing, not by the clock: a report written with a
    /// clock an hour ahead stays before a reset written after it, and a report written after
    /// a reset that carries a time an hour ahead counts after it.
    #[test]
    fn a_reset_and_its_reports_are_ordered_by_writing_not_by_the_clock() {
        let ahead = now_ms() + 3_600_000;
        let key = ("bambu-x2d", "textured-pei", "pla-generic");
        let (_tmp, store, job) = fixture();
        let new = report(&store, &job);
        store
            .lock()
            .execute(
                "INSERT INTO print_outcomes (id, job_id, project_id, version, slice_sha256, \
                 test_piece, printer_id, plate_type, material_id, nozzle_mm, \
                 calibration_sha256, delivery, simulated, outcome, defects_json, rows_json, \
                 words, created_at_ms) VALUES ('o1', ?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, 0.4, \
                 NULL, 'export_to_folder', 0, 'defects', '[\"lifted\"]', '[]', '', ?8)",
                params![
                    new.job_id,
                    new.project_id,
                    new.version,
                    new.slice_sha256,
                    key.0,
                    key.1,
                    key.2,
                    ahead
                ],
            )
            .unwrap();
        assert_eq!(
            store
                .print_outcomes_of_key(key.0, key.1, key.2, i64::MIN)
                .unwrap()
                .len(),
            1
        );
        let reset = store.add_history_reset(key.0, key.1, key.2).unwrap();
        assert!(reset.created_at_ms >= ahead);
        assert!(
            store
                .print_outcomes_of_key(key.0, key.1, key.2, reset.created_at_ms)
                .unwrap()
                .is_empty()
        );
        let later = store.insert_print_outcome(&new).unwrap();
        assert!(later.created_at_ms > reset.created_at_ms);
        let after = store
            .print_outcomes_of_key(key.0, key.1, key.2, reset.created_at_ms)
            .unwrap();
        assert_eq!(after, vec![later]);
        // A second reset comes after the report, even with the clock behind both.
        let again = store.add_history_reset(key.0, key.1, key.2).unwrap();
        assert!(again.created_at_ms >= after[0].created_at_ms);
        assert!(
            store
                .print_outcomes_of_key(key.0, key.1, key.2, again.created_at_ms)
                .unwrap()
                .is_empty()
        );
    }

    /// A decision is written once: a second write is answered with false and changes
    /// nothing, and the trigger refuses any other way to change it.
    #[test]
    fn a_print_decision_is_written_once() {
        let (_tmp, store, job) = fixture();
        assert_eq!(store.print_decision(&job).unwrap(), None);
        assert!(store.set_print_decision(&job, r#"{"schema":1}"#).unwrap());
        assert!(!store.set_print_decision(&job, r#"{"schema":2}"#).unwrap());
        assert_eq!(
            store.print_decision(&job).unwrap().as_deref(),
            Some(r#"{"schema":1}"#)
        );
        let error = store
            .lock()
            .execute("UPDATE pending_print_jobs SET decision_json = '{}'", [])
            .unwrap_err()
            .to_string();
        assert!(error.contains("never changed"), "{error}");
        // A status change leaves the decision as it is.
        store
            .update_print_job(&job, &["pending"], "starting", Some("x"), &json!({}))
            .unwrap();
        assert_eq!(
            store.print_decision(&job).unwrap().as_deref(),
            Some(r#"{"schema":1}"#)
        );
        assert!(matches!(
            store.set_print_decision("missing", "{}"),
            Err(StoreError::NotFound { .. })
        ));
        assert!(matches!(
            store.set_print_decision(&job, &"x".repeat(MAX_DECISION_BYTES + 1)),
            Err(StoreError::Invalid(_))
        ));
    }

    /// A job takes four reports, newest first; a fifth is refused and nothing is added.
    #[test]
    fn a_job_takes_at_most_four_reports_newest_first() {
        let (_tmp, store, job) = fixture();
        let mut ids = Vec::new();
        for outcome in ["fine", "defects", "failed", "not_printed"] {
            let mut new = report(&store, &job);
            new.outcome = outcome.into();
            ids.push(store.insert_print_outcome(&new).unwrap().id);
        }
        let error = store
            .insert_print_outcome(&report(&store, &job))
            .unwrap_err();
        assert!(matches!(error, StoreError::Invalid(_)), "{error}");
        let stored: Vec<String> = store
            .print_outcomes_of_job(&job)
            .unwrap()
            .into_iter()
            .map(|record| record.id)
            .collect();
        ids.reverse();
        assert_eq!(stored, ids);
        let project = store.print_job(&job).unwrap().project_id;
        assert_eq!(store.print_outcomes_of_project(&project).unwrap().len(), 4);
        // An outcome outside the closed list is refused by the table itself.
        let error = store
            .lock()
            .execute(
                "INSERT INTO print_outcomes (id, job_id, project_id, version, slice_sha256, \
                 printer_id, material_id, nozzle_mm, delivery, simulated, outcome, \
                 created_at_ms) VALUES ('x', ?1, ?2, 1, 'ff', 'p', 'm', 0.4, 'd', 0, \
                 'melted', 1)",
                params![job, project],
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("CHECK"), "{error}");
    }
}
