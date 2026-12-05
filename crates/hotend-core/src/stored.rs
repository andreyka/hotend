//! Reading what an earlier run of Hotend stored, when a newer build wrote it.
//!
//! The rule (docs/PROTOCOL.md section 1, "Stored data across builds"): a new stored field has
//! a serde default that is its safe value; an older build reads what it knows and leaves the
//! rest out; a version made by a newer build may not rebuild in an older one.
//!
//! The types stay strict (`deny_unknown_fields`): input from the engine, the agent or a
//! caller is refused on an unknown field as before, and so is everything here except one
//! case. [`from_value`] and [`from_slice`] read stored data with the strict types first. Only
//! when that fails on an unknown field do they leave that one key out, at the path the error
//! names, and read again, at most [`MAX_LEFT_OUT`] times. Every other error (a wrong type, a
//! missing field, an unknown enumeration value, malformed JSON), an unknown field at a path
//! that cannot be followed, and too many unknown fields fail with the strict read's own
//! error, exactly as before. A read that left keys out says so in one line on standard error
//! ([`left_out_line`]), never to the assistant, the window or a reviewer.
//!
//! Used at four places only: the settings row, a version's stored `result.json`, a
//! preparation's `prepare.json` and the answers of a stored print report.

use serde::de::DeserializeOwned;
use serde_json::Value;
use serde_path_to_error::Segment;

/// The most unknown keys left out of one read; past it the read fails as a strict one.
pub(crate) const MAX_LEFT_OUT: usize = 64;
/// The most key paths the line names, and the most characters of each.
const NAMES_SHOWN: usize = 8;
const NAME_CHARS: usize = 60;

/// Reads stored `value` as `T`: strictly, or else leaving out the keys this build does not
/// know. `what` names the data in the log line ("the settings").
pub(crate) fn from_value<T: DeserializeOwned>(
    what: &str,
    value: Value,
) -> Result<T, serde_json::Error> {
    let strict = match T::deserialize(&value) {
        Ok(read) => return Ok(read),
        Err(error) => error,
    };
    if !is_unknown_field(&strict) {
        return Err(strict);
    }
    match leave_out_unknown(value) {
        Some((read, left_out)) => {
            eprintln!("{}", left_out_line(what, &left_out));
            Ok(read)
        }
        None => Err(strict),
    }
}

/// [`from_value`] for stored bytes. Bytes that are not JSON fail as before.
pub(crate) fn from_slice<T: DeserializeOwned>(
    what: &str,
    bytes: &[u8],
) -> Result<T, serde_json::Error> {
    let strict = match serde_json::from_slice::<T>(bytes) {
        Ok(read) => return Ok(read),
        Err(error) => error,
    };
    if !is_unknown_field(&strict) {
        return Err(strict);
    }
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return Err(strict);
    };
    match leave_out_unknown(value) {
        Some((read, left_out)) => {
            eprintln!("{}", left_out_line(what, &left_out));
            Ok(read)
        }
        None => Err(strict),
    }
}

fn is_unknown_field(error: &serde_json::Error) -> bool {
    error.is_data() && error.to_string().starts_with("unknown field `")
}

/// Reads `value` as `T`, leaving out one unknown key after another; with the paths of the
/// keys left out. `None` on any other error, at a path that cannot be followed, or past
/// [`MAX_LEFT_OUT`] keys.
fn leave_out_unknown<T: DeserializeOwned>(mut value: Value) -> Option<(T, Vec<String>)> {
    let mut left_out = Vec::new();
    loop {
        let error = match serde_path_to_error::deserialize::<_, T>(&value) {
            Ok(read) => return Some((read, left_out)),
            Err(error) => error,
        };
        if left_out.len() >= MAX_LEFT_OUT {
            return None;
        }
        let segments: Vec<&Segment> = error.path().iter().collect();
        if !remove_key(&mut value, &segments, &error.inner().to_string()) {
            return None;
        }
        left_out.push(error.path().to_string());
    }
}

/// Removes the key an unknown-field error names: the last segment of its path, which must
/// be that key, in the object the segments before it lead to. False when the error is not
/// about that key or the path cannot be followed (an enumeration, an untagged or flattened
/// shape, a key that is not a string): the read then stays strict.
fn remove_key(value: &mut Value, segments: &[&Segment], message: &str) -> bool {
    let Some((Segment::Map { key }, parents)) = segments.split_last() else {
        return false;
    };
    if !message.starts_with(&format!("unknown field `{key}`,")) {
        return false;
    }
    let mut at = value;
    for segment in parents {
        let next = match segment {
            Segment::Seq { index } => at.get_mut(*index),
            Segment::Map { key } => at.get_mut(key.as_str()),
            _ => None,
        };
        match next {
            Some(next) => at = next,
            None => return false,
        }
    }
    at.as_object_mut()
        .is_some_and(|object| object.remove(key).is_some())
}

