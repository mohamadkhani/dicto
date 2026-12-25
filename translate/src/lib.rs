use serde::{Deserialize, Serialize};

/// Errors that can occur during translation.
#[derive(Debug, thiserror::Error)]
pub enum TranslateError {
    #[error("translator not configured")]
    NotConfigured,
    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("API error: {0}")]
    Api(String),
    #[error("failed to parse response: {0}")]
    Parse(String),
    #[error("text too long: {0} chars (max 10000)")]
    TextTooLong(usize),
    #[error("empty input text")]
    EmptyText,
}

/// A translation request.
#[derive(Debug, Clone)]
pub struct TranslationRequest {
    /// Text to translate.
    pub text: String,
    /// Source language, or None for auto-detection.
    pub source_lang: Option<String>,
    /// Target language (e.g. "English", "Persian", "Spanish").
    pub target_lang: String,
}

/// A translation result.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslationResult {
    /// The translated text.
    pub translated_text: String,
    /// Detected source language, if auto-detected.
    pub detected_lang: Option<String>,
    /// Model that produced the translation.
    pub model: String,
    /// Provider name ("openai_compatible").
    pub provider: String,
}

/// Trait for translation providers.
///
/// Mirrors the `Telemetry` trait pattern in dicto-telemetry: a trait with
/// a real implementation and a no-op `NullTranslator` fallback.
pub trait Translator: Send + Sync {
    /// Translate the given request.
    fn translate(&self, request: TranslationRequest) -> Result<TranslationResult, TranslateError>;

    /// Returns true if the translator is fully configured and ready to use.
    fn is_configured(&self) -> bool;

    /// Provider name for display / telemetry.
    fn provider_name(&self) -> &'static str;
}

/// Max input text length to prevent accidental huge API calls.
pub const MAX_TEXT_LENGTH: usize = 10_000;

pub mod null;
pub mod openai;
pub mod reach;

pub use null::NullTranslator;

/// Build a translator from settings.
///
/// Returns `NullTranslator` if the settings are incomplete (no API key),
/// so callers can always use `translator.translate()` without checking
/// configuration first.
pub fn translator_from_settings(
    enabled: bool,
    api_key: &str,
    api_base_url: &str,
    model: &str,
) -> Box<dyn Translator> {
    if !enabled {
        return Box::new(NullTranslator);
    }

    // A local server needs no key; a hosted provider does. Sending an empty
    // bearer token to Ollama is harmless, but refusing to build the client at
    // all made "On this computer" unusable without a fake key.
    if api_key.is_empty() && !openai::is_local_endpoint(api_base_url) {
        tracing::debug!("translate: no API key, using NullTranslator");
        return Box::new(NullTranslator);
    }
    let client = openai::OpenaiTranslator::builder()
        .api_key(api_key.to_string())
        .base_url(api_base_url.to_string())
        .model(if model.is_empty() {
            openai::DEFAULT_MODEL.to_string()
        } else {
            model.to_string()
        })
        .build();
    Box::new(client)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_server_needs_no_key() {
        let local = translator_from_settings(true, "", "http://localhost:11434/v1", "qwen3:4b");
        assert!(local.is_configured());

        let hosted = translator_from_settings(true, "", "https://api.openai.com/v1", "gpt-4o-mini");
        assert!(!hosted.is_configured());
    }

    #[test]
    fn the_feature_switch_still_wins() {
        let off =
            translator_from_settings(false, "sk-1", "https://api.openai.com/v1", "gpt-4o-mini");
        assert!(!off.is_configured());
    }
}
