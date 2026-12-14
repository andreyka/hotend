//! Preflight reservations shared across the designer, reviewer and subsequent fixes.
//! Count attempts even if the connection fails. An incomplete stream is not a refund.
use std::sync::{Arc, Mutex};

use super::{EgressError, ProviderKind};
use crate::{review, settings::Settings};

const NANOS_PER_CENT: u64 = 10_000_000;

#[derive(Default)]
struct Usage {
    requests: u32,
    nanos: u64,
    blocked: bool,
}

pub(crate) struct MessageBudget {
    requests: Option<u32>,
    cents: Option<u32>,
    used: Mutex<Usage>,
}

fn refused(reason: &str) -> EgressError {
    EgressError::Denied {
        reason: format!("Message budget: {reason}"),
    }
}

impl MessageBudget {
    pub(crate) fn new(settings: &Settings) -> Arc<Self> {
        Arc::new(Self {
            requests: settings.max_message_requests,
            cents: settings.max_message_cents,
            used: Mutex::default(),
        })
    }

    pub(crate) fn audit(&self, usage: &mut serde_json::Value) {
        if (self.requests.is_some() || self.cents.is_some())
            && let Ok(used) = self.used.lock()
        {
            usage["message_requests"] = used.requests.into();
            usage["message_limit_blocked"] = used.blocked.into();
            if self.cents.is_some() {
                usage["message_reserved_nano_usd"] = used.nanos.into();
            }
        }
    }

    pub(super) fn reserve(
        &self,
        provider: ProviderKind,
        model: &str,
        bytes: usize,
        output: Option<u64>,
    ) -> Result<(), EgressError> {
        if self.requests.is_none() && self.cents.is_none() {
            return Ok(());
        }
        let mut used = self
            .used
            .lock()
            .map_err(|_| refused("cannot verify remaining allowance"))?;
        if self.requests.is_some_and(|limit| used.requests >= limit) {
            used.blocked = true;
            return Err(refused(
                "model request limit reached, including automatic reviews and fixes",
            ));
        }
        if let Some(cents) = self.cents {
            let cost =
                estimate(provider, model, bytes, output).inspect_err(|_| used.blocked = true)?;
            let next = used.nanos.saturating_add(cost);
            if next > u64::from(cents) * NANOS_PER_CENT {
                used.blocked = true;
                return Err(refused(&format!(
                    "this request would exceed the {cents} US cent token reservation limit ({} cents reserved, {} more required, rounded up)",
                    used.nanos.div_ceil(NANOS_PER_CENT),
                    cost.div_ceil(NANOS_PER_CENT)
                )));
            }
            used.nanos = next;
        }
        used.requests += 1;
        Ok(())
    }
}

// One input token per serialized byte, twice the list price to allow for cache
// writes, the highest context tier, full requested output. This is an estimate
// of model tokens only. Provider tools, taxes and price changes are outside it.
fn estimate(
    provider: ProviderKind,
    model: &str,
    bytes: usize,
    output: Option<u64>,
) -> Result<u64, EgressError> {
    let (_, input_price, output_price) = review::PRICES.iter()
        .find(|(id, _, _)| provider == ProviderKind::Anthropic && *id == model)
        .ok_or_else(|| refused("no bundled price for this provider and model. Choose a priced model or use a request limit instead."))?;
    let output = output.ok_or_else(|| refused("cannot price a request without an output limit"))?;
    let tier = if review::PRICE_BY_SIZE.contains(&model) {
        5.0
    } else {
        1.0
    };
    let nanos = |price: f64| (price * tier * 1000.0).ceil() as u64;
    Ok((bytes as u64)
        .saturating_mul(2 * nanos(*input_price))
        .saturating_add(output.saturating_mul(nanos(*output_price))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ProviderKind::Anthropic;
    const MODEL: &str = "claude-sonnet-5-5";

    #[test]
    fn estimates_round_once_and_unpriced_requests_fail_closed() {
        let b = MessageBudget::new(&Settings {
            max_message_cents: Some(1),
            ..Default::default()
        });
        assert!(
            b.reserve(ProviderKind::Openrouter, MODEL, 1, Some(5))
                .is_err()
        );
        assert!(b.reserve(Anthropic, "unknown", 1, Some(5)).is_err());
        assert!(b.reserve(Anthropic, MODEL, 0, None).is_err());
        assert!(b.reserve(Anthropic, MODEL, 0, Some(u64::MAX)).is_err());
        // 2 x (500 * 2 * 2 + 300 * 10) microdollars = 1 cent.
        for _ in 0..2 {
            assert!(b.reserve(Anthropic, MODEL, 500, Some(300)).is_ok());
        }
        assert!(b.reserve(Anthropic, MODEL, 1, Some(1)).is_err());
        assert_eq!(
            estimate(Anthropic, "claude-haiku-5-5", 100, Some(1)).ok(),
            Some(102_500)
        );
    }

    #[test]
    fn a_concurrent_retry_cannot_spend_the_same_allowance_twice() {
        let b = MessageBudget::new(&Settings {
            max_message_requests: Some(1),
            ..Default::default()
        });
        let callers: Vec<_> = (0..8)
            .map(|_| {
                let b = b.clone();
                std::thread::spawn(move || b.reserve(ProviderKind::Google, "any", 1, None).is_ok())
            })
            .collect();
        assert_eq!(
            callers
                .into_iter()
                .filter_map(|t| t.join().ok())
                .filter(|ok| *ok)
                .count(),
            1
        );
    }
}

#[test]
fn message_limits_are_optional_bounded_and_persist() {
    let mut settings = Settings::default();
    assert_eq!(settings.max_message_requests, None);
    assert_eq!(settings.max_message_cents, None);
    for (requests, cents, valid) in [
        (1, 1, true),
        (1000, 1_000_000, true),
        (0, 1, false),
        (1, 0, false),
        (1001, 1, false),
        (1, 1_000_001, false),
    ] {
        settings.max_message_requests = Some(requests);
        settings.max_message_cents = Some(cents);
        assert_eq!(settings.validate().is_ok(), valid);
        assert_eq!(
            serde_json::from_value::<Settings>(serde_json::json!(settings))
                .ok()
                .as_ref(),
            Some(&settings)
        );
    }
}