/// The one line that says what a read left out. The key paths come from stored data and are
/// untrusted text: each is cut to [`NAME_CHARS`] characters, and every character that is not
/// visible ASCII becomes `?`, so the line is one line of visible characters.
pub(crate) fn left_out_line(what: &str, left_out: &[String]) -> String {
    let names: Vec<String> = left_out
        .iter()
        .take(NAMES_SHOWN)
        .map(|name| clean(name))
        .collect();
    let more = left_out.len().saturating_sub(NAMES_SHOWN);
    let more = if more > 0 {
        format!(", and {more} more")
    } else {
        String::new()
    };
    format!(
        "hotend: {what} held {} field(s) this build does not know, probably from a newer \
         build; read without them: {}{more}",
        left_out.len(),
        names.join(", ")
    )
}

fn clean(name: &str) -> String {
    let mut cleaned: String = name
        .chars()
        .take(NAME_CHARS)
        .map(|c| if c.is_ascii_graphic() { c } else { '?' })
        .collect();
    if name.chars().count() > NAME_CHARS {
        cleaned.push_str("...");
    }
    cleaned
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde::Deserialize;
    use serde_json::json;

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct Inner {
        size: f64,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct Outer {
        name: String,
        inner: Inner,
        #[serde(default)]
        items: Vec<Inner>,
    }

    fn outer() -> Value {
        json!({"name": "a", "inner": {"size": 1.0}, "items": [{"size": 2.0}]})
    }

    #[test]
    fn unknown_keys_are_left_out_at_every_level() {
        let mut value = outer();
        value["later"] = json!(1);
        value["inner"]["later"] = json!({"deep": [1, 2]});
        value["items"][0]["later"] = json!(null);
        let read: Outer = from_value("x", value.clone()).unwrap();
        assert_eq!(read, from_value::<Outer>("x", outer()).unwrap());
        let bytes = serde_json::to_vec(&value).unwrap();
        assert_eq!(from_slice::<Outer>("x", &bytes).unwrap(), read);
        let (_, left_out) = leave_out_unknown::<Outer>(value).unwrap();
        // In the order the read meets them: keys in name order, depth first.
        assert_eq!(left_out, ["inner.later", "items[0].later", "later"]);
    }

    #[test]
    fn every_other_error_fails_with_the_strict_error() {
        let strict = |value: &Value| serde_json::from_value::<Outer>(value.clone()).unwrap_err();
        let cases = [
            json!({"name": 5, "inner": {"size": 1.0}}), // a wrong type
            json!({"name": "a"}),                       // a missing field
            json!({"name": "a", "inner": {"size": "big"}}), // a wrong type, nested
            json!({"name": "a", "inner": {"size": 1.0}, "items": 3}), // not a list
        ];
        for value in cases {
            let error = from_value::<Outer>("x", value.clone()).unwrap_err();
            assert_eq!(error.to_string(), strict(&value).to_string());
        }
        // An unknown key beside another error: still the strict read's error.
        let both = json!({"name": 5, "inner": {"size": 1.0}, "later": 1});
        let error = from_value::<Outer>("x", both.clone()).unwrap_err();
        assert_eq!(error.to_string(), strict(&both).to_string());
        // Malformed JSON, with and without an unknown key before the break.
        for bytes in [
            &br#"{"name": "a", "inner": {"size": 1.0}, "later": "#[..],
            &br#"{"name": "a", "inner": {"size": 1.0"#[..],
        ] {
            let error = from_slice::<Outer>("x", bytes).unwrap_err();
            let plain = serde_json::from_slice::<Outer>(bytes).unwrap_err();
            assert_eq!(error.to_string(), plain.to_string());
        }
        // A renamed field given by its Rust name is an unknown key; leaving it out leaves the
        // real one missing, so the read fails with the strict error.
        let renamed = json!({"nom": "a", "inner": {"size": 1.0}});
        assert_eq!(
            from_value::<Outer>("x", renamed.clone())
                .unwrap_err()
                .to_string(),
            strict(&renamed).to_string()
        );
    }

    #[test]
    fn an_unknown_enumeration_value_fails() {
        #[derive(Debug, Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum Kind {
            One,
        }
        #[derive(Debug, Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct WithKind {
            kind: Kind,
        }
        let value = json!({"kind": "two", "later": 1});
        assert!(from_value::<WithKind>("x", value).is_err());
    }

    #[test]
    fn past_the_most_keys_the_read_fails() {
        let mut value = outer();
        for n in 0..MAX_LEFT_OUT {
            value[format!("k{n}")] = json!(n);
        }
        assert!(from_value::<Outer>("x", value.clone()).is_ok());
        value["one_more"] = json!(0);
        let error = from_value::<Outer>("x", value).unwrap_err();
        assert!(error.to_string().starts_with("unknown field `"));
    }

    #[test]
    fn the_line_is_one_line_of_visible_characters() {
        let hostile = [
            "a\nb".to_owned(),
            "\u{1b}[31mred".to_owned(),
            "\u{202e}gnp.exe".to_owned(),
            "x".repeat(200),
        ];
        let line = left_out_line("the settings", &hostile);
        assert!(
            line.chars().all(|c| c.is_ascii_graphic() || c == ' '),
            "{line}"
        );
        assert!(line.contains("a?b") && line.contains("?[31mred") && line.contains("?gnp.exe"));
        assert!(line.contains(&format!("{}...", "x".repeat(NAME_CHARS))));
        let many: Vec<String> = (0..20).map(|n| format!("k{n}")).collect();
        let line = left_out_line("the settings", &many);
        assert!(line.contains("k7, and 12 more") && !line.contains("k8"));
    }
}

