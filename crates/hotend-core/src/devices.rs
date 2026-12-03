//! The device folder: component files of devices a person owns, kept on this computer only
//! (`<data-dir>/devices/<id>.json`, docs/PROTOCOL.md section 4.7).
//!
//! The files are untrusted. The core reads and checks them before any job, and a job gets
//! only what passed, rewritten by the core as one JSON object (`devices.json` in the job
//! folder, `context.devices_path`): never the person's own bytes, and nothing that can
//! change between this check and the job's read. The sandbox gets no new path.
//!
//! Guarantees:
//! - At most [`MAX_FILES`] files, read in name order; the rest are named as left out. Each
//!   file is a regular file (a link, a folder or a FIFO is refused; it is opened without
//!   following a link or waiting on a FIFO, and what was opened is checked), at most
//!   [`MAX_FILE_BYTES`], read once; [`MAX_TOTAL_BYTES`] for the folder in all. A name is `<id>.json` with an id of
//!   `[a-z][a-z0-9_]{0,31}`; a name starting with `.` is not looked at.
//! - The checks of [`check`]: the key sets of the schema, `schema` 1, the id that is the
//!   file's name, finite numbers, the caps (features, keep-outs, points, sources, nesting),
//!   text of each field one line, at most so many characters, without a control or hidden
//!   character ([`crate::is_hidden_format`]), the source kinds and their keys, and the
//!   checks of an outline. A refusal names the field's path and the rule, never the file's
//!   text. `hotend_fit.components.check_device_file` checks the same in the same order and
//!   words; the bad files in `tests/fixtures/devices` pin both sides
//!   (`tests/fixtures/device_refusals.json`).
//! - An id a shipped component has is left out: shipped ids win.
//! - What the engine loader checks on top (defaults, sources named by a number, which
//!   provenance a kind of source may back) is reported by the engine, as for any component.
//! - The job file is never kept in a crash folder (`jobs.rs`).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use serde_json::{Map, Value};

use crate::doctor::{DoctorCheck, DoctorStatus};

/// The folder below the data directory.
pub const FOLDER: &str = "devices";
/// The name of the checked copy in a job folder.
pub const JOB_FILE: &str = "devices.json";
pub const MAX_FILES: usize = 32;
pub const MAX_FILE_BYTES: u64 = 256 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 2 * 1024 * 1024;
/// The ids of the components that ship with Hotend (`hotend_fit.components.SHIPPED`).
pub const SHIPPED: &[&str] = &["sample_phone"];
/// The most entries of the folder looked at, files or not.
const MAX_ENTRIES: usize = 4096;
/// The most names of left-out files a summary lists.
const SHOWN_LEFT_OUT: usize = 3;

const SCHEMA: u64 = 1;
const MAX_FEATURES: usize = 64;
const MAX_KEEP_OUTS: usize = 8;
const MAX_PROFILE_POINTS: usize = 9;
const MAX_ZONE_POINTS: usize = 16;
const MAX_SOURCES: usize = 16;
const MAX_DEPTH: usize = 8;
const TOP_KEYS: &[&str] = &[
    "schema", "id", "name", "kind", "units", "frame", "sources", "defaults", "envelope",
    "features", "rules",
];
const DATUM_KEYS: &[&str] = &[
    "value",
    "tolerance",
    "unit",
    "source",
    "provenance",
    "confidence",
    "note",
];
const DEFAULT_KEYS: &[&str] = &["source", "provenance", "confidence", "tolerance", "unit"];
const SOURCE_KEYS: &[&str] = &["title", "url", "kind", "retrieved", "note"];
const PERSON_SOURCE_KEYS: &[&str] = &["title", "kind", "retrieved", "instrument", "note"];
const FEATURE_KEYS: &[&str] = &[
    "id",
    "kind",
    "label",
    "face",
    "defaults",
    "body",
    "keep_out",
    "clear_zone",
    "no_edge",
    "data",
    "question",
    "note",
];
const PERSON_MEASURED: &str = "person_measured";
const SOURCE_KINDS: &[&str] = &["maker_stated", "maker_drawing_scaled", PERSON_MEASURED];
const PROVENANCES: &[&str] = &["measured", "standard", "calibrated", "guessed", "style"];
const CONFIDENCES: &[&str] = &["verified", "likely", "unverified"];
const UNITS: &[&str] = &["mm", "deg", "g"];
const FACES: &[&str] = &["+x", "-x", "+y", "-y", "+z", "-z"];
const SHAPES: &[&str] = &["box", "cylinder", "bar", "cone", "polygon"];
const ZONE_SHAPES: &[&str] = &["box", "bar", "cylinder", "polygon"];

/// The most characters of each text field.
fn text_cap(field: &str) -> usize {
    match field {
        "name" | "label" => 60,
        "kind" => 32,
        "frame" | "question" | "url" => 300,
        "note" => 400,
        "title" => 200,
        "instrument" => 80,
        _ => 0,
    }
}

/// (required, optional) keys of a shape besides `shape`.
fn shape_keys(kind: &str) -> (&'static [&'static str], &'static [&'static str]) {
    match kind {
        "box" => (&["center", "size"], &["radius", "flare"]),
        "cylinder" => (&["center", "diameter", "length"], &[]),
        "bar" => (&["center", "size", "end_profile"], &[]),
        "cone" => (&["center", "angle", "length"], &["diameter"]),
        _ => (&["center", "points"], &[]),
    }
}

