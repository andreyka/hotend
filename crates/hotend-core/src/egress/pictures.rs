//! Pictures a person attached, at the egress: a run may carry only the ones the core put into
//! it.
//!
//! The core gives a run a [`PictureGrant`]: the SHA-256 of every sent form of every picture
//! kept in the project (`known`) and of the forms the core itself put into this run's
//! messages (`granted`). Every request body is walked, and every string in it that holds a
//! JPEG as base64 (bare, as the providers' image blocks carry it, or in a `data:` address) is
//! decoded and hashed. A picture of the project that is not granted refuses the request: so
//! the agent can send no attachment the person did not send with this message or that the
//! core does not carry from the chat. Pictures the engine drew during the run (PNG) and any
//! JPEG that is not a kept attachment pass as before.

use std::collections::BTreeSet;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::Value;

use crate::util::sha256_hex;

/// The pictures of a project and the ones a run may carry, by the SHA-256 of their bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PictureGrant {
    pub known: BTreeSet<String>,
    pub granted: BTreeSet<String>,
}

/// How base64 of a JPEG starts: the bytes FF D8 FF.
const JPEG_BASE64: &str = "/9j/";

/// The JPEG bytes a string of a request holds as base64, if it holds one.
fn jpeg_in(text: &str) -> Option<Vec<u8>> {
    let payload = match text.strip_prefix("data:") {
        Some(rest) => rest.split_once(";base64,")?.1,
        None => text,
    };
    if !payload.starts_with(JPEG_BASE64) {
        return None;
    }
    BASE64.decode(payload.as_bytes()).ok()
}

/// `Err` with the reason when `body` carries a picture of the project that the grant does not
/// name.
pub(crate) fn check(body: &Value, grant: &PictureGrant) -> Result<(), String> {
    if grant.known.is_empty() {
        return Ok(());
    }
    let mut stack = vec![body];
    while let Some(value) = stack.pop() {
        match value {
            Value::String(text) => {
                if let Some(bytes) = jpeg_in(text) {
                    let hash = sha256_hex(&bytes);
                    if grant.known.contains(&hash) && !grant.granted.contains(&hash) {
                        return Err(
                            "the request carries a picture attached in this project that this \
                             message does not send"
                                .to_owned(),
                        );
                    }
                }
            }
            Value::Array(items) => stack.extend(items),
            Value::Object(fields) => stack.extend(fields.values()),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    fn grant(known: &[&[u8]], granted: &[&[u8]]) -> PictureGrant {
        PictureGrant {
            known: known.iter().map(|b| sha256_hex(b)).collect(),
            granted: granted.iter().map(|b| sha256_hex(b)).collect(),
        }
    }

    const KEPT: &[u8] = b"\xFF\xD8\xFF\xE0invented kept picture";
    const SENT: &[u8] = b"\xFF\xD8\xFF\xE0invented sent picture";
    const OTHER: &[u8] = b"\xFF\xD8\xFF\xE0invented picture of no chat";

    /// The picture as each provider's request carries one.
    fn bodies(bytes: &[u8]) -> Vec<Value> {
        let b64 = BASE64.encode(bytes);
        let url = format!("data:image/jpeg;base64,{b64}");
        vec![
            json!({"messages": [{"role": "user", "content": [
                {"type": "text", "text": "look"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg",
                                              "data": b64}}]}]}),
            json!({"messages": [{"role": "user", "content": [
                {"type": "image_url", "image_url": {"url": url}}]}]}),
            json!({"input": [{"role": "user", "content": [
                {"type": "input_image", "image_url": url}]}]}),
            json!({"contents": [{"parts": [{"inlineData": {"mimeType": "image/jpeg",
                                                            "data": b64}}]}]}),
            json!({"messages": [{"role": "user", "content": "look", "images": [b64]}]}),
        ]
    }

    #[test]
    fn a_kept_picture_goes_only_when_granted() {
        let grant = grant(&[KEPT, SENT], &[SENT]);
        for body in bodies(KEPT) {
            assert!(check(&body, &grant).is_err(), "{body}");
        }
        for body in bodies(SENT).into_iter().chain(bodies(OTHER)) {
            assert_eq!(check(&body, &grant), Ok(()), "{body}");
        }
    }

    #[test]
    fn without_pictures_in_the_project_nothing_is_decoded() {
        for body in bodies(KEPT) {
            assert_eq!(check(&body, &PictureGrant::default()), Ok(()));
        }
        // Text that only starts like a JPEG is not one.
        let grant = grant(&[KEPT], &[]);
        assert_eq!(check(&json!({"text": "/9j/ not base64 !"}), &grant), Ok(()));
    }
}