/// Each of the four families, with an unknown key at the top, inside a nested object and
/// inside a list element (the settings have no list of objects).
#[cfg(test)]
mod family_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::engine::EngineResult;
    use crate::modeling::Preparation;
    use crate::settings::Settings;
    use crate::store::OutcomeAnswer;
    use serde_json::json;

    fn reads_with_keys_left_out<T>(plain: Value, with_later: Value)
    where
        T: DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        assert!(serde_json::from_value::<T>(with_later.clone()).is_err());
        let read: T = from_value("x", with_later.clone()).unwrap();
        assert_eq!(read, serde_json::from_value::<T>(plain).unwrap());
        let bytes = serde_json::to_vec(&with_later).unwrap();
        assert_eq!(from_slice::<T>("x", &bytes).unwrap(), read);
    }

    #[test]
    fn the_settings_row() {
        let plain = json!({"max_turns": 5, "research": {"searches_per_turn": 4}});
        let mut later = plain.clone();
        later["later"] = json!(true);
        later["research"]["later"] = json!({"a": 1});
        reads_with_keys_left_out::<Settings>(plain.clone(), later.clone());
        // A save after such a read writes the known fields only.
        let read: Settings = from_value("x", later).unwrap();
        let saved = serde_json::to_value(&read).unwrap();
        assert!(saved.get("later").is_none() && saved["research"].get("later").is_none());
        assert_eq!(serde_json::from_value::<Settings>(saved).unwrap(), read);
    }

    #[test]
    fn a_stored_result() {
        let check = json!({"id": "c", "status": "pass", "severity": "error", "message": "m",
                           "part": null, "data": {"anything": 1}});
        let plain = json!({"protocol": 0, "op": "build", "status": "ok",
                           "error": {"type": "k", "message": "m", "traceback": ""},
                           "checks": [check.clone(), check]});
        let mut later = plain.clone();
        later["later"] = json!(1);
        later["error"]["later"] = json!(1);
        later["checks"][1]["later"] = json!([1]);
        reads_with_keys_left_out::<EngineResult>(plain, later);
    }

    #[test]
    fn a_stored_preparation() {
        let check = json!({"id": "c", "status": "pass", "severity": "error", "message": "m",
                           "part": null, "data": {}});
        let plain = json!({"project_id": "p", "version": 1, "printer_id": "x",
                           "material_id": "m", "options": {"copies": {"a": 2}}, "status": "ok",
                           "orientations": [], "plates": [], "unplaced": [], "checks": [check],
                           "warnings": [], "created_at_ms": 1, "dir": "/d"});
        let mut later = plain.clone();
        later["later"] = json!(1);
        later["options"]["later"] = json!(1);
        later["checks"][0]["later"] = json!(1);
        reads_with_keys_left_out::<Preparation>(plain, later);
    }

    #[test]
    fn the_answers_of_a_stored_report() {
        let plain = json!([{"ref": "fit:a", "answer": "fits"},
                           {"ref": "use:b", "answer": "yes",
                            "printed": {"what": "w", "what_sha256": "0123456789abcdef",
                                        "state": "proven"}}]);
        let mut later = plain.clone();
        later[0]["later"] = json!(1);
        later[1]["printed"]["later"] = json!(1);
        reads_with_keys_left_out::<Vec<OutcomeAnswer>>(plain, later);
    }
}
