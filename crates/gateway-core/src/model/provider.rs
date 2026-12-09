use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::UnknownVariant;

/// The upstream vendors the gateway can talk to.
///
/// Three wire formats sit behind six kinds: OpenAI, OpenRouter, OmniRouter and
/// custom endpoints all speak the OpenAI chat-completions dialect and differ
/// only in defaults and small quirks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProviderKind {
    #[serde(rename = "openai")]
    OpenAi,
    #[serde(rename = "gemini")]
    Gemini,
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "openrouter")]
    OpenRouter,
    #[serde(rename = "omnirouter")]
    OmniRouter,
    #[serde(rename = "custom")]
    Custom,
}

impl ProviderKind {
    pub const ALL: [Self; 6] =
        [Self::OpenAi, Self::Gemini, Self::Anthropic, Self::OpenRouter, Self::OmniRouter, Self::Custom];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Gemini => "gemini",
            Self::Anthropic => "anthropic",
            Self::OpenRouter => "openrouter",
            Self::OmniRouter => "omnirouter",
            Self::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::Gemini => "Google Gemini",
            Self::Anthropic => "Anthropic",
            Self::OpenRouter => "OpenRouter",
            Self::OmniRouter => "OmniRouter",
            Self::Custom => "Custom (OpenAI-compatible)",
        }
    }

    /// Where requests go when the operator has not overridden the base URL.
    /// OmniRouter is self-hosted, so its default is the port it listens on
    /// out of the box; custom endpoints have no default at all.
    pub fn default_base_url(self) -> Option<&'static str> {
        match self {
            Self::OpenAi => Some("https://api.openai.com/v1"),
            Self::Gemini => Some("https://generativelanguage.googleapis.com/v1beta"),
            Self::Anthropic => Some("https://api.anthropic.com/v1"),
            Self::OpenRouter => Some("https://openrouter.ai/api/v1"),
            Self::OmniRouter => Some("http://localhost:20128/v1"),
            Self::Custom => None,
        }
    }

    /// The effective base URL, without a trailing slash.
    pub fn resolve_base_url(self, configured: Option<&str>) -> Option<String> {
        configured
            .map(str::trim)
            .filter(|url| !url.is_empty())
            .or_else(|| self.default_base_url())
            .map(|url| url.trim_end_matches('/').to_owned())
    }

    /// Whether this kind speaks the OpenAI chat-completions dialect upstream.
    pub fn is_openai_compatible(self) -> bool {
        matches!(self, Self::OpenAi | Self::OpenRouter | Self::OmniRouter | Self::Custom)
    }
}

impl fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProviderKind {
    type Err = UnknownVariant;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == value)
            .ok_or_else(|| UnknownVariant { what: "provider kind", value: value.to_owned() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_forms_agree_across_serde_display_and_parse() {
        for kind in ProviderKind::ALL {
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.as_str()));
            assert_eq!(serde_json::from_str::<ProviderKind>(&json).unwrap(), kind);
            assert_eq!(kind.as_str().parse::<ProviderKind>().unwrap(), kind);
            assert_eq!(kind.to_string(), kind.as_str());
        }
        assert!("azure".parse::<ProviderKind>().is_err());
    }

    #[test]
    fn base_url_resolution_prefers_the_override_and_trims_slashes() {
        assert_eq!(ProviderKind::OpenAi.resolve_base_url(None).as_deref(), Some("https://api.openai.com/v1"));
        assert_eq!(
            ProviderKind::OpenAi.resolve_base_url(Some(" https://proxy.internal/v1/ ")).as_deref(),
            Some("https://proxy.internal/v1")
        );
        assert_eq!(
            ProviderKind::OpenRouter.resolve_base_url(Some("   ")).as_deref(),
            Some("https://openrouter.ai/api/v1")
        );
        assert_eq!(ProviderKind::Custom.resolve_base_url(None), None);
    }
}
