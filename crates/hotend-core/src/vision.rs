//! Whether the chosen model takes pictures, and which form: decided before anything is sent,
//! from what each provider documents, and for a local Ollama model from the local server.
//!
//! - Anthropic: every Claude model takes pictures; the fine form (2,576 pixels on the long
//!   edge) goes only to Claude 4.7 and later, the models its documentation gives the larger
//!   size for (<https://platform.claude.com/docs/en/build-with-claude/vision>).
//! - OpenAI: GPT-4o, GPT-4.1 and every GPT family numbered 5 or later, and the o-series
//!   reasoning models (o1, o3, o4-mini and later numbers)
//!   (<https://developers.openai.com/api/docs/guides/images-vision>); not o1-mini, o1-preview
//!   or o3-mini.
//! - Google: Gemini models (<https://aistudio.google.com/docs/image-understanding>), not the
//!   embedding models.
//! - OpenRouter: a model named `anthropic/…`, `openai/…` or `google/…` as its maker's model.
//! - Ollama: the local server's own answer for the model (`/api/show`, its `capabilities`
//!   include `vision`).
//!
//! A model not named here is taken not to see pictures: nothing goes to it. The fine form
//! goes only straight to Anthropic.

use std::time::Duration;

use serde_json::{Value, json};

use crate::egress::ProviderKind;

/// What the chosen model is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sight {
    /// It takes pictures; `fine` when it is documented to take the fine form.
    Pictures { fine: bool },
    /// It takes none, with the sentence that says why.
    Blind(String),
}

/// How long the local Ollama server is given to answer.
const OLLAMA_WAIT: Duration = Duration::from_secs(3);

/// Whether `model` of `kind` takes pictures. Only Ollama is asked over the network, on this
/// computer.
pub async fn sight(kind: ProviderKind, model: &str) -> Sight {
    match kind {
        ProviderKind::Ollama => {
            ollama_sight(&format!("{}/api/show", kind.rule().origin), model).await
        }
        _ => documented(kind, model),
    }
}

fn blind(kind: ProviderKind, model: &str) -> Sight {
    Sight::Blind(format!(
        "Hotend does not know {} at {} to take pictures, so nothing was sent: choose a model \
         that takes pictures, or remove the pictures.",
        crate::research::plain(model, 60),
        crate::review::provider_name(kind)
    ))
}

/// The documented answer for every provider but Ollama.
pub fn documented(kind: ProviderKind, model: &str) -> Sight {
    let sees = match kind {
        ProviderKind::Anthropic => claude(model).map(|version| version >= (4, 7)),
        ProviderKind::Openai => openai(model).then_some(false),
        ProviderKind::Google => gemini(model).then_some(false),
        ProviderKind::Openrouter => model.split_once('/').and_then(|(maker, name)| {
            let sees = match maker {
                "anthropic" => claude(name).is_some(),
                "openai" => openai(name),
                "google" => gemini(name),
                _ => false,
            };
            sees.then_some(false)
        }),
        ProviderKind::Ollama => None,
    };
    match sees {
        Some(fine) => Sight::Pictures { fine },
        None => blind(kind, model),
    }
}

/// The version of a Claude model, by either naming (`claude-opus-4-7`, `claude-3-5-sonnet-…`).
fn claude(model: &str) -> Option<(u32, u32)> {
    let rest = model.strip_prefix("claude-")?;
    let mut numbers = rest
        .split(['-', '.', '@'])
        .filter(|part| !part.is_empty())
        .skip_while(|part| part.parse::<u32>().is_err())
        .map_while(|part| part.parse::<u32>().ok())
        // A date suffix is not part of the version.
        .filter(|number| *number < 1000);
    let major = numbers.next()?;
    Some((major, numbers.next().unwrap_or(0)))
}

/// The number a name starts with, and what follows it.
fn leading_number(text: &str) -> Option<(u32, &str)> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let number = text.get(..digits)?.parse().ok()?;
    Some((number, &text[digits..]))
}

fn openai(model: &str) -> bool {
    let model = model.strip_prefix("chatgpt-").map_or(model, |rest| rest);
    if ["o1-mini", "o1-preview", "o3-mini"]
        .iter()
        .any(|name| model.starts_with(name))
    {
        return false;
    }
    if ["gpt-4o", "4o", "gpt-4.1"]
        .iter()
        .any(|name| model.starts_with(name))
    {
        return true;
    }
    // A GPT family numbered 5 or later: `gpt-5`, `gpt-5.1-mini`, `gpt-6`.
    if let Some((major, rest)) = model.strip_prefix("gpt-").and_then(leading_number) {
        return major >= 5 && (rest.is_empty() || rest.starts_with(['.', '-']));
    }
    // An o-series reasoning model: `o1`, `o3-pro`, `o4-mini`, `o5`.
    if let Some((major, rest)) = model.strip_prefix('o').and_then(leading_number) {
        return major >= 1 && (rest.is_empty() || rest.starts_with('-'));
    }
    false
}