/// A file of the folder that is not used, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    /// The file's name, made plain (one line, no hidden characters, bounded).
    pub file: String,
    pub reason: String,
}

/// What the device folder holds, checked.
#[derive(Debug, Clone, Default)]
pub struct DeviceFolder {
    /// The files that passed, by id.
    files: BTreeMap<String, Value>,
    /// The files that did not, in name order.
    pub left_out: Vec<LeftOut>,
}

impl DeviceFolder {
    /// The device folder of the data directory `root`; empty when there is none.
    pub fn of_data_dir(root: &Path) -> Self {
        Self::read(&root.join(FOLDER))
    }

    /// Reads and checks every file of `folder`.
    pub fn read(folder: &Path) -> Self {
        let mut found = Self::default();
        let metadata = match std::fs::symlink_metadata(folder) {
            Ok(metadata) => metadata,
            Err(_) => return found,
        };
        if !metadata.is_dir() {
            found.left_out.push(LeftOut {
                file: FOLDER.to_owned(),
                reason: "it is not a folder".to_owned(),
            });
            return found;
        }
        let Ok(entries) = std::fs::read_dir(folder) else {
            found.left_out.push(LeftOut {
                file: FOLDER.to_owned(),
                reason: "the folder cannot be read".to_owned(),
            });
            return found;
        };
        let mut names: Vec<std::ffi::OsString> = entries
            .take(MAX_ENTRIES)
            .filter_map(|entry| entry.ok().map(|entry| entry.file_name()))
            .filter(|name| !name.to_string_lossy().starts_with('.'))
            .collect();
        names.sort();
        let mut total = 0u64;
        let mut counted = 0usize;
        for name in names {
            let shown = crate::research::plain(&name.to_string_lossy(), 60);
            let mut leave = |reason: &str| {
                found.left_out.push(LeftOut {
                    file: shown.clone(),
                    reason: reason.to_owned(),
                });
            };
            let Some(id) = name
                .to_str()
                .and_then(|name| name.strip_suffix(".json"))
                .filter(|id| is_name(id))
                .map(str::to_owned)
            else {
                leave("the name is not <id>.json, with an id of a-z, 0-9 and _");
                continue;
            };
            counted += 1;
            if counted > MAX_FILES {
                leave(&format!("the folder has more than {MAX_FILES} files"));
                continue;
            }
            let path = folder.join(&name);
            let bytes = match read_file(&path) {
                Ok(bytes) => bytes,
                Err(reason) => {
                    leave(&reason);
                    continue;
                }
            };
            if total + bytes.len() as u64 > MAX_TOTAL_BYTES {
                leave(&format!(
                    "the folder's {} MB are used up",
                    MAX_TOTAL_BYTES / (1024 * 1024)
                ));
                continue;
            }
            total += bytes.len() as u64;
            if SHIPPED.contains(&id.as_str()) {
                leave("the id is already used by a shipped component");
                continue;
            }
            match parse(&bytes).and_then(|raw| check(&raw, &id).map(|()| raw)) {
                Ok(raw) => {
                    found.files.insert(id, raw);
                }
                Err(reason) => leave(&reason),
            }
        }
        found
    }

    /// The ids of the files that passed, in order.
    pub fn used(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }

    /// The checked copy for a job: one JSON object, id -> the file's data as the core read
    /// it, re-serialised. `None` when no file passed.
    pub fn job_bytes(&self) -> Option<Vec<u8>> {
        if self.files.is_empty() {
            return None;
        }
        serde_json::to_vec(&self.files).ok()
    }

    /// One line for the doctor report: "2 used, 1 left out (bad.json: <path>: <rule>)".
    pub fn summary(&self) -> String {
        if self.files.is_empty() && self.left_out.is_empty() {
            return "none: no device files in this computer's device folder".to_owned();
        }
        let mut text = format!("{} used", self.files.len());
        if !self.left_out.is_empty() {
            let shown: Vec<String> = self
                .left_out
                .iter()
                .take(SHOWN_LEFT_OUT)
                .map(|left| format!("{}: {}", left.file, left.reason))
                .collect();
            let more = self.left_out.len().saturating_sub(SHOWN_LEFT_OUT);
            text.push_str(&format!(
                ", {} left out ({}{})",
                self.left_out.len(),
                shown.join("; "),
                if more > 0 {
                    format!("; and {more} more")
                } else {
                    String::new()
                }
            ));
        }
        text
    }

    /// The doctor report's row for the folder.
    pub fn doctor_check(&self) -> DoctorCheck {
        let status = if self.left_out.is_empty() {
            DoctorStatus::Info
        } else {
            DoctorStatus::Warn
        };
        let check = DoctorCheck::new("devices", "devices", status, self.summary());
        if self.left_out.is_empty() {
            check
        } else {
            check.fix(
                "correct or remove the files named, in the devices folder of Hotend's data \
                 folder; docs/PROTOCOL.md section 4.7 has the format",
            )
        }
    }
}

/// The bytes of one file: a regular file, at most [`MAX_FILE_BYTES`], read once.
fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let file = open_regular(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "the file cannot be read".to_owned())?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(format!(
            "the file is larger than {} KB",
            MAX_FILE_BYTES / 1024
        ));
    }
    Ok(bytes)
}

