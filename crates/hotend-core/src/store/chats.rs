//! The store's chats: several conversations in one project, each starting from a version.
//!
//! Guarantees:
//! - Every project has exactly one first chat. Its id is the project's own id, it has no start
//!   version, and it holds every version and transcript line from before chats existed.
//! - A chat of another project is answered as not found: every call names the project and
//!   the chat together.
//! - The chat of a version row and of a transcript row is decided in one place only,
//!   [`CHAT_OF`]: the row's chat column, or the project's id when the column is empty (rows
//!   written before chats existed). New rows always write their chat.
//! - A chat keeps its id, its project and its start version (a trigger), and is never removed
//!   (a trigger). Versions stay numbered per project and immutable.
//! - A chat's line is the versions it made and its start version with all of that version's
//!   ancestors. Its current version moves only along that line; anything else is refused as
//!   [`StoreError::NotOnLine`].
//! - The project's `current_version` is always the current version of its active chat: every
//!   setter writes both in one transaction.
//! - An archived chat is read only: no history, transcript line or current version is written
//!   for it, and it cannot become the active chat. The last chat of a project that is not
//!   archived cannot be archived.
//! - A chat's name is the maker's words: one line of visible characters, 1 to
//!   [`MAX_CHAT_NAME`] characters. It is never placed in a model prompt.

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{MAX_HISTORY_BYTES, Store, StoreError, TranscriptEntry, not_found};
use crate::util::{new_id, now_ms};

/// Longest chat name, in characters.
pub const MAX_CHAT_NAME: usize = 80;
/// The most chats one project may have, archived ones counted.
pub const MAX_CHATS: usize = 200;
/// The name of every project's first chat.
pub const FIRST_CHAT_NAME: &str = "Main";
/// How many characters of its first message name a new chat.
const AUTO_NAME_CHARS: usize = 48;

/// The one place that decides which chat a version row or a transcript row belongs to. The
/// index `transcript_by_chat` (migration 9) is on this exact expression.
pub(super) const CHAT_OF: &str = "COALESCE(chat_id, project_id)";

/// A chat's transcript, oldest first; served by the index `transcript_by_chat`.
const CHAT_TRANSCRIPT: &str = "SELECT id, run_id, role, text, at_ms, remembered FROM transcript \
     WHERE project_id = ?1 AND COALESCE(chat_id, project_id) = ?2 ORDER BY id";

/// One conversation of a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chat {
    pub id: String,
    pub project_id: String,
    /// The maker's name for it, or one Hotend made while `auto_name` is true.
    pub name: String,
    /// The version it started from; `None` only for the project's first chat.
    pub start_version: Option<u32>,
    /// The version its tools and edits act on; `None` until the first chat's first build.
    pub current_version: Option<u32>,
    /// Hidden and read only.
    pub archived: bool,
    /// Whether Hotend still names it (from its first message); a rename ends this.
    pub auto_name: bool,
    pub created_at_ms: i64,
    /// The last time it changed: a version, a line of its conversation, a rename.
    pub updated_at_ms: i64,
}

/// The name as it is stored, or why it cannot be a chat name: line breaks, tabs and
/// invisible characters become spaces, runs of spaces one space, and the result must have 1
/// to [`MAX_CHAT_NAME`] characters.
pub fn chat_name(name: &str) -> Result<String, StoreError> {
    let cleaned = crate::research::plain(name, usize::MAX);
    let count = cleaned.chars().count();
    if count == 0 || count > MAX_CHAT_NAME {
        return Err(StoreError::Invalid(format!(
            "a chat name must have 1 to {MAX_CHAT_NAME} characters"
        )));
    }
    Ok(cleaned)
}

/// The name Hotend gives a new chat until its first message.
pub fn start_name(version: u32) -> String {
    format!("From version {version}")
}

/// The name Hotend gives a chat from its first message: the first characters of the message
/// as one line; `None` when the message has no visible character.
fn name_from_message(text: &str) -> Option<String> {
    let cleaned = crate::research::plain(text, usize::MAX);
    let name: String = cleaned.chars().take(AUTO_NAME_CHARS).collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_owned())
}

const CHAT_COLUMNS: &str = "SELECT id, project_id, name, start_version, current_version, \
     archived, auto_name, created_at_ms, updated_at_ms FROM chats";

fn chat_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Chat> {
    Ok(Chat {
        id: row.get(0)?,
        project_id: row.get(1)?,
        name: row.get(2)?,
        start_version: row.get(3)?,
        current_version: row.get(4)?,
        archived: row.get(5)?,
        auto_name: row.get(6)?,
        created_at_ms: row.get(7)?,
        updated_at_ms: row.get(8)?,
    })
}

/// The chat `chat_id` of the project `project_id`, or not found.
pub(super) fn chat_in(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
) -> Result<Chat, StoreError> {
    connection
        .query_row(
            &format!("{CHAT_COLUMNS} WHERE project_id = ?1 AND id = ?2"),
            params![project_id, chat_id],
            chat_row,
        )
        .optional()?
        .ok_or_else(|| not_found("chat", chat_id))
}

/// The project's active chat (its first chat when none was ever chosen), or not found when
/// the project does not exist.
pub(super) fn active_in(connection: &Connection, project_id: &str) -> Result<Chat, StoreError> {
    let active: Option<String> = connection
        .query_row(
            "SELECT COALESCE(active_chat, id) FROM projects WHERE id = ?1",
            [project_id],
            |row| row.get(0),
        )
        .optional()?;
    let active = active.ok_or_else(|| not_found("project", project_id))?;
    chat_in(connection, project_id, &active)
}

/// Why a write in an archived chat is refused.
pub const CHAT_ARCHIVED: &str = "this chat is archived and read only; bring it back first";

/// Refuses a write in an archived chat.
pub(super) fn writable(chat: &Chat) -> Result<(), StoreError> {
    if chat.archived {
        return Err(StoreError::Invalid(CHAT_ARCHIVED.to_owned()));
    }
    Ok(())
}