fn gemini(model: &str) -> bool {
    model.starts_with("gemini-") && !model.contains("embedding")
}

/// Asks the local Ollama server whether `model` takes pictures.
pub(crate) async fn ollama_sight(address: &str, model: &str) -> Sight {
    let cannot = || {
        Sight::Blind(format!(
            "Hotend could not ask Ollama on this computer whether {} takes pictures, so \
             nothing was sent: start Ollama, or remove the pictures.",
            crate::research::plain(model, 60)
        ))
    };
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .timeout(OLLAMA_WAIT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
    else {
        return cannot();
    };
    let Ok(response) = client
        .post(address)
        .header("content-type", "application/json")
        .body(json!({"model": model}).to_string())
        .send()
        .await
    else {
        return cannot();
    };
    if !response.status().is_success() {
        return cannot();
    }
    // The answer of a local server is still read under a cap.
    let Ok(body) = response.bytes().await else {
        return cannot();
    };
    if body.len() > 4 * 1024 * 1024 {
        return cannot();
    }
    let Ok(answer) = serde_json::from_slice::<Value>(&body) else {
        return cannot();
    };
    let sees = answer["capabilities"]
        .as_array()
        .is_some_and(|all| all.iter().any(|c| c.as_str() == Some("vision")));
    if sees {
        Sight::Pictures { fine: false }
    } else {
        blind(ProviderKind::Ollama, model)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn documented_models_take_pictures_and_only_recent_claude_the_fine_form() {
        let fine = Sight::Pictures { fine: true };
        let normal = Sight::Pictures { fine: false };
        for (kind, model, expected) in [
            (ProviderKind::Anthropic, "claude-opus-5-5", &fine),
            (ProviderKind::Anthropic, "claude-opus-4-7", &fine),
            (
                ProviderKind::Anthropic,
                "claude-sonnet-4-5-20250929",
                &normal,
            ),
            (ProviderKind::Anthropic, "claude-opus-4-6", &normal),
            (
                ProviderKind::Anthropic,
                "claude-3-5-sonnet-20241022",
                &normal,
            ),
            (ProviderKind::Anthropic, "claude-fable-5-2", &fine),
            (ProviderKind::Openai, "gpt-4o-mini", &normal),
            (ProviderKind::Openai, "gpt-5.1", &normal),
            (ProviderKind::Openai, "o4-mini", &normal),
            (ProviderKind::Openai, "gpt-6", &normal),
            (ProviderKind::Openai, "gpt-5.2-mini", &normal),
            (ProviderKind::Openai, "o3-pro", &normal),
            (ProviderKind::Openai, "o5", &normal),
            (ProviderKind::Openai, "chatgpt-4o-latest", &normal),
            (ProviderKind::Google, "gemini-2.5-pro", &normal),
            (
                ProviderKind::Openrouter,
                "anthropic/claude-opus-5-5",
                &normal,
            ),
            (ProviderKind::Openrouter, "google/gemini-2.5-flash", &normal),
        ] {
            assert_eq!(&documented(kind, model), expected, "{model}");
        }
        for (kind, model) in [
            (ProviderKind::Anthropic, "test-model"),
            (ProviderKind::Openai, "o3-mini"),
            (ProviderKind::Openai, "o1-mini-2024"),
            (ProviderKind::Openai, "gpt-3.5-turbo"),
            (ProviderKind::Openai, "gpt-4-turbo"),
            (ProviderKind::Openai, "o1-preview"),
            (ProviderKind::Openai, "gpt-image-1"),
            (ProviderKind::Openai, "omni-moderation-latest"),
            (ProviderKind::Openai, "gpt-50x"),
            (ProviderKind::Google, "gemini-embedding-001"),
            (ProviderKind::Openrouter, "meta-llama/llama-3-70b"),
            (ProviderKind::Openrouter, "claude-opus-5-5"),
            (ProviderKind::Ollama, "llava"),
        ] {
            assert!(
                matches!(documented(kind, model), Sight::Blind(ref s) if s.contains("nothing was sent")),
                "{model}"
            );
        }
    }

    /// A local server that answers one request with `body`.
    async fn answering(body: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/api/show", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = vec![0u8; 4096];
            let _ = socket.read(&mut buffer).await;
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
                 connection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
        });
        address
    }

    #[tokio::test]
    async fn ollama_says_for_itself() {
        let seeing = answering(r#"{"capabilities": ["completion", "vision"]}"#).await;
        assert_eq!(
            ollama_sight(&seeing, "llava").await,
            Sight::Pictures { fine: false }
        );
        let blind = answering(r#"{"capabilities": ["completion"]}"#).await;
        assert!(matches!(
            ollama_sight(&blind, "llama3").await,
            Sight::Blind(_)
        ));
        // No server: nothing is sent.
        let gone = {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            format!("http://{}/api/show", listener.local_addr().unwrap())
        };
        assert!(matches!(
            ollama_sight(&gone, "llava").await,
            Sight::Blind(ref s) if s.contains("could not ask Ollama")
        ));
    }
}