/// Opens `path` for reading without following a link at its last component and without
/// waiting on a FIFO (as `crate::snapshot::open_regular` and `crate::import` open files),
/// and only when what was opened is a regular file.
fn open_regular(path: &Path) -> Result<std::fs::File, String> {
    let not_regular = || "it is not a regular file".to_owned();
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A link is refused by the open itself; a FIFO opens at once instead of waiting for
        // a writer, and is then refused below.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: open a link itself, which is then not a regular file.
        options.custom_flags(0x0020_0000);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        // A link the open refused, or a folder Windows does not open, is named as what it
        // is; the name is looked at, never followed.
        Err(_) => {
            return Err(match std::fs::symlink_metadata(path) {
                Ok(metadata) if !metadata.is_file() => not_regular(),
                _ => "the file cannot be read".to_owned(),
            });
        }
    };
    // What was opened, not what the name pointed to a moment ago.
    match file.metadata() {
        Ok(opened) if opened.is_file() && !opened.file_type().is_symlink() => Ok(file),
        _ => Err(not_regular()),
    }
}

/// The JSON of a device file: UTF-8, no NaN, Infinity or number too large for a float.
pub fn parse(bytes: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(bytes).map_err(|_| "file: the file is not valid JSON".to_owned())
}

/// Checks one device file whose name is `<expected_id>.json`. The error is "<path>: <rule>".
pub fn check(raw: &Value, expected_id: &str) -> Result<(), String> {
    Checker {
        largest: f64::INFINITY,
    }
    .run(raw, expected_id)
}

