//! Isolated, opt-in Harbor transport. The regular app has no endpoint setting.
use super::{Core, CoreConfig, CoreError, DataDir, Egress, EgressError, ProviderKind, open_store};
use crate::{Effort, MemorySecretStore, SecretBackend};
use std::{path::PathBuf, sync::Arc};

pub(crate) struct Meter(pub Option<Effort>);

impl Meter {
    // Egress has already validated the method, origin, model, action and query.
    // Preserve only the approved path and query behind a fixed provider prefix.
    pub(crate) fn endpoint(
        &self,
        provider: ProviderKind,
        original: &reqwest::Url,
    ) -> Result<reqwest::Url, EgressError> {
        let prefix = match provider {
            ProviderKind::Openai if original.path() == "/v1/responses" => "openai",
            ProviderKind::Google if original.path().starts_with("/v1beta/models/") => "gemini",
            _ => return Err(EgressError::Invalid("unsupported metered route")),
        };
        let mut meter = reqwest::Url::parse("http://meter:8080/")
            .map_err(|_| EgressError::Invalid("invalid meter endpoint"))?;
        meter.set_path(&format!("/{prefix}{}", original.path()));
        meter.set_query(original.query());
        Ok(meter)
    }

    pub(crate) fn prepare(
        &self,
        provider: ProviderKind,
        path: &str,
        body: Vec<u8>,
    ) -> Result<Vec<u8>, EgressError> {
        if provider == ProviderKind::Google && path.starts_with("/v1beta/models/") {
            if self.0.is_some() {
                return Err(EgressError::Invalid(
                    "Gemini uses Hotend's default thinking settings",
                ));
            }
            return Ok(body);
        }
        if provider != ProviderKind::Openai || path != "/v1/responses" {
            return Err(EgressError::Invalid(
                "expected a metered OpenAI Responses request",
            ));
        }
        let Some(effort) = self.0 else {
            return Ok(body);
        };
        let invalid = || EgressError::Invalid("invalid Responses body");
        let mut value: serde_json::Value = serde_json::from_slice(&body).map_err(|_| invalid())?;
        let reasoning = value
            .as_object_mut()
            .ok_or_else(invalid)?
            .entry("reasoning")
            .or_insert_with(|| serde_json::json!({}));
        reasoning
            .as_object_mut()
            .ok_or_else(invalid)?
            .insert("effort".into(), effort.as_str().into());
        serde_json::to_vec(&value).map_err(|_| invalid())
    }
}

impl Core {
    /// A fresh case with its own credential, metered designer and default review settings.
    /// Never open the user's settings or keychain for a benchmark.
    pub async fn open_benchcad(
        dir: PathBuf,
        keys: Arc<MemorySecretStore>,
        effort: Option<Effort>,
    ) -> Result<Self, CoreError> {
        let config = CoreConfig {
            data_dir: Some(dir),
            secrets: SecretBackend::Custom(keys),
            review_cycle: true,
            jobs: crate::JobConfig::long_lived(),
            ..CoreConfig::default()
        };
        let secrets = config.secrets.store();
        let data = DataDir::resolve(config.data_dir.as_deref())?;
        let store = Arc::new(open_store(&data)?);
        let mut egress = Egress::new(secrets.clone(), store.clone(), config.egress.clone())?;
        egress.meter = Some(Meter(effort));
        Self::assemble(config, data, store, secrets, Arc::new(egress)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn google_preserves_the_stream_and_native_thinking_settings()
    -> Result<(), Box<dyn std::error::Error>> {
        let api = ProviderKind::Google;
        let source = reqwest::Url::parse(
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-4-neon:streamGenerateContent?alt=sse",
        )?;
        let body =
            br#"{"generationConfig":{"thinkingConfig":{"thinkingLevel":"medium"}}}"#.to_vec();
        assert_eq!(
            Meter(None).endpoint(api, &source)?.as_str(),
            "http://meter:8080/gemini/v1beta/models/gemini-4-neon:streamGenerateContent?alt=sse"
        );
        assert!(Meter(None).endpoint(ProviderKind::Openai, &source).is_err());
        assert!(
            Meter(Some(Effort::High))
                .prepare(api, source.path(), body.clone())
                .is_err()
        );
        assert_eq!(Meter(None).prepare(api, source.path(), body.clone())?, body);
        Ok(())
    }

    #[test]
    fn only_responses_with_the_declared_effort() -> Result<(), Box<dyn std::error::Error>> {
        let meter = Meter(Some(Effort::Xhigh));
        let api = ProviderKind::Openai;
        let body = br#"{"store":false,"reasoning":{"summary":"auto"}}"#.to_vec();
        assert_eq!(
            meter
                .endpoint(
                    api,
                    &reqwest::Url::parse("https://api.openai.com/v1/responses")?
                )?
                .as_str(),
            "http://meter:8080/openai/v1/responses"
        );
        assert!(meter.prepare(api, "/v1/files", body.clone()).is_err());
        assert!(
            meter
                .prepare(ProviderKind::Anthropic, "/v1/responses", body.clone())
                .is_err()
        );
        assert_eq!(
            Meter(None).prepare(api, "/v1/responses", body.clone())?,
            body
        );
        let result = meter.prepare(api, "/v1/responses", body)?;
        let data: serde_json::Value = serde_json::from_slice(&result)?;
        assert_eq!(
            data,
            serde_json::json!({"store":false,"reasoning":{"summary":"auto","effort":"xhigh"}})
        );
        Ok(())
    }
}
