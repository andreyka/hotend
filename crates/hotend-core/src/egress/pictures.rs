//! Pictures a person attached, at the egress: a run may carry only the ones the core put into
//! it.
//!
//! The core gives a run a [`PictureGrant`]: the SHA-256 of every kept file of every picture in
//! the project that could go out (each sent form and each preview, `known`) and of the forms
//! the core itself put into this run's messages (`granted`). Every request body is walked, and
//! every string in it that holds a JPEG or a PNG as base64 (bare, as the providers' image
//! blocks carry it, or in a `data:` address) is decoded and hashed. A kept picture that is not
//! granted refuses the request: so the agent can send no attachment the person did not send
//! with this message or that the core does not carry from the chat.
//!
//! This is a second line behind the rule that the agent process never holds a kept picture
//! the core did not give it, so the decoding is lenient where a provider's might be: ASCII
//! white space inside the base64 is dropped, missing padding is taken, and the URL-safe
//! alphabet is read as well as the standard one. Pictures the engine drew during the run and
//! any picture that is not kept pass as before.

use std::collections::BTreeSet;

use base64::Engine as _;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use serde_json::Value;

use crate::util::sha256_hex;

/// The pictures of a project and the ones a run may carry, by the SHA-256 of their bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PictureGrant {
    pub known: BTreeSet<String>,
    pub granted: BTreeSet<String>,
}

const LENIENT: GeneralPurposeConfig = GeneralPurposeConfig::new()
    .with_decode_padding_mode(DecodePaddingMode::Indifferent)
    .with_decode_allow_trailing_bits(true);
const STANDARD: GeneralPurpose = GeneralPurpose::new(&alphabet::STANDARD, LENIENT);
const URL_SAFE: GeneralPurpose = GeneralPurpose::new(&alphabet::URL_SAFE, LENIENT);

/// How base64 of a picture starts, in either alphabet: a JPEG's bytes FF D8 FF (24 bits, four
/// characters) and a PNG's signature 89 50 4E 47 0D 0A 1A 0A (the ten characters that hold
/// its first 60 bits alone).
const STARTS: [&str; 3] = ["/9j/", "_9j_", "iVBORw0KGg"];
const LONGEST_START: usize = 10;
const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF];
const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// The base64 of a `data:` address, if `text` is one that says its data is base64.
fn data_address(text: &str) -> Option<&str> {
    let rest = text
        .get(..5)
        .filter(|scheme| scheme.eq_ignore_ascii_case("data:"))
        .and_then(|_| text.get(5..))?;
    let (head, data) = rest.split_once(',')?;
    let head = head.trim_end().to_ascii_lowercase();
    head.ends_with(";base64").then_some(data)
}

/// The picture bytes a string of a request holds as base64, if it holds one.
fn picture_in(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let payload = data_address(text).unwrap_or(text);
    let start: String = payload
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .take(LONGEST_START)
        .collect();
    if !STARTS.iter().any(|known| start.starts_with(known)) {
        return None;
    }
    let compact: Vec<u8> = payload
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let engine = if compact.iter().any(|b| matches!(b, b'-' | b'_')) {
        &URL_SAFE
    } else {
        &STANDARD
    };
    let bytes = engine.decode(&compact).ok()?;
    (bytes.starts_with(JPEG) || bytes.starts_with(PNG)).then_some(bytes)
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
                if let Some(bytes) = picture_in(text) {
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
    use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE as URL, URL_SAFE_NO_PAD};
    use serde_json::json;

    fn grant(known: &[&[u8]], granted: &[&[u8]]) -> PictureGrant {
        PictureGrant {
            known: known.iter().map(|b| sha256_hex(b)).collect(),
            granted: granted.iter().map(|b| sha256_hex(b)).collect(),
        }
    }

    // 26 bytes each, so that the standard spelling ends in padding.
    const KEPT: &[u8] = b"\xFF\xD8\xFF\xE0invented kept picture!";
    const SENT: &[u8] = b"\xFF\xD8\xFF\xE0invented sent picture!";
    const OTHER: &[u8] = b"\xFF\xD8\xFF\xE0invented no-chat picture";
    const PREVIEW: &[u8] = b"\x89PNG\r\n\x1a\ninvented kept preview?>";
    const RENDER: &[u8] = b"\x89PNG\r\n\x1a\ninvented engine render";

    /// The picture as each provider's request carries one.
    fn bodies_of(b64: &str) -> Vec<Value> {
        let media = if b64.trim_start().starts_with("iVBOR") {
            "png"
        } else {
            "jpeg"
        };
        let url = format!("data:image/{media};base64,{b64}");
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

    fn bodies(bytes: &[u8]) -> Vec<Value> {
        bodies_of(&base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    /// Every spelling of the same bytes a lenient decoder reads.
    fn spellings(bytes: &[u8]) -> Vec<String> {
        let standard = base64::engine::general_purpose::STANDARD.encode(bytes);
        let wrapped: String = standard
            .as_bytes()
            .chunks(8)
            .map(|chunk| std::str::from_utf8(chunk).unwrap())
            .collect::<Vec<_>>()
            .join("\r\n");
        let spaced: String = standard.chars().flat_map(|c| [c, ' ']).collect();
        vec![
            format!("\n  {standard}"),
            wrapped,
            spaced,
            STANDARD_NO_PAD.encode(bytes),
            URL.encode(bytes),
            URL_SAFE_NO_PAD.encode(bytes),
            format!(" {}\t", URL_SAFE_NO_PAD.encode(bytes)),
        ]
    }

    #[test]
    fn a_kept_picture_goes_only_when_granted() {
        let grant = grant(&[KEPT, SENT, PREVIEW], &[SENT]);
        for body in bodies(KEPT).into_iter().chain(bodies(PREVIEW)) {
            assert!(check(&body, &grant).is_err(), "{body}");
        }
        for body in bodies(SENT)
            .into_iter()
            .chain(bodies(OTHER))
            .chain(bodies(RENDER))
        {
            assert_eq!(check(&body, &grant), Ok(()), "{body}");
        }
    }

    #[test]
    fn a_kept_picture_is_known_in_every_spelling() {
        let grant = grant(&[KEPT, SENT, PREVIEW], &[SENT]);
        assert!(
            base64::engine::general_purpose::STANDARD
                .encode(KEPT)
                .ends_with('=')
        );
        assert_ne!(
            URL.encode(KEPT),
            base64::engine::general_purpose::STANDARD.encode(KEPT)
        );
        for picture in [KEPT, PREVIEW] {
            for spelling in spellings(picture) {
                for body in bodies_of(&spelling) {
                    assert!(check(&body, &grant).is_err(), "{body}");
                }
            }
        }
        let address = format!("DATA:image/jpeg ;BASE64,{}", URL_SAFE_NO_PAD.encode(KEPT));
        assert!(check(&json!({"url": address}), &grant).is_err());
        for spelling in spellings(SENT) {
            for body in bodies_of(&spelling) {
                assert_eq!(check(&body, &grant), Ok(()), "{body}");
            }
        }
    }

    #[test]
    fn without_pictures_in_the_project_nothing_is_decoded() {
        for body in bodies(KEPT) {
            assert_eq!(check(&body, &PictureGrant::default()), Ok(()));
        }
        // Text that only starts like a picture is not one.
        let grant = grant(&[KEPT], &[]);
        for text in [
            "/9j/ not base64 !",
            "iVBORw0KGgo and words",
            "data:text/plain,/9j/",
        ] {
            assert_eq!(check(&json!({"text": text}), &grant), Ok(()), "{text}");
        }
    }
}