fn is_name(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && text.len() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn is_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(index, b)| {
            if index == 4 || index == 7 {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

fn depth(value: &Value) -> usize {
    match value {
        Value::Object(map) => 1 + map.values().map(depth).max().unwrap_or(0),
        Value::Array(items) => 1 + items.iter().map(depth).max().unwrap_or(0),
        _ => 0,
    }
}

fn sorted_keys(map: &Map<String, Value>) -> Vec<&String> {
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    keys
}

fn joined(names: &[&str]) -> String {
    let mut sorted = names.to_vec();
    sorted.sort_unstable();
    sorted.join(", ")
}

/// A number written as Python's `{:g}` writes the sizes of a component.
fn short(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        let text = format!("{value:.6}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

type Checked<T = ()> = Result<T, String>;

fn fail<T>(path: &str, rule: &str) -> Checked<T> {
    Err(format!("{path}: {rule}"))
}

struct Checker {
    largest: f64,
}

impl Checker {
    fn run(&mut self, raw: &Value, expected_id: &str) -> Checked {
        if depth(raw) > MAX_DEPTH {
            return fail(
                "file",
                &format!("the data is nested deeper than {MAX_DEPTH} levels"),
            );
        }
        let Some(top) = raw.as_object() else {
            return fail("file", "a device file is one JSON object");
        };
        if top.len() != TOP_KEYS.len() || !TOP_KEYS.iter().all(|key| top.contains_key(*key)) {
            return fail(
                "file",
                &format!("a device file has exactly the keys {}", joined(TOP_KEYS)),
            );
        }
        if top["schema"].as_u64() != Some(SCHEMA) {
            return fail("schema", &format!("must be {SCHEMA}"));
        }
        self.name(&top["id"], "id")?;
        if top["id"].as_str() != Some(expected_id) {
            return fail("id", "must be the file's name");
        }
        self.text(&top["name"], "name", "name", true)?;
        self.text(&top["kind"], "kind", "kind", true)?;
        self.text(&top["frame"], "frame", "frame", true)?;
        if top["units"].as_str() != Some("mm") {
            return fail("units", "must be mm");
        }
        if let Some(envelope) = top["envelope"].as_object() {
            let values: Option<Vec<f64>> = ["width", "height", "depth"]
                .iter()
                .map(|key| match envelope.get(*key)? {
                    Value::Object(object) => object.get("value")?.as_f64(),
                    other => other.as_f64(),
                })
                .collect();
            if let Some(values) = values {
                self.largest = values.into_iter().fold(f64::MIN, f64::max);
            }
        }
        self.sources(&top["sources"])?;
        self.defaults(&top["defaults"], "defaults")?;
        self.envelope(&top["envelope"])?;
        self.features(&top["features"])?;
        self.names_to_numbers(&top["rules"], "rules")
    }

    fn name(&self, value: &Value, path: &str) -> Checked {
        match value.as_str() {
            Some(text) if is_name(text) => Ok(()),
            _ => fail(
                path,
                "must be a name: a lower-case letter, then up to 31 lower-case letters, \
                 digits or _",
            ),
        }
    }

    fn text(&self, value: &Value, field: &str, path: &str, required: bool) -> Checked {
        let Some(text) = value.as_str() else {
            return fail(path, "must be text");
        };
        let cap = text_cap(field);
        if text.chars().count() > cap {
            return fail(path, &format!("the text is longer than {cap} characters"));
        }
        for c in text.chars() {
            if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
                return fail(path, "the text has a line break or a control character");
            }
            if crate::is_hidden_format(c) {
                return fail(path, "the text has a hidden character");
            }
        }
        if required && text.trim().is_empty() {
            return fail(path, "the text is empty");
        }
        Ok(())
    }

    fn keys<'a>(
        &self,
        value: &'a Value,
        path: &str,
        allowed: Option<&[&str]>,
        required: &[&str],
    ) -> Checked<&'a Map<String, Value>> {
        let Some(map) = value.as_object() else {
            return fail(path, "must be an object");
        };
        if let Some(allowed) = allowed
            && !map.keys().all(|key| allowed.contains(&key.as_str()))
        {
            return fail(path, "has a key it may not have");
        }
        let mut missing: Vec<&str> = required
            .iter()
            .copied()
            .filter(|key| !map.contains_key(*key))
            .collect();
        missing.sort_unstable();
        if !missing.is_empty() {
            return fail(path, &format!("needs {}", missing.join(", ")));
        }
        Ok(map)
    }

    fn sources(&self, value: &Value) -> Checked {
        let map = match value.as_object() {
            Some(map) if !map.is_empty() => map,
            _ => return fail("sources", "must be an object with at least one source"),
        };
        if map.len() > MAX_SOURCES {
            return fail("sources", &format!("at most {MAX_SOURCES} sources"));
        }
        for key in sorted_keys(map) {
            self.name(&Value::String(key.clone()), "sources.<key>")?;
            let path = format!("sources.{key}");
            let Some(source) = map[key].as_object() else {
                return fail(&path, "must be an object");
            };
            let kind = source.get("kind").and_then(Value::as_str);
            let Some(kind) = kind.filter(|kind| SOURCE_KINDS.contains(kind)) else {
                return fail(
                    &format!("{path}.kind"),
                    &format!("must be one of {}", SOURCE_KINDS.join(", ")),
                );
            };
            let person = kind == PERSON_MEASURED;
            let wanted = if person {
                PERSON_SOURCE_KEYS
            } else {
                SOURCE_KEYS
            };
            if source.len() != wanted.len() || !wanted.iter().all(|key| source.contains_key(*key)) {
                let lead = if person {
                    "a number you measured has exactly the keys ".to_owned()
                } else {
                    format!("a source of kind {kind} has exactly the keys ")
                };
                return fail(&path, &format!("{lead}{}", joined(wanted)));
            }
            self.text(&source["title"], "title", &format!("{path}.title"), true)?;
            self.text(&source["note"], "note", &format!("{path}.note"), false)?;
            if !source["retrieved"].as_str().is_some_and(is_date) {
                return fail(
                    &format!("{path}.retrieved"),
                    "must be a date written YYYY-MM-DD",
                );
            }
            if person {
                self.text(
                    &source["instrument"],
                    "instrument",
                    &format!("{path}.instrument"),
                    true,
                )?;
            } else {
                self.text(&source["url"], "url", &format!("{path}.url"), true)?;
                if !source["url"]
                    .as_str()
                    .is_some_and(|url| url.starts_with("https://"))
                {
                    return fail(&format!("{path}.url"), "must start with https://");
                }
            }
        }
        Ok(())
    }

    fn defaults(&self, value: &Value, path: &str) -> Checked {
        let map = self.keys(value, path, Some(DEFAULT_KEYS), &[])?;
        for key in sorted_keys(map) {
            self.setting(key, &map[key], &format!("{path}.{key}"))?;
        }
        Ok(())
    }

    /// One key a number object or the defaults may give besides the value.
    fn setting(&self, key: &str, value: &Value, path: &str) -> Checked {
        let among = |names: &[&str]| value.as_str().is_some_and(|text| names.contains(&text));
        match key {
            "source" => self.name(value, path),
            "provenance" if !among(PROVENANCES) => {
                fail(path, &format!("must be one of {}", PROVENANCES.join(", ")))
            }
            "confidence" if !among(CONFIDENCES) => {
                fail(path, &format!("must be one of {}", CONFIDENCES.join(", ")))
            }
            "unit" if !among(UNITS) => fail(path, &format!("must be one of {}", UNITS.join(", "))),
            "tolerance" if !value.as_f64().is_some_and(|v| v >= 0.0) => {
                fail(path, "must be a number, zero or more")
            }
            "note" => self.text(value, "note", path, false),
            _ => Ok(()),
        }
    }

    /// A number: bare, a pair, a list of points, or an object with its value. Returns the
    /// value.
    fn number<'a>(&self, value: &'a Value, path: &str, most: usize) -> Checked<&'a Value> {
        let mut path = path.to_owned();
        let mut value = value;
        if value.is_object() {
            let map = self.keys(value, &path, Some(DATUM_KEYS), &["value"])?;
            for key in sorted_keys(map) {
                if key != "value" {
                    self.setting(key, &map[key], &format!("{path}.{key}"))?;
                }
            }
            path = format!("{path}.value");
            value = &map["value"];
        }
        if value.is_number() {
            return Ok(value);
        }
        if let Some(items) = value.as_array() {
            if items.len() == 2 && items.iter().all(Value::is_number) {
                return Ok(value);
            }
            if !items.is_empty() && items.iter().all(Value::is_array) {
                if !(2..=most).contains(&items.len()) {
                    return fail(&path, &format!("a list of 2 to {most} points"));
                }
                for (index, point) in items.iter().enumerate() {
                    let good = point
                        .as_array()
                        .is_some_and(|p| p.len() == 2 && p.iter().all(Value::is_number));
                    if !good {
                        return fail(&format!("{path}.{index}"), "a point is two finite numbers");
                    }
                }
                return Ok(value);
            }
        }
        fail(
            &path,
            "must be a finite number, a pair of them or a list of points",
        )
    }

    fn envelope(&self, value: &Value) -> Checked {
        let map = self.keys(value, "envelope", None, &["width", "height", "depth"])?;
        for key in sorted_keys(map) {
            self.name(&Value::String(key.clone()), "envelope.<key>")?;
            self.number(&map[key], &format!("envelope.{key}"), MAX_PROFILE_POINTS)?;
        }
        Ok(())
    }

    fn names_to_numbers(&self, value: &Value, path: &str) -> Checked {
        let Some(map) = value.as_object() else {
            return fail(path, "must be an object");
        };
        for key in sorted_keys(map) {
            self.name(&Value::String(key.clone()), &format!("{path}.<key>"))?;
            self.number(&map[key], &format!("{path}.{key}"), MAX_PROFILE_POINTS)?;
        }
        Ok(())
    }

    fn features(&self, value: &Value) -> Checked {
        let Some(features) = value.as_array() else {
            return fail("features", "must be a list");
        };
        if features.len() > MAX_FEATURES {
            return fail("features", &format!("at most {MAX_FEATURES} features"));
        }
        for (index, feature) in features.iter().enumerate() {
            let path = format!("features.{index}");
            let map = self.keys(
                feature,
                &path,
                Some(FEATURE_KEYS),
                &["id", "kind", "label", "face"],
            )?;
            self.name(&map["id"], &format!("{path}.id"))?;
            self.text(&map["kind"], "kind", &format!("{path}.kind"), true)?;
            self.text(&map["label"], "label", &format!("{path}.label"), true)?;
            if !map["face"]
                .as_str()
                .is_some_and(|face| FACES.contains(&face))
            {
                return fail(
                    &format!("{path}.face"),
                    &format!("must be one of {}", FACES.join(", ")),
                );
            }
            for key in ["question", "note"] {
                if let Some(text) = map.get(key) {
                    self.text(text, key, &format!("{path}.{key}"), false)?;
                }
            }
            if let Some(defaults) = map.get("defaults") {
                self.defaults(defaults, &format!("{path}.defaults"))?;
            }
            if let Some(body) = map.get("body") {
                self.shape(body, &format!("{path}.body"), false)?;
            }
            if let Some(keep_out) = map.get("keep_out") {
                let Some(shapes) = keep_out.as_array().filter(|s| s.len() <= MAX_KEEP_OUTS) else {
                    return fail(
                        &format!("{path}.keep_out"),
                        &format!("a list of at most {MAX_KEEP_OUTS} shapes"),
                    );
                };
                for (number, shape) in shapes.iter().enumerate() {
                    self.shape(shape, &format!("{path}.keep_out.{number}"), false)?;
                }
            }
            for key in ["clear_zone", "no_edge"] {
                if let Some(zone) = map.get(key) {
                    self.shape(zone, &format!("{path}.{key}"), true)?;
                }
            }
            if let Some(data) = map.get("data") {
                self.names_to_numbers(data, &format!("{path}.data"))?;
            }
        }
        Ok(())
    }

    fn shape(&self, value: &Value, path: &str, zone: bool) -> Checked {
        let kinds: Vec<&str> = if zone {
            ZONE_SHAPES.to_vec()
        } else {
            SHAPES.iter().copied().filter(|k| *k != "polygon").collect()
        };
        let kind = value
            .as_object()
            .and_then(|map| map.get("shape"))
            .and_then(Value::as_str)
            .filter(|kind| kinds.contains(kind));
        let Some(kind) = kind else {
            return fail(
                &format!("{path}.shape"),
                &format!("must be one of {}", kinds.join(", ")),
            );
        };
        let (required, optional) = shape_keys(kind);
        let mut allowed: Vec<&str> = required.iter().chain(optional).copied().collect();
        allowed.push("shape");
        let map = self.keys(value, path, Some(&allowed), required)?;
        for key in sorted_keys(map) {
            let item = &map[key];
            let here = format!("{path}.{key}");
            match key.as_str() {
                "shape" => {}
                "center" | "size" => {
                    let Some(items) = item.as_array().filter(|items| items.len() == 3) else {
                        return fail(&here, "three numbers are needed");
                    };
                    for (index, part) in items.iter().enumerate() {
                        if part.is_null() && key == "size" {
                            continue;
                        }
                        let axis = ["x", "y", "z"][index];
                        self.number(part, &format!("{here}.{axis}"), MAX_PROFILE_POINTS)?;
                    }
                }
                "length" if item.is_null() => {}
                "points" => {
                    let points = self.number(item, &here, MAX_ZONE_POINTS)?;
                    let pairs: Option<Vec<(f64, f64)>> = points.as_array().and_then(|items| {
                        items
                            .iter()
                            .map(|point| {
                                let point = point.as_array()?;
                                Some((point.first()?.as_f64()?, point.get(1)?.as_f64()?))
                            })
                            .collect()
                    });
                    let Some(pairs) = pairs.filter(|pairs| !pairs.is_empty()) else {
                        return fail(&here, &format!("a list of 3 to {MAX_ZONE_POINTS} points"));
                    };
                    self.outline(&pairs, &here)?;
                    if pairs.len() < 3 || signed_area(&pairs).abs() < 1e-6 {
                        return fail(&here, "an outline of at least 3 points, with an area");
                    }
                }
                _ => {
                    self.number(item, &here, MAX_PROFILE_POINTS)?;
                }
            }
        }
        Ok(())
    }

    /// `hotend_fit.components._check_outline`: two equal points in a row, an outline that
    /// crosses itself, a point farther from the centre than the component is large.
    fn outline(&self, points: &[(f64, f64)], path: &str) -> Checked {
        let count = points.len();
        for index in 0..count {
            if count > 1 && points[index] == points[(index + 1) % count] {
                return fail(path, "two points in a row of the outline are the same");
            }
        }
        if count >= 3 {
            let edges: Vec<((f64, f64), (f64, f64))> = (0..count)
                .map(|i| (points[i], points[(i + 1) % count]))
                .collect();
            for i in 0..edges.len() {
                for j in i + 1..edges.len() {
                    if j == i + 1 || (i == 0 && j == edges.len() - 1) {
                        continue;
                    }
                    if segments_meet(edges[i].0, edges[i].1, edges[j].0, edges[j].1) {
                        return fail(path, "the outline crosses itself");
                    }
                }
            }
        }
        for (x, y) in points {
            if x.hypot(*y) > self.largest {
                return fail(
                    path,
                    &format!(
                        "a point of the outline is farther from the centre than the \
                         component's largest size ({} mm)",
                        short(self.largest)
                    ),
                );
            }
        }
        Ok(())
    }
}