/// The numbers of the versions on a chat's line, in order.
pub(super) fn line_in(connection: &Connection, chat: &Chat) -> Result<Vec<u32>, StoreError> {
    let mut statement = connection.prepare(&format!(
        "WITH RECURSIVE start(number) AS ( \
             SELECT ?3 WHERE ?3 IS NOT NULL \
             UNION \
             SELECT v.parent FROM versions v JOIN start ON v.number = start.number \
             WHERE v.project_id = ?1 AND v.parent IS NOT NULL \
         ) \
         SELECT number FROM versions WHERE project_id = ?1 AND {CHAT_OF} = ?2 \
         UNION SELECT number FROM start ORDER BY 1"
    ))?;
    let rows = statement.query_map(
        params![chat.project_id, chat.id, chat.start_version],
        |row| row.get(0),
    )?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Makes `chat` the project's active chat with `current` as its current version; both the
/// chat's and the project's current version are written.
pub(super) fn make_active(
    connection: &Connection,
    chat: &Chat,
    current: Option<u32>,
    touched: Option<i64>,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE chats SET current_version = ?3, updated_at_ms = COALESCE(?4, updated_at_ms) \
         WHERE project_id = ?1 AND id = ?2",
        params![chat.project_id, chat.id, current, touched],
    )?;
    connection.execute(
        "UPDATE projects SET active_chat = ?2, current_version = ?3, \
         updated_at_ms = COALESCE(?4, updated_at_ms) WHERE id = ?1",
        params![chat.project_id, chat.id, current, touched],
    )?;
    Ok(())
}

impl Store {
    /// A project's chats, archived ones included, most recently changed first.
    pub fn chats(&self, project_id: &str) -> Result<Vec<Chat>, StoreError> {
        self.project(project_id)?;
        let connection = self.lock();
        let mut statement = connection.prepare(&format!(
            "{CHAT_COLUMNS} WHERE project_id = ?1 ORDER BY updated_at_ms DESC, id DESC"
        ))?;
        let rows = statement.query_map([project_id], chat_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// One chat of a project.
    pub fn chat(&self, project_id: &str, chat_id: &str) -> Result<Chat, StoreError> {
        chat_in(&self.lock(), project_id, chat_id)
    }

    /// The project's active chat: the one its current version belongs to.
    pub fn active_chat(&self, project_id: &str) -> Result<Chat, StoreError> {
        active_in(&self.lock(), project_id)
    }

    /// The chat a version belongs to.
    pub fn version_chat(&self, project_id: &str, number: u32) -> Result<String, StoreError> {
        self.lock()
            .query_row(
                &format!("SELECT {CHAT_OF} FROM versions WHERE project_id = ?1 AND number = ?2"),
                params![project_id, number],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| not_found("version", &format!("{project_id}/{number}")))
    }

    /// Starts a new chat from an existing version of the same project. It becomes the active
    /// chat, with that version as its current one and an empty conversation. Without `name`
    /// it is named after its start version until its first message names it; a given name
    /// is checked like a rename and ends Hotend's naming.
    pub fn chat_create(
        &self,
        project_id: &str,
        from_version: u32,
        name: Option<&str>,
    ) -> Result<Chat, StoreError> {
        let given = name.map(chat_name).transpose()?;
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        active_in(&transaction, project_id)?;
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM versions WHERE project_id = ?1 AND number = ?2)",
            params![project_id, from_version],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(not_found(
                "version",
                &format!("{project_id}/{from_version}"),
            ));
        }
        let count: i64 = transaction.query_row(
            "SELECT COUNT(*) FROM chats WHERE project_id = ?1",
            [project_id],
            |row| row.get(0),
        )?;
        if count >= MAX_CHATS as i64 {
            return Err(StoreError::Invalid(format!(
                "a project has at most {MAX_CHATS} chats, archived ones counted"
            )));
        }
        let at = now_ms();
        let chat = Chat {
            id: new_id(),
            project_id: project_id.to_owned(),
            auto_name: given.is_none(),
            name: given.unwrap_or_else(|| start_name(from_version)),
            start_version: Some(from_version),
            current_version: Some(from_version),
            archived: false,
            created_at_ms: at,
            updated_at_ms: at,
        };
        transaction.execute(
            "INSERT INTO chats (id, project_id, name, start_version, current_version, \
             archived, auto_name, created_at_ms, updated_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?7)",
            params![
                chat.id,
                chat.project_id,
                chat.name,
                chat.start_version,
                chat.current_version,
                chat.auto_name,
                at
            ],
        )?;
        make_active(&transaction, &chat, chat.current_version, Some(at))?;
        transaction.commit()?;
        Ok(chat)
    }

    /// Renames a chat; Hotend no longer names it.
    pub fn chat_rename(
        &self,
        project_id: &str,
        chat_id: &str,
        name: &str,
    ) -> Result<Chat, StoreError> {
        let name = chat_name(name)?;
        let connection = self.lock();
        chat_in(&connection, project_id, chat_id)?;
        connection.execute(
            "UPDATE chats SET name = ?3, auto_name = 0, updated_at_ms = ?4 \
             WHERE project_id = ?1 AND id = ?2",
            params![project_id, chat_id, name, now_ms()],
        )?;
        chat_in(&connection, project_id, chat_id)
    }

    /// Names a chat from its first message while Hotend still names it, once.
    pub fn chat_name_from_message(
        &self,
        project_id: &str,
        chat_id: &str,
        text: &str,
    ) -> Result<Chat, StoreError> {
        let connection = self.lock();
        let chat = chat_in(&connection, project_id, chat_id)?;
        if !chat.auto_name {
            return Ok(chat);
        }
        let Some(name) = name_from_message(text) else {
            return Ok(chat);
        };
        connection.execute(
            "UPDATE chats SET name = ?3, auto_name = 0 WHERE project_id = ?1 AND id = ?2",
            params![project_id, chat_id, name],
        )?;
        chat_in(&connection, project_id, chat_id)
    }

