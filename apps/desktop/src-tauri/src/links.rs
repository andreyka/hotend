//! Links that leave the window.
//!
//! Guarantee: the system browser is opened only for an address in the fixed table below.
//! The window names a link by id and never supplies an address; every address of the table
//! must also pass [`allowed`] (https, a host of the allowlist, no credentials, the default
//! port), which is the last check before anything is opened.

use hotend_core::ApiError;
use url::Url;

use crate::wire::LinkId;

/// The hosts a link may point to: the key pages of the model providers and of Keenable,
/// Ollama's download page and the licence of Cisco's video decoder.
pub const ALLOWED_HOSTS: [&str; 7] = [
    "console.anthropic.com",
    "platform.openai.com",
    "aistudio.google.com",
    "openrouter.ai",
    "ollama.com",
    "www.openh264.org",
    "docs.keenable.ai",
];

/// Every link the window can ask for.
pub const LINKS: [(LinkId, &str); 7] = [
    (
        LinkId::AnthropicKeys,
        "https://console.anthropic.com/settings/keys",
    ),
    (LinkId::OpenaiKeys, "https://platform.openai.com/api-keys"),
    (LinkId::GoogleKeys, "https://aistudio.google.com/apikey"),
    (
        LinkId::OpenrouterKeys,
        "https://openrouter.ai/settings/keys",
    ),
    (LinkId::OllamaDownload, "https://ollama.com/download"),
    (
        LinkId::Openh264Licence,
        "https://www.openh264.org/BINARY_LICENSE.txt",
    ),
    (LinkId::KeenableKeys, "https://docs.keenable.ai/api-keys"),
];

fn refused(reason: &str) -> ApiError {
    ApiError::InvalidInput {
        message: format!("Hotend does not open this address: {reason}"),
        next_step: "Open it in your browser yourself if you trust it.".to_owned(),
    }
}

/// The address, if Hotend may open it in the system browser.
pub fn allowed(address: &str) -> Result<Url, ApiError> {
    let url = Url::parse(address).map_err(|_| refused("it is not a web address"))?;
    if url.scheme() != "https" {
        return Err(refused("only https addresses are opened"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(refused("it carries a user name or a password"));
    }
    if url.port().is_some() {
        return Err(refused("it names a port"));
    }
    match url.host_str() {
        Some(host) if ALLOWED_HOSTS.contains(&host) => Ok(url),
        _ => Err(refused("its host is not one Hotend links to")),
    }
}

/// The address of a link id, checked against the allowlist.
pub fn resolve(link: LinkId) -> Result<Url, ApiError> {
    let address = LINKS
        .iter()
        .find(|(id, _)| *id == link)
        .map(|(_, address)| *address)
        .ok_or_else(|| refused("it is not in Hotend's list of links"))?;
    allowed(address)
}

/// Whether `address` is, as a whole, an address of [`LINKS`].
pub fn listed(address: &str) -> bool {
    LINKS.iter().any(|(_, known)| *known == address)
}

/// Something that can show an address to the person in their own browser.
pub trait LinkOpener: Send + Sync {
    fn open(&self, url: &Url) -> Result<(), String>;
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn every_link_of_the_table_is_allowed() {
        for (id, address) in LINKS {
            assert_eq!(resolve(id).unwrap().as_str(), address, "{id:?}");
        }
    }

    #[test]
    fn only_a_whole_address_of_the_table_is_listed() {
        for (_, address) in LINKS {
            assert!(listed(address));
            for longer in ["/", "?x=1", " ", "&calc", "#top"] {
                assert!(!listed(&format!("{address}{longer}")), "{address}{longer}");
            }
        }
        assert!(!listed("https://openrouter.ai/"));
        assert!(!listed(""));
    }

    #[test]
    fn nothing_but_https_to_a_listed_host_is_opened() {
        for address in [
            "http://console.anthropic.com/settings/keys",
            "https://console.anthropic.com.evil.example/keys",
            "https://evil.example/?next=https://openrouter.ai",
            "https://user:pw@openrouter.ai/keys",
            "https://user@openrouter.ai/keys",
            "https://openrouter.ai:8443/keys",
            "http://www.openh264.org/BINARY_LICENSE.txt",
            "https://openh264.org.evil.example/BINARY_LICENSE.txt",
            "http://docs.keenable.ai/api-keys",
            "https://docs.keenable.ai.evil.example/api-keys",
            "https://127.0.0.1/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "bambu-connect://import-file?path=/tmp/x",
            "openrouter.ai/keys",
            "",
        ] {
            assert!(allowed(address).is_err(), "{address}");
        }
        assert!(allowed("https://openrouter.ai/settings/keys").is_ok());
        // The parser normalises the host before it is compared.
        assert!(allowed("https://OPENROUTER.AI/keys").is_ok());
        assert!(allowed("https://openrouter.ai./keys").is_err());
    }
}