fn signed_area(points: &[(f64, f64)]) -> f64 {
    let count = points.len();
    0.5 * (0..count)
        .map(|i| {
            let (x0, y0) = points[i];
            let (x1, y1) = points[(i + 1) % count];
            x0 * y1 - x1 * y0
        })
        .sum::<f64>()
}

/// Whether the segments ab and cd share a point (touching counts), as the Python loader
/// computes it.
fn segments_meet(a: (f64, f64), b: (f64, f64), c: (f64, f64), d: (f64, f64)) -> bool {
    let turn = |p: (f64, f64), q: (f64, f64), r: (f64, f64)| {
        (q.0 - p.0) * (r.1 - p.1) - (q.1 - p.1) * (r.0 - p.0)
    };
    let within = |p: (f64, f64), q: (f64, f64), r: (f64, f64)| {
        p.0.min(q.0) <= r.0 && r.0 <= p.0.max(q.0) && p.1.min(q.1) <= r.1 && r.1 <= p.1.max(q.1)
    };
    let (d1, d2, d3, d4) = (turn(c, d, a), turn(c, d, b), turn(a, b, c), turn(a, b, d));
    if (d1 > 0.0) != (d2 > 0.0)
        && d1 != 0.0
        && d2 != 0.0
        && (d3 > 0.0) != (d4 > 0.0)
        && d3 != 0.0
        && d4 != 0.0
    {
        return true;
    }
    [(d1, c, d, a), (d2, c, d, b), (d3, a, b, c), (d4, a, b, d)]
        .into_iter()
        .any(|(value, p, q, r)| value == 0.0 && within(p, q, r))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use serde_json::json;

    /// A synthetic device that passes: an 80 x 130 x 10 box with a flat area on its back.
    fn good(id: &str) -> Value {
        json!({
            "schema": 1, "id": id, "name": "Box device (synthetic)", "kind": "box",
            "units": "mm", "frame": "Origin at the centre of the back, +z to the front.",
            "sources": {
                "maker": {"title": "Synthetic maker page", "url": "https://example.com/box",
                          "kind": "maker_stated", "retrieved": "2026-01-01", "note": ""},
                "measured": {"title": "Synthetic reading", "kind": "person_measured",
                             "retrieved": "2026-01-02", "instrument": "Caliper", "note": ""}
            },
            "defaults": {"source": "maker", "provenance": "standard",
                         "confidence": "verified", "tolerance": 0.1},
            "envelope": {"width": 80.0, "height": 130.0, "depth": 10.0},
            "features": [{
                "id": "flat", "kind": "area", "label": "Flat area", "face": "-z",
                "body": {"shape": "box", "center": [0.0, 0.0, 0.0], "size": [20.0, 20.0, 0.0]},
                "no_edge": {"shape": "polygon", "center": [0.0, 0.0, 0.0],
                            "points": [[-10.0, -10.0], [10.0, -10.0], [10.0, 10.0], [-10.0, 10.0]]}
            }],
            "rules": {"max_back": {"value": 2.0, "source": "measured", "provenance": "measured"}}
        })
    }

    fn write(folder: &Path, name: &str, value: &Value) {
        std::fs::write(folder.join(name), serde_json::to_vec(value).unwrap()).unwrap();
    }

    fn refusal(change: impl FnOnce(&mut Value)) -> String {
        let mut raw = good("box");
        change(&mut raw);
        check(&raw, "box").unwrap_err()
    }

    fn fixtures() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
    }

    #[test]
    fn a_good_file_passes_and_the_job_gets_it_rewritten() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join(FOLDER);
        std::fs::create_dir(&folder).unwrap();
        // Spaces and key order of the person's file are not what the job gets.
        let text = format!(
            "  {}\n",
            serde_json::to_string_pretty(&good("box")).unwrap()
        );
        std::fs::write(folder.join("box.json"), text.as_bytes()).unwrap();
        let found = DeviceFolder::of_data_dir(tmp.path());
        assert_eq!(found.used(), ["box"]);
        assert!(found.left_out.is_empty());
        let bytes = found.job_bytes().unwrap();
        assert_ne!(bytes, text.as_bytes());
        let back: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back, json!({"box": good("box")}));
        assert_eq!(found.summary(), "1 used");
        assert_eq!(found.doctor_check().status, DoctorStatus::Info);
    }

    #[test]
    fn no_folder_means_no_device_files_and_no_job_file() {
        let tmp = tempfile::tempdir().unwrap();
        let found = DeviceFolder::of_data_dir(tmp.path());
        assert!(found.used().is_empty() && found.left_out.is_empty());
        assert!(found.job_bytes().is_none());
        assert_eq!(
            found.summary(),
            "none: no device files in this computer's device folder"
        );
    }

    #[test]
    fn the_files_of_the_folder_are_capped_in_count_size_and_kind() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join(FOLDER);
        std::fs::create_dir(&folder).unwrap();
        for index in 0..33 {
            let id = format!("box_{index:02}");
            write(&folder, &format!("{id}.json"), &good(&id));
        }
        let found = DeviceFolder::read(&folder);
        assert_eq!(found.used().len(), MAX_FILES);
        assert_eq!(
            found.left_out,
            [LeftOut {
                file: "box_32.json".to_owned(),
                reason: "the folder has more than 32 files".to_owned()
            }]
        );

        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join(FOLDER);
        std::fs::create_dir(&folder).unwrap();
        // 257 KB: a valid file padded with spaces.
        let mut big = serde_json::to_vec(&good("big")).unwrap();
        big.resize(257 * 1024, b' ');
        std::fs::write(folder.join("big.json"), &big).unwrap();
        write(&folder, "Not An Id.json", &good("box"));
        write(&folder, "box.txt", &good("box"));
        std::fs::create_dir(folder.join("dir.json")).unwrap();
        write(&folder, "sample_phone.json", &good("sample_phone"));
        std::fs::write(folder.join(".hidden.json"), b"{").unwrap();
        #[cfg(unix)]
        {
            write(tmp.path(), "outside.json", &good("linked"));
            std::os::unix::fs::symlink(tmp.path().join("outside.json"), folder.join("linked.json"))
                .unwrap();
        }
        let found = DeviceFolder::read(&folder);
        assert!(found.used().is_empty());
        let reasons: BTreeMap<&str, &str> = found
            .left_out
            .iter()
            .map(|left| (left.file.as_str(), left.reason.as_str()))
            .collect();
        assert_eq!(reasons["big.json"], "the file is larger than 256 KB");
        let bad_name = "the name is not <id>.json, with an id of a-z, 0-9 and _";
        assert_eq!(reasons["Not An Id.json"], bad_name);
        assert_eq!(reasons["box.txt"], bad_name);
        assert_eq!(reasons["dir.json"], "it is not a regular file");
        assert_eq!(
            reasons["sample_phone.json"],
            "the id is already used by a shipped component"
        );
        assert!(!reasons.contains_key(".hidden.json"));
        #[cfg(unix)]
        assert_eq!(reasons["linked.json"], "it is not a regular file");
        assert_eq!(found.doctor_check().status, DoctorStatus::Warn);
        assert!(
            found.summary().starts_with("0 used, "),
            "{}",
            found.summary()
        );
        assert!(found.summary().contains("; and "), "{}", found.summary());
    }

    /// A FIFO named like a device file is refused at once: it is opened without waiting for
    /// a writer, and what was opened is no regular file. Read in a thread, so an open that
    /// waited would show as a hang here, not block the test.
    #[cfg(unix)]
    #[test]
    fn a_fifo_named_like_a_device_file_is_refused_without_a_hang() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join(FOLDER);
        std::fs::create_dir(&folder).unwrap();
        write(&folder, "box.json", &good("box"));
        let fifo = std::ffi::CString::new(folder.join("pipe.json").to_str().unwrap()).unwrap();
        // SAFETY: a valid C string; mkfifo only creates the node.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let (done, finished) = std::sync::mpsc::channel();
        let (whole, single) = (folder.clone(), folder.join("pipe.json"));
        std::thread::spawn(move || {
            let found = DeviceFolder::read(&whole);
            let alone = read_file(&single);
            let _ = done.send((found, alone));
        });
        let (found, alone) = finished
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("reading a FIFO named like a device file hung");
        assert_eq!(found.used(), ["box"]);
        assert_eq!(
            found.left_out,
            [LeftOut {
                file: "pipe.json".to_owned(),
                reason: "it is not a regular file".to_owned()
            }]
        );
        assert_eq!(alone.unwrap_err(), "it is not a regular file");
    }

    #[test]
    fn the_folder_is_capped_in_total_size() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join(FOLDER);
        std::fs::create_dir(&folder).unwrap();
        for index in 0..9 {
            let id = format!("box_{index}");
            let mut bytes = serde_json::to_vec(&good(&id)).unwrap();
            bytes.resize(250 * 1024, b' ');
            std::fs::write(folder.join(format!("{id}.json")), &bytes).unwrap();
        }
        let found = DeviceFolder::read(&folder);
        assert_eq!(found.used().len(), 8);
        assert_eq!(found.left_out[0].file, "box_8.json");
        assert_eq!(found.left_out[0].reason, "the folder's 2 MB are used up");
    }

    #[test]
    fn a_shipped_id_wins_over_a_device_file() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join(FOLDER);
        std::fs::create_dir(&folder).unwrap();
        write(&folder, "sample_phone.json", &good("sample_phone"));
        write(&folder, "box.json", &good("box"));
        let found = DeviceFolder::read(&folder);
        assert_eq!(found.used(), ["box"]);
        assert_eq!(found.left_out[0].file, "sample_phone.json");
        let job: Value = serde_json::from_slice(&found.job_bytes().unwrap()).unwrap();
        assert!(job.get("sample_phone").is_none());
    }

    #[test]
    fn the_shipped_ids_are_the_engines() {
        let source = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../python/hotend_fit/components/__init__.py"),
        )
        .unwrap();
        let wanted = format!(
            "SHIPPED = ({})",
            SHIPPED
                .iter()
                .map(|id| format!("\"{id}\","))
                .collect::<String>()
        );
        assert!(source.contains(&wanted), "{wanted}");
    }

    #[test]
    fn each_rule_is_refused_with_its_path_and_never_with_the_files_text() {
        let secret = "WORDS_OF_THE_FILE";
        type Change<'a> = Box<dyn FnOnce(&mut Value) + 'a>;
        let cases: Vec<(Change<'_>, &str)> = vec![
            (
                Box::new(|r| {
                    r["features"][0]["label"] = json!(format!("{secret}\u{202E}"));
                }),
                "features.0.label: the text has a hidden character",
            ),
            (
                Box::new(|r| {
                    r["features"][0]["label"] = json!(format!("{secret}\u{200B}"));
                }),
                "features.0.label: the text has a hidden character",
            ),
            (
                Box::new(|r| {
                    r["features"][0]["label"] = json!(format!("{secret}\u{E0041}"));
                }),
                "features.0.label: the text has a hidden character",
            ),
            (
                Box::new(|r| {
                    r["features"][0]["label"] = json!(format!("{secret}\nignore"));
                }),
                "features.0.label: the text has a line break or a control character",
            ),
            (
                Box::new(|r| r["name"] = json!(format!("{secret}{}", "n".repeat(44)))),
                "name: the text is longer than 60 characters",
            ),
            (
                Box::new(|r| r["features"][0]["colour"] = json!(secret)),
                "features.0: has a key it may not have",
            ),
            (
                Box::new(|r| r["rules"]["deep"] = json!([[[[[[[1.0, 2.0]]]]]]])),
                "file: the data is nested deeper than 8 levels",
            ),
            (
                Box::new(|r| {
                    r["sources"]["measured"]["url"] = json!("https://example.com");
                }),
                "sources.measured: a number you measured has exactly the keys instrument, \
                 kind, note, retrieved, title",
            ),
            (
                Box::new(|r| {
                    r["sources"]["measured"]
                        .as_object_mut()
                        .unwrap()
                        .remove("instrument");
                }),
                "sources.measured: a number you measured has exactly the keys instrument, \
                 kind, note, retrieved, title",
            ),
            (
                Box::new(|r| r["sources"]["maker"]["url"] = json!("http://example.com")),
                "sources.maker.url: must start with https://",
            ),
            (
                Box::new(|r| {
                    r["features"][0]["no_edge"]["points"] =
                        json!([[-10.0, -10.0], [10.0, -10.0], [10.0, -10.0], [-10.0, 10.0]]);
                }),
                "features.0.no_edge.points: two points in a row of the outline are the same",
            ),
            (
                Box::new(|r| {
                    r["features"][0]["no_edge"]["points"] =
                        json!([[-10.0, -10.0], [10.0, 10.0], [10.0, -10.0], [-10.0, 10.0]]);
                }),
                "features.0.no_edge.points: the outline crosses itself",
            ),
            (
                Box::new(|r| {
                    r["features"][0]["no_edge"]["points"] =
                        json!([[-10.0, -10.0], [131.0, -10.0], [-10.0, 10.0]]);
                }),
                "features.0.no_edge.points: a point of the outline is farther from the centre \
                 than the component's largest size (130 mm)",
            ),
            (
                Box::new(|r| {
                    r["features"][0]["clear_zone"] = json!({"shape": "polygon",
                        "center": [0.0, 0.0, 0.0],
                        "points": [[0.0, 0.0], [5.0, 5.0], [10.0, 10.0]]});
                }),
                "features.0.clear_zone.points: an outline of at least 3 points, with an area",
            ),
        ];
        for (change, wanted) in cases {
            let got = refusal(change);
            assert_eq!(got, wanted);
            assert!(!got.contains(secret), "{got}");
        }
        // A number that is not finite is not JSON: refused before any check.
        let text = serde_json::to_string(&good("box"))
            .unwrap()
            .replace("80.0", "NaN");
        assert_eq!(
            parse(text.as_bytes()).unwrap_err(),
            "file: the file is not valid JSON"
        );
    }

    /// Every bad file of the shared folder is refused, with the words the Python loader
    /// uses for it (python/tests/fit/test_fit_devices.py reads the same files).
    #[test]
    fn every_shared_bad_file_is_refused_with_its_expected_reason() {
        let expected: Value = serde_json::from_str(
            &std::fs::read_to_string(fixtures().join("device_refusals.json")).unwrap(),
        )
        .unwrap();
        let expected = expected["refusals"].as_object().unwrap();
        let found = DeviceFolder::read(&fixtures().join("devices"));
        assert!(found.used().is_empty(), "{:?}", found.used());
        let got: BTreeMap<String, String> = found
            .left_out
            .iter()
            .map(|left| (left.file.clone(), left.reason.clone()))
            .collect();
        let wanted: BTreeMap<String, String> = expected
            .iter()
            .map(|(file, reason)| (file.clone(), reason.as_str().unwrap().to_owned()))
            .collect();
        assert_eq!(got, wanted);
    }
}