    /// Archives a chat (`archived`) or brings it back. Archiving the active chat makes the
    /// most recently changed chat that is not archived the active one.
    pub fn chat_archive(
        &self,
        project_id: &str,
        chat_id: &str,
        archived: bool,
    ) -> Result<Chat, StoreError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let chat = chat_in(&transaction, project_id, chat_id)?;
        if archived && !chat.archived {
            let next = transaction
                .query_row(
                    &format!(
                        "{CHAT_COLUMNS} WHERE project_id = ?1 AND id <> ?2 AND archived = 0 \
                         ORDER BY updated_at_ms DESC, id DESC LIMIT 1"
                    ),
                    params![project_id, chat_id],
                    chat_row,
                )
                .optional()?;
            let Some(next) = next else {
                return Err(StoreError::Invalid(
                    "the last chat of a project that is not archived cannot be archived".to_owned(),
                ));
            };
            transaction.execute(
                "UPDATE chats SET archived = 1 WHERE project_id = ?1 AND id = ?2",
                params![project_id, chat_id],
            )?;
            if active_in(&transaction, project_id)?.id == chat.id {
                make_active(&transaction, &next, next.current_version, None)?;
            }
        } else if !archived && chat.archived {
            transaction.execute(
                "UPDATE chats SET archived = 0 WHERE project_id = ?1 AND id = ?2",
                params![project_id, chat_id],
            )?;
        }
        let chat = chat_in(&transaction, project_id, chat_id)?;
        transaction.commit()?;
        Ok(chat)
    }

    /// Makes a chat the active one, with its own current version.
    pub fn chat_use(&self, project_id: &str, chat_id: &str) -> Result<Chat, StoreError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let chat = chat_in(&transaction, project_id, chat_id)?;
        writable(&chat)?;
        make_active(&transaction, &chat, chat.current_version, None)?;
        transaction.commit()?;
        Ok(chat)
    }

    /// The versions on a chat's line, in order: the versions it made, and its start version
    /// with all of that version's ancestors.
    pub fn chat_line(&self, project_id: &str, chat_id: &str) -> Result<Vec<u32>, StoreError> {
        let connection = self.lock();
        let chat = chat_in(&connection, project_id, chat_id)?;
        line_in(&connection, &chat)
    }

    /// Moves a chat's current version to a version on its line (revert or restore) and makes
    /// the chat the active one.
    pub fn set_chat_current_version(
        &self,
        project_id: &str,
        chat_id: &str,
        number: u32,
    ) -> Result<Chat, StoreError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let chat = chat_in(&transaction, project_id, chat_id)?;
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM versions WHERE project_id = ?1 AND number = ?2)",
            params![project_id, number],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(not_found("version", &format!("{project_id}/{number}")));
        }
        writable(&chat)?;
        if !line_in(&transaction, &chat)?.contains(&number) {
            return Err(StoreError::NotOnLine { version: number });
        }
        make_active(&transaction, &chat, Some(number), Some(now_ms()))?;
        let chat = chat_in(&transaction, project_id, chat_id)?;
        transaction.commit()?;
        Ok(chat)
    }

    /// A chat's provider-native history and the provider kind it belongs to.
    pub fn chat_history(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> Result<Option<(String, Vec<Value>)>, StoreError> {
        let connection = self.lock();
        chat_in(&connection, project_id, chat_id)?;
        let row: Option<(String, String)> = connection
            .query_row(
                "SELECT provider, history_json FROM chat_messages WHERE chat_id = ?1",
                [chat_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        row.map(|(provider, json)| {
            serde_json::from_str(&json)
                .map(|history| (provider, history))
                .map_err(|source| StoreError::Corrupt {
                    what: "message history",
                    source,
                })
        })
        .transpose()
    }

    /// Replaces a chat's history.
    pub fn set_chat_history(
        &self,
        project_id: &str,
        chat_id: &str,
        provider: &str,
        history: &[Value],
    ) -> Result<(), StoreError> {
        let json = serde_json::to_string(history).map_err(|source| StoreError::Corrupt {
            what: "message history",
            source,
        })?;
        if json.len() > MAX_HISTORY_BYTES {
            return Err(StoreError::Invalid(format!(
                "the conversation history is larger than {MAX_HISTORY_BYTES} bytes; start a new \
                 chat"
            )));
        }
        let connection = self.lock();
        writable(&chat_in(&connection, project_id, chat_id)?)?;
        let at = now_ms();
        connection.execute(
            "INSERT INTO chat_messages (chat_id, provider, history_json, updated_at_ms) \
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT(chat_id) DO UPDATE SET \
             provider = excluded.provider, history_json = excluded.history_json, \
             updated_at_ms = excluded.updated_at_ms",
            params![chat_id, provider, json, at],
        )?;
        connection.execute(
            "UPDATE chats SET updated_at_ms = ?3 WHERE project_id = ?1 AND id = ?2",
            params![project_id, chat_id, at],
        )?;
        Ok(())
    }

    /// Appends a line to a chat's readable transcript.
    pub fn append_chat_transcript(
        &self,
        project_id: &str,
        chat_id: &str,
        run_id: &str,
        role: &str,
        text: &str,
    ) -> Result<(), StoreError> {
        let connection = self.lock();
        writable(&chat_in(&connection, project_id, chat_id)?)?;
        let at = now_ms();
        connection.execute(
            "INSERT INTO transcript (project_id, chat_id, run_id, role, text, at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![project_id, chat_id, run_id, role, text, at],
        )?;
        connection.execute(
            "UPDATE chats SET updated_at_ms = ?3 WHERE project_id = ?1 AND id = ?2",
            params![project_id, chat_id, at],
        )?;
        Ok(())
    }

    /// Maker messages that may hold as-yet unbuilt measurements, newest first.
    /// Once a build succeeds, its immutable result takes over. Never consult
    /// messages from other chats or runs whose history was discarded.
    pub(crate) fn pending_measurements(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> Result<Vec<String>, StoreError> {
        let connection = self.lock();
        chat_in(&connection, project_id, chat_id)?;
        let mut statement = connection.prepare(&format!(
            "SELECT text FROM transcript WHERE project_id = ?1 AND {CHAT_OF} = ?2 \
             AND role = 'user' AND remembered = 1 AND text LIKE '%lock%' \
             AND at_ms > COALESCE((SELECT MAX(created_at_ms) FROM versions \
                 WHERE project_id = ?1 AND {CHAT_OF} = ?2 AND status = 'ok'), -1) \
             ORDER BY id DESC"
        ))?;
        let rows = statement.query_map(params![project_id, chat_id], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// A chat's readable transcript, oldest first.
    pub fn chat_transcript(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> Result<Vec<TranscriptEntry>, StoreError> {
        let connection = self.lock();
        chat_in(&connection, project_id, chat_id)?;
        let mut statement = connection.prepare(CHAT_TRANSCRIPT)?;
        let rows = statement.query_map(params![project_id, chat_id], |row| {
            Ok(TranscriptEntry {
                id: row.get(0)?,
                run_id: row.get(1)?,
                role: row.get(2)?,
                text: row.get(3)?,
                at_ms: row.get(4)?,
                remembered: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The maker's own messages a design review of version `number` reads, oldest first:
    /// those of the version's chat written before the version, and back along the chats it
    /// started from, those of each earlier chat written at or before the creation of the
    /// version the next chat started from. Never a line of the assistant. A message written
    /// later in any of these chats is not read, so the input of a version stays the same as
    /// the conversations go on.
    pub fn asked_entries(
        &self,
        project_id: &str,
        number: u32,
    ) -> Result<Vec<TranscriptEntry>, StoreError> {
        let connection = self.lock();
        let version_of = |number: u32| -> Result<(i64, String), StoreError> {
            connection
                .query_row(
                    &format!(
                        "SELECT created_at_ms, {CHAT_OF} FROM versions \
                         WHERE project_id = ?1 AND number = ?2"
                    ),
                    params![project_id, number],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?
                .ok_or_else(|| not_found("version", &format!("{project_id}/{number}")))
        };
        let (mut cutoff, mut chat_id) = version_of(number)?;
        let mut inclusive = false;
        let mut asked: Vec<TranscriptEntry> = Vec::new();
        // Each step goes to an older version, so the chain ends; the bound is a guard.
        for _ in 0..=MAX_CHATS {
            let chat = chat_in(&connection, project_id, &chat_id)?;
            let mut statement = connection.prepare(CHAT_TRANSCRIPT)?;
            let lines = statement
                .query_map(params![project_id, chat.id], |row| {
                    Ok(TranscriptEntry {
                        id: row.get(0)?,
                        run_id: row.get(1)?,
                        role: row.get(2)?,
                        text: row.get(3)?,
                        at_ms: row.get(4)?,
                        remembered: row.get(5)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut chosen: Vec<TranscriptEntry> = lines
                .into_iter()
                .filter(|line| {
                    line.role == "user"
                        && (line.at_ms < cutoff || (inclusive && line.at_ms == cutoff))
                })
                .collect();
            chosen.append(&mut asked);
            asked = chosen;
            let Some(start) = chat.start_version else {
                break;
            };
            (cutoff, chat_id) = version_of(start)?;
            inclusive = true;
        }
        Ok(asked)
    }

    /// The hashes of the research notes block a chat's history was last shown and of the
    /// request shape of its last stored run.
    pub fn chat_research_hashes(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> Result<(String, String), StoreError> {
        let connection = self.lock();
        chat_in(&connection, project_id, chat_id)?;
        Ok(connection.query_row(
            "SELECT notes_shown_hash, shape_hash FROM chats WHERE project_id = ?1 AND id = ?2",
            params![project_id, chat_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    /// Stores a chat's two research hashes; a value that is `None` keeps what is stored.
    pub fn set_chat_research_hashes(
        &self,
        project_id: &str,
        chat_id: &str,
        notes_shown: Option<&str>,
        shape: Option<&str>,
    ) -> Result<(), StoreError> {
        let connection = self.lock();
        chat_in(&connection, project_id, chat_id)?;
        connection.execute(
            "UPDATE chats SET notes_shown_hash = COALESCE(?3, notes_shown_hash), \
             shape_hash = COALESCE(?4, shape_hash) WHERE project_id = ?1 AND id = ?2",
            params![project_id, chat_id, notes_shown, shape],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use rusqlite::{Connection, params};
    use serde_json::json;

    use super::{
        CHAT_OF, CHAT_TRANSCRIPT, Chat, FIRST_CHAT_NAME, MAX_CHAT_NAME, MAX_CHATS, chat_name,
    };
    use crate::paths::DataDir;
    use crate::store::{MIGRATIONS, NewVersion, Store, StoreError, VersionStatus, migrate_with};

    fn fixture() -> (tempfile::TempDir, DataDir, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::resolve(Some(tmp.path())).unwrap();
        let store = Store::open(&data.db_path()).unwrap();
        (tmp, data, store)
    }

    fn staged(data: &DataDir, marker: &str) -> PathBuf {
        let dir = data.jobs_dir().join(format!("staged-{marker}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("model.py"), marker).unwrap();
        dir
    }

    /// A version made in a chat, with `parent` as its parent.
    fn new_version(parent: Option<u32>) -> NewVersion {
        NewVersion {
            parent,
            origin: "write_model_code".into(),
            note: String::new(),
            status: VersionStatus::Ok,
            code_sha256: "00".into(),
            params: BTreeMap::new(),
        }
    }

    /// Builds the next version in chat `chat`, with `parent` as its parent.
    fn build(store: &Store, data: &DataDir, project: &str, chat: &str, parent: Option<u32>) -> u32 {
        let marker = format!("{project}-{}", store.list_versions(project).unwrap().len());
        store
            .create_version(
                data,
                project,
                chat,
                &staged(data, &marker),
                new_version(parent),
            )
            .unwrap()
            .number
    }

    /// The project's current version is always its active chat's.
    fn assert_current_follows_active(store: &Store, project: &str) {
        let active = store.active_chat(project).unwrap();
        assert_eq!(
            store.project(project).unwrap().current_version,
            active.current_version
        );
    }

    fn rows(connection: &Connection, sql: &str) -> Vec<Vec<rusqlite::types::Value>> {
        let mut statement = connection.prepare(sql).unwrap();
        let width = statement.column_count();
        statement
            .query_map([], |row| {
                (0..width)
                    .map(|i| row.get(i))
                    .collect::<Result<Vec<_>, _>>()
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn file_hash(path: &Path) -> String {
        crate::util::sha256_hex(&std::fs::read(path).unwrap())
    }

    /// A store written by a build that stopped at schema 8, filled with invented data, is
    /// migrated on a copy: the copy opens at 9, every moved row is the same byte for byte,
    /// versions are untouched and still immutable, and the source file is unchanged.
    #[test]
    fn a_store_at_schema_8_is_migrated_on_a_copy_row_by_row() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source.db");
        let history = json!([
            {"role": "user", "content": "a box 100 mm wide"},
            {"role": "assistant", "content": [{"type": "text", "text": "Version 1 is 100 mm."}]}
        ])
        .to_string();
        {
            let mut connection = Connection::open(&source).unwrap();
            migrate_with(&mut connection, &MIGRATIONS[..8]).unwrap();
            connection
                .execute_batch(&format!(
                    "INSERT INTO projects VALUES ('p-100', 'Box 100', 1000, 5000, 4);
                     INSERT INTO projects VALUES ('p-200', 'Empty 200', 2000, 2000, NULL);
                     INSERT INTO versions VALUES ('p-100', 1, 1000, NULL, 'write_model_code',
                         'first', 'ok', 'aa', '{{\"width\":100.0}}');
                     INSERT INTO versions VALUES ('p-100', 2, 2000, 1, 'set_parameter', '',
                         'ok', 'aa', '{{\"width\":200.0}}');
                     INSERT INTO versions VALUES ('p-100', 3, 3000, 2, 'parameter_set', '',
                         'check_error', 'bb', '{{\"width\":300.0}}');
                     INSERT INTO versions VALUES ('p-100', 4, 4000, 2, 'write_model_code', '',
                         'ok', 'cc', '{{}}');
                     INSERT INTO versions VALUES ('p-100', 5, 5000, 4, 'set_parameter', '',
                         'ok', 'cc', '{{\"width\":500.0}}');
                     INSERT INTO messages VALUES ('p-100', 'anthropic', '{history}', 4500);
                     INSERT INTO transcript (project_id, run_id, role, text, at_ms, remembered)
                         VALUES ('p-100', 'r-1', 'user', 'a box 100 mm wide', 1000, 1),
                                ('p-100', 'r-1', 'assistant', 'Version 1 is 100 mm.', 1100, 1),
                                ('p-100', 'r-2', 'user', 'make it 200', 2000, 0),
                                ('p-100', 'r-3', 'user', 'go back to 2', 3900, 1);
                     INSERT INTO project_research (project_id, searches, notes_shown_hash,
                         shape_hash) VALUES ('p-100', 10, 'anthropic:n100', 's100');"
                ))
                .unwrap();
        }
        let source_hash = file_hash(&source);
        let before = {
            let connection = Connection::open(&source).unwrap();
            (
                rows(
                    &connection,
                    "SELECT * FROM versions ORDER BY project_id, number",
                ),
                rows(&connection, "SELECT * FROM transcript ORDER BY id"),
                rows(&connection, "SELECT * FROM messages ORDER BY project_id"),
                rows(&connection, "SELECT * FROM projects ORDER BY id"),
                rows(
                    &connection,
                    "SELECT name, sql FROM sqlite_master WHERE type = 'trigger' \
                     AND tbl_name = 'versions' ORDER BY name",
                ),
            )
        };
        let (versions, transcript, messages, projects, triggers) = before;
        assert_eq!(
            (versions.len(), transcript.len(), messages.len()),
            (5, 4, 1)
        );

        let copy = tmp.path().join("copy.db");
        std::fs::copy(&source, &copy).unwrap();
        let store = Store::open(&copy).unwrap();
        assert_eq!(
            file_hash(&source),
            source_hash,
            "the source is never changed"
        );

        let connection = store.lock();
        let schema: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(schema, 9);
        // Versions: every row as it was, with an empty chat column; the triggers as they were.
        let after = rows(
            &connection,
            "SELECT project_id, number, created_at_ms, parent, origin, note, status, \
             code_sha256, params_json FROM versions ORDER BY project_id, number",
        );
        assert_eq!(after, versions);
        let empty: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM versions WHERE chat_id IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(empty, 5);
        assert_eq!(
            rows(
                &connection,
                "SELECT name, sql FROM sqlite_master WHERE type = 'trigger' \
                 AND tbl_name = 'versions' ORDER BY name",
            ),
            triggers
        );
        for sql in [
            "UPDATE versions SET note = 'changed' WHERE number = 1",
            "UPDATE versions SET chat_id = project_id",
            "DELETE FROM versions WHERE number = 5",
        ] {
            let error = connection.execute(sql, []).unwrap_err().to_string();
            assert!(error.contains("versions are immutable"), "{sql}: {error}");
        }
        // Transcript: every row as it was, now in the first chat.
        assert_eq!(
            rows(
                &connection,
                "SELECT id, project_id, run_id, role, text, at_ms, remembered FROM transcript \
                 ORDER BY id",
            ),
            transcript
        );
        let first_chat: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM transcript WHERE chat_id = project_id",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(first_chat, 4);
        // History: moved byte for byte, and `messages` is gone.
        assert_eq!(
            rows(
                &connection,
                "SELECT chat_id, provider, history_json, updated_at_ms FROM chat_messages \
                 ORDER BY chat_id",
            ),
            messages
        );
        let messages_left: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'messages'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(messages_left, 0);
        // Projects: as they were, each with its first chat active.
        assert_eq!(
            rows(
                &connection,
                "SELECT id, name, created_at_ms, updated_at_ms, current_version FROM projects \
                 ORDER BY id",
            ),
            projects
        );
        assert_eq!(
            rows(
                &connection,
                "SELECT COUNT(*) FROM projects WHERE active_chat = id"
            ),
            rows(&connection, "SELECT COUNT(*) FROM projects")
        );
        let problems = rows(&connection, "PRAGMA foreign_key_check");
        assert!(problems.is_empty(), "{problems:?}");
        let integrity: String = connection
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
        drop(connection);

        // Through the store: one chat per project, named Main, with the project's current
        // version, the history and the research hashes.
        let chats = store.chats("p-100").unwrap();
        assert_eq!(
            chats,
            vec![Chat {
                id: "p-100".into(),
                project_id: "p-100".into(),
                name: FIRST_CHAT_NAME.into(),
                start_version: None,
                current_version: Some(4),
                archived: false,
                auto_name: false,
                created_at_ms: 1000,
                updated_at_ms: 5000,
            }]
        );
        let empty_project = store.chats("p-200").unwrap();
        assert_eq!(empty_project.len(), 1);
        assert_eq!(
            (
                empty_project[0].id.as_str(),
                empty_project[0].current_version
            ),
            ("p-200", None)
        );
        let (provider, stored) = store.chat_history("p-100", "p-100").unwrap().unwrap();
        assert_eq!(provider, "anthropic");
        assert_eq!(serde_json::to_string(&stored).unwrap(), history);
        assert_eq!(store.chat_history("p-200", "p-200").unwrap(), None);
        assert_eq!(store.chat_transcript("p-100", "p-100").unwrap().len(), 4);
        let research = store.research_row("p-100").unwrap();
        assert_eq!(
            (
                research.searches,
                research.notes_shown_hash.as_str(),
                research.shape_hash.as_str()
            ),
            (10, "anthropic:n100", "s100")
        );
        for number in 1..=5 {
            assert_eq!(store.version_chat("p-100", number).unwrap(), "p-100");
        }
        assert_eq!(store.chat_line("p-100", "p-100").unwrap(), [1, 2, 3, 4, 5]);
        assert_current_follows_active(&store, "p-100");
    }

    /// A store at schema 9 is refused, by its schema number, by code that knows 8: what an
    /// earlier build does with a migrated folder.
    #[test]
    fn a_store_at_schema_9_is_refused_by_code_that_knows_8() {
        let (_tmp, data, store) = fixture();
        store.create_project("Box 100").unwrap();
        drop(store);
        let mut connection = Connection::open(data.db_path()).unwrap();
        let error = migrate_with(&mut connection, &MIGRATIONS[..8]).unwrap_err();
        assert!(
            matches!(
                error,
                StoreError::TooNew {
                    found: 9,
                    supported: 8
                }
            ),
            "{error}"
        );
        assert!(error.to_string().contains("update Hotend"), "{error}");
    }

    /// A chat's transcript is read through the index on the chat expression, with the SQLite
    /// that ships in the build, on a store without statistics.
    #[test]
    fn a_chat_transcript_is_read_through_its_index() {
        assert!(CHAT_TRANSCRIPT.contains(CHAT_OF));
        let (_tmp, _data, store) = fixture();
        let project = store.create_project("Box 100").unwrap().id;
        for index in 0..100 {
            store
                .append_chat_transcript(&project, &project, "r-1", "user", &format!("line {index}"))
                .unwrap();
        }
        let connection = store.lock();
        let plan: Vec<String> = connection
            .prepare(&format!("EXPLAIN QUERY PLAN {CHAT_TRANSCRIPT}"))
            .unwrap()
            .query_map(params![project, project], |row| row.get(3))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            plan,
            ["SEARCH transcript USING INDEX transcript_by_chat (project_id=? AND <expr>=?)"]
        );
    }

    #[test]
    fn a_new_project_has_one_first_chat_with_its_own_id() {
        let (_tmp, data, store) = fixture();
        let project = store.create_project("Box 100").unwrap();
        let chats = store.chats(&project.id).unwrap();
        assert_eq!(chats.len(), 1);
        let first = &chats[0];
        assert_eq!(
            (
                first.id.as_str(),
                first.name.as_str(),
                first.start_version,
                first.archived,
                first.auto_name
            ),
            (project.id.as_str(), FIRST_CHAT_NAME, None, false, false)
        );
        assert_eq!(store.active_chat(&project.id).unwrap().id, project.id);
        let one = build(&store, &data, &project.id, &project.id, None);
        // A new version writes its chat, the first chat's included.
        let written: Option<String> = store
            .lock()
            .query_row(
                "SELECT chat_id FROM versions WHERE project_id = ?1 AND number = ?2",
                params![project.id, one],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(written.as_deref(), Some(project.id.as_str()));
        assert_current_follows_active(&store, &project.id);
    }

    /// The rules of a chat's line: the versions it made and its start with the start's
    /// ancestors; going back anywhere else is refused, and the project's current version
    /// follows the active chat after every setter.
    #[test]
    fn a_chat_moves_only_along_its_own_line() {
        let (_tmp, data, store) = fixture();
        let project = store.create_project("Box 100").unwrap().id;
        let main = project.clone();
        let v1 = build(&store, &data, &project, &project, None);
        let v2 = build(&store, &data, &project, &project, Some(v1));
        let v3 = build(&store, &data, &project, &project, Some(v2));
        // A chat from version 2: active, at version 2, with Hotend's name.
        let side = store.chat_create(&project, v2, None).unwrap();
        assert_eq!(side.start_version, Some(v2));
        assert_eq!(side.current_version, Some(v2));
        assert_eq!(side.name, "From version 2");
        assert!(side.auto_name);
        assert_eq!(store.active_chat(&project).unwrap().id, side.id);
        assert_current_follows_active(&store, &project);
        let v4 = build(&store, &data, &project, &side.id, Some(v2));
        assert_eq!(store.version_chat(&project, v4).unwrap(), side.id);
        assert_current_follows_active(&store, &project);
        assert_eq!(store.chat_line(&project, &main).unwrap(), [v1, v2, v3]);
        assert_eq!(store.chat_line(&project, &side.id).unwrap(), [v1, v2, v4]);
        // A chat from version 4 of the side chat: its line goes back through the side chat.
        let deeper = store.chat_create(&project, v4, None).unwrap();
        let v5 = build(&store, &data, &project, &deeper.id, Some(v4));
        assert_eq!(
            store.chat_line(&project, &deeper.id).unwrap(),
            [v1, v2, v4, v5]
        );

        for (chat, number, allowed) in [
            (&main, v1, true),
            (&main, v3, true),
            (&main, v4, false),
            (&main, v5, false),
            (&side.id, v1, true),
            (&side.id, v2, true),
            (&side.id, v4, true),
            (&side.id, v3, false),
            (&side.id, v5, false),
            (&deeper.id, v4, true),
            (&deeper.id, v1, true),
            (&deeper.id, v3, false),
        ] {
            let result = store.set_chat_current_version(&project, chat, number);
            if allowed {
                let moved = result.unwrap();
                assert_eq!(moved.current_version, Some(number));
                assert_eq!(store.active_chat(&project).unwrap().id, *chat);
            } else {
                let error = result.unwrap_err();
                assert!(
                    matches!(error, StoreError::NotOnLine { version } if version == number),
                    "{chat} {number}: {error}"
                );
                assert_eq!(
                    error.to_string(),
                    format!(
                        "Version {number} is not on this chat's line. Start a new chat from \
                         version {number}."
                    )
                );
            }
            assert_current_follows_active(&store, &project);
        }
        // A version that does not exist is not found, before the line is asked.
        assert!(matches!(
            store.set_chat_current_version(&project, &main, 99),
            Err(StoreError::NotFound { .. })
        ));
        // A version is made in the chat it names, and its parent must be on that chat's
        // line: refused otherwise, with nothing stored and the staged folder left.
        store.chat_use(&project, &main).unwrap();
        for (chat, parent) in [(&main, v4), (&side.id, v3), (&deeper.id, v3)] {
            let staged = staged(&data, &format!("off-{chat}-{parent}"));
            let error = store
                .create_version(&data, &project, chat, &staged, new_version(Some(parent)))
                .unwrap_err();
            assert!(
                matches!(error, StoreError::NotOnLine { version } if version == parent),
                "{chat} {parent}: {error}"
            );
            assert!(staged.join("model.py").is_file());
        }
        assert_eq!(store.list_versions(&project).unwrap().len(), 5);
        assert_eq!(store.active_chat(&project).unwrap().id, main);
        // A build in the side chat while the first chat is active: the side chat's version,
        // and the side chat becomes the active one.
        let v6 = build(&store, &data, &project, &side.id, Some(v4));
        assert_eq!(store.version_chat(&project, v6).unwrap(), side.id);
        assert_eq!(store.active_chat(&project).unwrap().id, side.id);
        assert_eq!(
            store.chat(&project, &main).unwrap().current_version,
            Some(v3)
        );
        assert_current_follows_active(&store, &project);
        store.chat_use(&project, &main).unwrap();
        store.set_chat_current_version(&project, &main, v2).unwrap();
        assert_eq!(
            store.chat(&project, &main).unwrap().current_version,
            Some(v2)
        );
        assert_current_follows_active(&store, &project);
        // Using a chat restores its own current version.
        let used = store.chat_use(&project, &side.id).unwrap();
        assert_eq!(
            store.project(&project).unwrap().current_version,
            used.current_version
        );
        assert_current_follows_active(&store, &project);
    }

    /// Each chat has its own history and transcript; the project-level research row is the
    /// active chat's.
    #[test]
    fn each_chat_keeps_its_own_conversation() {
        let (_tmp, data, store) = fixture();
        let project = store.create_project("Box 100").unwrap().id;
        let v1 = build(&store, &data, &project, &project, None);
        store
            .set_chat_history(
                &project,
                &project,
                "anthropic",
                &[json!({"role": "user", "content": "main"})],
            )
            .unwrap();
        store
            .append_chat_transcript(&project, &project, "r-1", "user", "main")
            .unwrap();
        let side = store.chat_create(&project, v1, None).unwrap();
        // A new chat starts empty: nothing of the first chat is copied.
        assert_eq!(store.chat_history(&project, &side.id).unwrap(), None);
        assert!(
            store
                .chat_transcript(&project, &side.id)
                .unwrap()
                .is_empty()
        );
        store
            .set_chat_history(
                &project,
                &side.id,
                "openai",
                &[json!({"role": "user", "content": "side"})],
            )
            .unwrap();
        store
            .append_chat_transcript(&project, &side.id, "r-2", "user", "side")
            .unwrap();
        let (provider, history) = store.chat_history(&project, &project).unwrap().unwrap();
        assert_eq!(
            (provider.as_str(), history[0]["content"].as_str()),
            ("anthropic", Some("main"))
        );
        let texts = |chat: &str| -> Vec<String> {
            store
                .chat_transcript(&project, chat)
                .unwrap()
                .into_iter()
                .map(|entry| entry.text)
                .collect()
        };
        assert_eq!(texts(&project), ["main"]);
        assert_eq!(texts(&side.id), ["side"]);
        // The research hashes are per chat too.
        store
            .set_chat_research_hashes(&project, &project, Some("n-main"), Some("s-main"))
            .unwrap();
        assert_eq!(
            store.chat_research_hashes(&project, &side.id).unwrap(),
            (String::new(), String::new())
        );
        assert_eq!(store.research_row(&project).unwrap().notes_shown_hash, "");
        store.chat_use(&project, &project).unwrap();
        assert_eq!(
            store.research_row(&project).unwrap().notes_shown_hash,
            "n-main"
        );
    }

    /// Every call names the project and the chat together; a chat of another project, or a
    /// start version of another project, is not found.
    #[test]
    fn a_chat_or_version_of_another_project_is_not_found() {
        let (_tmp, data, store) = fixture();
        let one = store.create_project("Box 100").unwrap().id;
        let two = store.create_project("Box 200").unwrap().id;
        let v1 = build(&store, &data, &one, &one, None);
        let side = store.chat_create(&one, v1, None).unwrap();
        let not_found = |result: Result<_, StoreError>| {
            assert!(matches!(result, Err(StoreError::NotFound { .. })));
        };
        not_found(store.chat(&two, &side.id).map(|_| ()));
        not_found(store.chat(&two, &one).map(|_| ()));
        not_found(store.chat_use(&two, &side.id).map(|_| ()));
        not_found(store.chat_rename(&two, &side.id, "x").map(|_| ()));
        not_found(store.chat_archive(&two, &side.id, true).map(|_| ()));
        not_found(store.chat_line(&two, &side.id).map(|_| ()));
        not_found(store.chat_history(&two, &side.id).map(|_| ()));
        not_found(store.chat_transcript(&two, &side.id).map(|_| ()));
        not_found(store.set_chat_history(&two, &side.id, "anthropic", &[]));
        not_found(store.append_chat_transcript(&two, &side.id, "r", "user", "x"));
        not_found(
            store
                .set_chat_current_version(&two, &side.id, v1)
                .map(|_| ()),
        );
        // Version 1 belongs to the first project only.
        not_found(store.chat_create(&two, v1, None).map(|_| ()));
        not_found(store.chat_create(&one, 99, None).map(|_| ()));
        not_found(store.chats("no-such-project").map(|_| ()));
        assert_eq!(store.chats(&two).unwrap().len(), 1);
    }

    /// An archived chat is read only and never active; the last chat that is not archived
    /// stays; archiving the active chat makes the most recently changed other one active.
    #[test]
    fn an_archived_chat_is_read_only_and_never_active() {
        let (_tmp, data, store) = fixture();
        let project = store.create_project("Box 100").unwrap().id;
        let v1 = build(&store, &data, &project, &project, None);
        let v2 = build(&store, &data, &project, &project, Some(v1));
        let side = store.chat_create(&project, v1, None).unwrap();
        // The only other chat: archiving the first chat leaves the side chat active.
        let archived = store.chat_archive(&project, &project, true).unwrap();
        assert!(archived.archived);
        assert_eq!(store.active_chat(&project).unwrap().id, side.id);
        // The side chat is now the last one not archived.
        let error = store.chat_archive(&project, &side.id, true).unwrap_err();
        assert!(error.to_string().contains("last chat"), "{error}");
        // Read only: no write, no use; reading and a new chat from its version stay.
        for result in [
            store.set_chat_history(&project, &project, "anthropic", &[]),
            store.append_chat_transcript(&project, &project, "r", "user", "x"),
            store
                .set_chat_current_version(&project, &project, v1)
                .map(|_| ()),
            store.chat_use(&project, &project).map(|_| ()),
        ] {
            let error = result.unwrap_err();
            assert!(error.to_string().contains("archived"), "{error}");
        }
        assert_eq!(store.chat_line(&project, &project).unwrap(), [v1, v2]);
        store.chat_transcript(&project, &project).unwrap();
        let from_archived = store.chat_create(&project, v2, None).unwrap();
        assert_eq!(from_archived.start_version, Some(v2));
        // Archiving the active chat: the most recently changed chat not archived takes over.
        store
            .append_chat_transcript(&project, &side.id, "r-9", "user", "later")
            .unwrap();
        store.chat_use(&project, &from_archived.id).unwrap();
        store
            .chat_archive(&project, &from_archived.id, true)
            .unwrap();
        assert_eq!(store.active_chat(&project).unwrap().id, side.id);
        assert_current_follows_active(&store, &project);
        // Brought back: writable again, and not made active by that.
        let back = store.chat_archive(&project, &project, false).unwrap();
        assert!(!back.archived);
        assert_eq!(store.active_chat(&project).unwrap().id, side.id);
        store.chat_use(&project, &project).unwrap();
        assert_current_follows_active(&store, &project);
    }

    #[test]
    fn chat_names_are_one_clean_line_and_a_rename_ends_hotends_naming() {
        assert_eq!(
            chat_name("  lid\twith\n a  hinge ").unwrap(),
            "lid with a hinge"
        );
        assert_eq!(chat_name("a\u{200B}b").unwrap(), "a b");
        assert!(chat_name("").is_err());
        assert!(chat_name(" \n\t ").is_err());
        assert!(chat_name(&"x".repeat(MAX_CHAT_NAME + 1)).is_err());
        assert_eq!(
            chat_name(&"x".repeat(MAX_CHAT_NAME))
                .unwrap()
                .chars()
                .count(),
            MAX_CHAT_NAME
        );

        let (_tmp, data, store) = fixture();
        let project = store.create_project("Box 100").unwrap().id;
        let v1 = build(&store, &data, &project, &project, None);
        // The first chat keeps its name whatever is said in it.
        let first = store
            .chat_name_from_message(&project, &project, "a box 100 mm wide")
            .unwrap();
        assert_eq!(first.name, FIRST_CHAT_NAME);
        // A new chat is named from its first message, once.
        let side = store.chat_create(&project, v1, None).unwrap();
        let long = format!("make the lid\n{}", "a".repeat(100));
        let named = store
            .chat_name_from_message(&project, &side.id, &long)
            .unwrap();
        assert_eq!(named.name.chars().count(), 48);
        assert!(named.name.starts_with("make the lid a"));
        assert!(!named.auto_name);
        let again = store
            .chat_name_from_message(&project, &side.id, "something else")
            .unwrap();
        assert_eq!(again.name, named.name);
        // A message with nothing visible leaves Hotend's name in place.
        let other = store.chat_create(&project, v1, None).unwrap();
        let kept = store
            .chat_name_from_message(&project, &other.id, " \u{200B} ")
            .unwrap();
        assert_eq!(
            (kept.name.as_str(), kept.auto_name),
            ("From version 1", true)
        );
        // A rename by the maker ends Hotend's naming.
        let renamed = store
            .chat_rename(&project, &other.id, "  Hinge\ttry ")
            .unwrap();
        assert_eq!(
            (renamed.name.as_str(), renamed.auto_name),
            ("Hinge try", false)
        );
        let after = store
            .chat_name_from_message(&project, &other.id, "first words")
            .unwrap();
        assert_eq!(after.name, "Hinge try");
        assert!(store.chat_rename(&project, &other.id, "\n").is_err());
    }

    #[test]
    fn a_project_has_at_most_200_chats_archived_ones_counted() {
        let (_tmp, data, store) = fixture();
        let project = store.create_project("Box 100").unwrap().id;
        let v1 = build(&store, &data, &project, &project, None);
        for index in 1..MAX_CHATS {
            let chat = store.chat_create(&project, v1, None).unwrap();
            if index % 2 == 0 {
                store.chat_archive(&project, &chat.id, true).unwrap();
            }
        }
        assert_eq!(store.chats(&project).unwrap().len(), MAX_CHATS);
        let error = store.chat_create(&project, v1, None).unwrap_err();
        assert!(error.to_string().contains("at most 200 chats"), "{error}");
    }

    /// A review reads the maker's messages of the version's chat written before it, and of
    /// each earlier chat on the chain those written up to the version the next chat started
    /// from; never the assistant's lines, and nothing written later.
    #[test]
    fn a_review_reads_the_makers_messages_along_the_chain_of_chats() {
        let (_tmp, data, store) = fixture();
        let project = store.create_project("Box 100").unwrap().id;
        let tick = || std::thread::sleep(std::time::Duration::from_millis(3));
        let say = |chat: &str, role: &str, text: &str| {
            tick();
            store
                .append_chat_transcript(&project, chat, "r", role, text)
                .unwrap();
            tick();
        };
        say(&project, "user", "main before one");
        say(&project, "assistant", "assistant in main");
        let v1 = build(&store, &data, &project, &project, None);
        say(&project, "user", "main after one");
        let side = store.chat_create(&project, v1, None).unwrap();
        say(&side.id, "user", "side before two");
        let v2 = build(&store, &data, &project, &side.id, Some(v1));
        say(&side.id, "user", "side after two");
        let deeper = store.chat_create(&project, v2, None).unwrap();
        say(&deeper.id, "user", "deeper before three");
        say(&deeper.id, "assistant", "assistant in deeper");
        let v3 = build(&store, &data, &project, &deeper.id, Some(v2));
        say(&deeper.id, "user", "deeper after three");
        say(&project, "user", "main much later");
        let texts = |number: u32| -> Vec<String> {
            store
                .asked_entries(&project, number)
                .unwrap()
                .into_iter()
                .map(|line| line.text)
                .collect()
        };
        assert_eq!(
            texts(v3),
            ["main before one", "side before two", "deeper before three"]
        );
        assert_eq!(texts(v2), ["main before one", "side before two"]);
        assert_eq!(texts(v1), ["main before one"]);
        // A line written at the very time the next chat's start version was made counts.
        let at: i64 = store
            .lock()
            .query_row(
                "SELECT created_at_ms FROM versions WHERE project_id = ?1 AND number = ?2",
                params![project, v1],
                |row| row.get(0),
            )
            .unwrap();
        store
            .lock()
            .execute(
                "UPDATE transcript SET at_ms = ?2 WHERE text = ?1",
                params!["main after one", at],
            )
            .unwrap();
        assert_eq!(
            texts(v2),
            ["main before one", "main after one", "side before two"]
        );
        assert!(matches!(
            store.asked_entries(&project, 99),
            Err(StoreError::NotFound { .. })
        ));
    }

    /// A chat keeps its id, project and start, is never removed, and a project has one
    /// first chat.
    #[test]
    fn a_chat_keeps_its_start_and_is_never_removed() {
        let (_tmp, data, store) = fixture();
        let project = store.create_project("Box 100").unwrap().id;
        let v1 = build(&store, &data, &project, &project, None);
        let v2 = build(&store, &data, &project, &project, Some(v1));
        let side = store.chat_create(&project, v1, None).unwrap();
        let connection = store.lock();
        for (sql, refused) in [
            (
                format!(
                    "UPDATE chats SET start_version = {v2} WHERE id = '{}'",
                    side.id
                ),
                "a chat keeps its start",
            ),
            (
                format!("UPDATE chats SET id = 'other' WHERE id = '{}'", side.id),
                "a chat keeps its start",
            ),
            (
                format!(
                    "UPDATE chats SET project_id = 'other' WHERE id = '{}'",
                    side.id
                ),
                "a chat keeps its start",
            ),
            (
                format!("DELETE FROM chats WHERE id = '{}'", side.id),
                "a chat is never removed",
            ),
            (
                format!(
                    "INSERT INTO chats (id, project_id, name, created_at_ms, updated_at_ms) \
                     VALUES ('second-first', '{project}', 'x', 1, 1)"
                ),
                "UNIQUE",
            ),
        ] {
            let error = connection.execute(&sql, []).unwrap_err().to_string();
            assert!(error.contains(refused), "{sql}: {error}");
        }
    }
}
