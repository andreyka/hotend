//! The dry run: the plan's settings held against the installed slicer's profiles without
//! slicing: the real slice's own decision ([`keymap::decide`] over [`keymap::check_asked`]),
//! run in process on installed values read once by the sandboxed profile reader.
//!
//! Guarantees:
//! - The settings asked are the real slice's, made by the same function
//!   ([`crate::slicer::profile_items`]): the preset's overrides and the plate, then the plan's.
//! - The installed values come only from the profile reader, the very program and sandbox a
//!   real slice uses, run with the stock items only (the preset's overrides and the plate) and
//!   asked to report them. No slicer is started. Nothing here parses a vendor file.
//! - They are kept in memory only, keyed by the profile folder and the three profiles (the
//!   plate is a setting put on top, so one reading serves every plate), together with the size
//!   and time of every file the reader read: an entry any of whose files changed is stale and
//!   not used.
//! - Installed values are never logged, returned or shown: an answer names only keys.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use hotend_settings::model::PlateType;
use serde_json::Value as Json;

use crate::flatten::FileStamp;
use crate::keymap::{self, Asked, Decided, Keymap, Role};
use crate::system::{BedType, ProfileItems, Selection};

/// What the profiles of one key are: the folder and the three profiles. The plate is not part
/// of it: the values are read before anything is put on top, and the plate is one of the
/// settings put on top, so one reading serves every plate.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheKey {
    pub folder: PathBuf,
    pub machine: String,
    pub process: String,
    pub filament: String,
}

/// The installed values of one key, with the files they were read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub(crate) vendor_dir: PathBuf,
    pub(crate) files: Vec<FileStamp>,
    pub(crate) values: BTreeMap<(Role, String), Option<Json>>,
}

impl Snapshot {
    /// Whether every file the values were read from still has its size and time.
    pub fn fresh(&self) -> bool {
        !self.files.is_empty()
            && self.files.iter().all(|stamp| {
                FileStamp::of(&self.vendor_dir.join(&stamp.path), stamp.path.clone()).as_ref()
                    == Some(stamp)
            })
    }

    /// The installed value of `key` in `role`; `None` when the profile lacks it (or the key
    /// was not reported, which the reader does for every keymap key of the role).
    pub fn value(&self, role: Role, key: &str) -> Option<Json> {
        self.values.get(&(role, key.to_owned())).cloned().flatten()
    }
}

/// The installed values read so far, in memory only.
#[derive(Debug, Default)]
pub struct InstalledCache {
    entries: Mutex<HashMap<CacheKey, Arc<Snapshot>>>,
}

impl InstalledCache {
    /// The fresh snapshot of `key`; a stale one is dropped.
    pub fn get(&self, key: &CacheKey) -> Option<Arc<Snapshot>> {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        match entries.get(key) {
            Some(snapshot) if snapshot.fresh() => Some(Arc::clone(snapshot)),
            Some(_) => {
                entries.remove(key);
                None
            }
            None => None,
        }
    }

    pub fn put(&self, key: CacheKey, snapshot: Snapshot) {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        entries.insert(key, Arc::new(snapshot));
    }
}

/// The answer of a dry run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsOutcome {
    /// Checked: the keys refused as never measured, each once, in the order asked; and every
    /// refusal as (code, key), in order.
    Checked {
        unmeasured: Vec<String>,
        refused: Vec<(&'static str, String)>,
    },
    /// No fresh installed values for these profiles yet.
    NotRead,
}

/// The settings a real slice asks of the process and the slot-1 filament profile, in the
/// order the profile reader checks them.
pub fn asked(items: &ProfileItems) -> Vec<Asked> {
    let of = |role: Role, list: &[crate::flatten::SettingItem]| {
        list.iter()
            .map(|item| Asked {
                role,
                key: item.key.clone(),
                op: item.op,
                text: item.text.clone(),
                absent: item.absent,
            })
            .collect::<Vec<_>>()
    };
    let mut out = of(Role::Process, &items.process);
    out.extend(of(Role::Filament, &items.filament));
    out
}

/// The plate the profile reader reads from the asked settings: the one `curr_bed_type`
/// text, as a plate of the table; `None` when there is not exactly one or it is unknown.
pub fn asked_plate(asked: &[Asked], beds: &[BedType]) -> Option<PlateType> {
    let mut named = asked.iter().filter(|item| item.key == "curr_bed_type");
    let text = &named.next()?.text;
    if named.next().is_some() {
        return None;
    }
    let bed = beds.iter().find(|bed| bed.slicer_value == *text)?;
    PlateType::from_token(&bed.id)
}

/// The dry run of `items` on `snapshot`.
pub fn decide_on(
    keymap: &Keymap,
    items: &ProfileItems,
    beds: &[BedType],
    snapshot: &Snapshot,
) -> Decided {
    let asked = asked(items);
    let plates: Vec<&str> = beds.iter().map(|bed| bed.slicer_value.as_str()).collect();
    let plate = asked_plate(&asked, beds);
    keymap::decide(keymap, &asked, plate, &plates, &|role, key| {
        snapshot.value(role, key)
    })
}

/// The outcome of a decision, keys only.
pub fn outcome(decided: &Decided) -> SettingsOutcome {
    SettingsOutcome::Checked {
        unmeasured: decided.unmeasured(),
        refused: decided
            .refusals()
            .into_iter()
            .map(|error| (error.code, error.key.clone()))
            .collect(),
    }
}

/// Hotend's words for the setting a refused slicer key carries and the plan's value for it,
/// as a slicing error names it ("outer wall speed limit of 100 mm/s"): the plan field's plain
/// name, then its value. A key no row of the keymap holds (never one the dry run asks) is
/// named by its words only.
pub fn setting_words(
    keymap: &Keymap,
    key: &str,
    settings: &hotend_settings::PrintSettings,
) -> String {
    let Some(row) = keymap.row_by_key(key) else {
        return key.replace('_', " ");
    };
    let value = settings.get(row.field);
    if value.is_unset() {
        return row.field.plain_name().to_owned();
    }
    format!(
        "{} of {}",
        row.field.plain_name(),
        keymap::shown_value(row.field, &value).replace('_', " ")
    )
}

/// The cache key of a selection.
pub fn cache_key(folder: &std::path::Path, selection: &Selection) -> CacheKey {
    CacheKey {
        folder: folder.to_path_buf(),
        machine: selection.machine.clone(),
        process: selection.process.clone(),
        filament: selection.filaments.first().cloned().unwrap_or_default(),
    }
}

/// The snapshot a reader run reported (see [`crate::system::Prepared`]).
pub fn snapshot_of(prepared: &crate::system::Prepared) -> Snapshot {
    Snapshot::from_report(
        prepared.vendor_dir.clone(),
        &prepared.installed,
        prepared.files.clone(),
    )
}

impl Snapshot {
    /// The snapshot of the reader's report: the installed values by role and key, and the
    /// files read below `vendor_dir`.
    pub fn from_report(
        vendor_dir: PathBuf,
        installed: &[(Role, crate::flatten::InstalledReport)],
        files: Vec<FileStamp>,
    ) -> Self {
        Self {
            vendor_dir,
            files,
            values: installed
                .iter()
                .map(|(role, entry)| {
                    (
                        (*role, entry.key.clone()),
                        entry.value.as_ref().map(crate::flatten::Installed::to_json),
                    )
                })
                .collect(),
        }
    }
}
