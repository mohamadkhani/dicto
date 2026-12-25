use serde::{Deserialize, Serialize};
use tracing::{debug, instrument, warn};

use crate::{MAX_TEXT_LENGTH, TranslateError, TranslationRequest, TranslationResult, Translator};

/// Default OpenAI model.
pub const DEFAULT_MODEL: &str = "gpt-4o-mini";

/// Default API base URL (official OpenAI API).
pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";

/// OpenAI-compatible chat completions client.
///
/// Works with any API that implements the OpenAI chat completions format:
/// - OpenAI itself
/// - Ollama (http://localhost:11434/v1)
/// - Groq, OpenRouter, Together, etc.
/// - Local models served via llama.cpp server, vLLM, etc.
pub struct OpenaiTranslator {
    client: reqwest::blocking::Client,
    api_key: String,
    base_url: String,
    model: String,
}

impl OpenaiTranslator {
    pub fn builder() -> OpenaiTranslatorBuilder {
        OpenaiTranslatorBuilder::default()
    }
}

#[derive(Default)]
pub struct OpenaiTranslatorBuilder {
    api_key: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
}

impl OpenaiTranslatorBuilder {
    pub fn api_key(mut self, api_key: String) -> Self {
        self.api_key = Some(api_key);
        self
    }

    pub fn base_url(mut self, base_url: String) -> Self {
        self.base_url = Some(base_url);
        self
    }

    pub fn model(mut self, model: String) -> Self {
        self.model = Some(model);
        self
    }

    pub fn build(self) -> OpenaiTranslator {
        let api_key = self.api_key.unwrap_or_default();
        let base_url = self
            .base_url
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        let model = self.model.unwrap_or_else(|| DEFAULT_MODEL.to_string());

        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .user_agent("dicto-translate/0.1")
            .build()
            .expect("failed to build reqwest client");

        OpenaiTranslator {
            client,
            api_key,
            base_url,
            model,
        }
    }
}

// --- Request / Response types ---

/// Model-id fragments marking non-chat models. The /models endpoint lists
/// everything the key can access (embeddings, rerankers, audio, image,
/// video, moderation…); the model picker only wants chat-capable models.
/// Substring match, lowercase — verified against the common OpenAI,
/// OpenRouter, and z.ai naming schemes.
const NON_CHAT_FRAGMENTS: &[&str] = &[
    "embedding",
    "embed",
    "rerank",
    "whisper",
    "transcribe",
    "tts",
    "audio",
    "dall-e",
    "dalle",
    "image",
    "sora",
    "video",
    "flux",
    "stable-diffusion",
    "sd3",
    "moderation",
    "guard",
    "shield",
    "clip",
    "bge-",
];

/// Model-id fragments marking TTS-capable models (the inverse concern of
/// [`NON_CHAT_FRAGMENTS`]): the /models list usually doesn't tag speech
/// models, so we match known speech families by name.
const TTS_FRAGMENTS: &[&str] = &[
    "tts",
    "voice",
    "speech",
    "speak",
    "kokoro",
    "piper",
    "xtts",
    "orpheus",
    "chatterbox",
];

/// Whether a /models id looks like a text-to-speech model.
fn is_tts_model(id: &str) -> bool {
    let lower = id.to_lowercase();
    TTS_FRAGMENTS.iter().any(|frag| lower.contains(frag))
}

/// Whether a /models id looks chat-capable (translate-able).
fn is_chat_model(id: &str) -> bool {
    let lower = id.to_lowercase();
    !NON_CHAT_FRAGMENTS.iter().any(|frag| lower.contains(frag))
}

/// Whether `base_url` points at a server on this machine.
///
/// Local servers (Ollama, LM Studio, llama.cpp) accept an empty API key.
/// Every hosted provider requires one. `mdict-rs` keeps its own copy of this
/// rule for the settings UI; the two crates do not depend on each other.
pub fn is_local_endpoint(base_url: &str) -> bool {
    let lower = base_url.trim().to_ascii_lowercase();
    let rest = lower
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .split('/')
        .next()
        .unwrap_or("");
    // `user:pass@host:port` — the credentials are not the host.
    let authority = rest.rsplit('@').next().unwrap_or(rest);
    // A bracketed IPv6 literal such as `[::1]` keeps its brackets; splitting
    // on the first `:` would cut it down to `[`.
    let host = if authority.starts_with('[') {
        match authority.find(']') {
            Some(end) => &authority[..=end],
            None => authority,
        }
    } else {
        authority.split(':').next().unwrap_or(authority)
    };
    host == "localhost"
        || host == "127.0.0.1"
        || host == "0.0.0.0"
        || host == "[::1]"
        || host.ends_with(".local")
}

/// Fetch the model list from an OpenAI-compatible `GET {base_url}/models`
/// endpoint, filtered to chat-capable models. Blocking (same pattern as
/// translation); callers run it on a background executor. Returns sorted,
/// deduped model ids.
pub fn list_models(api_key: &str, base_url: &str) -> Result<Vec<String>, TranslateError> {
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("dicto-translate/0.1")
        .build()?;
    // The key is optional: several endpoints (e.g. OpenRouter) expose
    // /models publicly.
    let mut req = client.get(&url);
    if !api_key.is_empty() {
        req = req.bearer_auth(api_key);
    }
    let resp = req.send()?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().unwrap_or_default();
        return Err(TranslateError::Api(format!(
            "models API error {status}: {body}"
        )));
    }
    #[derive(Deserialize)]
    struct ModelsResponse {
        #[serde(default)]
        data: Vec<ModelEntry>,
    }
    #[derive(Deserialize)]
    struct ModelEntry {
        id: String,
    }
    let parsed: ModelsResponse = resp.json()?;
    let mut ids: Vec<String> = parsed
        .data
        .into_iter()
        .map(|m| m.id)
        .filter(|id| is_chat_model(id))
        .collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// A TTS-capable model plus the voices the endpoint publishes for it
/// (`supported_voices`; may be empty — some models take arbitrary voice
/// ids).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TtsModel {
    pub id: String,
    pub voices: Vec<String>,
}

/// Fetch the model list filtered to text-to-speech models, **including the
/// voices the endpoint publishes for each model** (`supported_voices`).
/// Used by the TTS settings picker.
///
/// Queries `/models?output_modalities=speech` — the documented filter for
/// TTS models. Endpoints that ignore the parameter return their full chat
/// catalog instead; in that case the name-based [`is_tts_model`] filter
/// kicks in as a fallback.
pub fn list_tts_models(api_key: &str, base_url: &str) -> Result<Vec<TtsModel>, TranslateError> {
    let mut models = fetch_tts_models_raw(api_key, base_url)?;
    // If the endpoint honored the filter, every returned entry is TTS —
    // even those without a published voice list (e.g. fish-audio).
    // Otherwise it ignored the parameter and returned everything: keep
    // only name-matched TTS models.
    let honored = models.iter().any(|m| !m.voices.is_empty());
    if !honored {
        models.retain(|m| is_tts_model(&m.id));
    }
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|a, b| a.id == b.id);
    Ok(models)
}

/// GET `{base_url}/models[?output_modalities=speech]` and collect model ids
/// with their published voices.
///
/// The body is read as text first and parsed separately, so JSON problems
/// produce a *readable* error (with a response snippet) instead of
/// reqwest's opaque "error decoding response body". One retry absorbs
/// flaky connections / cold CDN cache on the first hit.
fn fetch_tts_models_raw(api_key: &str, base_url: &str) -> Result<Vec<TtsModel>, TranslateError> {
    let url = format!(
        "{}/models?output_modalities=speech",
        base_url.trim_end_matches('/')
    );
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .user_agent("dicto-translate/0.1")
        .build()?;

    let send = || -> Result<String, TranslateError> {
        let mut req = client.get(&url);
        if !api_key.is_empty() {
            req = req.bearer_auth(api_key);
        }
        let resp = req.send()?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().unwrap_or_default();
            return Err(TranslateError::Api(format!(
                "models API error {status}: {}",
                truncate(&body, 200)
            )));
        }
        Ok(resp.text()?)
    };

    let body = match send() {
        Ok(body) => body,
        Err(e) => {
            tracing::warn!("models fetch failed ({e}); retrying once");
            std::thread::sleep(std::time::Duration::from_millis(500));
            send()?
        }
    };

    #[derive(Deserialize)]
    struct ModelsResponse {
        #[serde(default)]
        data: Vec<ModelEntry>,
    }
    #[derive(Deserialize)]
    struct ModelEntry {
        id: String,
        // `null` is common (models without a published voice list), so an
        // Option is required — `#[serde(default)]` alone only covers a
        // *missing* key, not an explicit null.
        #[serde(default)]
        supported_voices: Option<Vec<String>>,
    }
    let parsed: ModelsResponse = serde_json::from_str(&body).map_err(|e| {
        TranslateError::Parse(format!(
            "unexpected response from models API: {e}; body starts with: {}",
            truncate(&body, 120)
        ))
    })?;
    Ok(parsed
        .data
        .into_iter()
        .map(|m| TtsModel {
            id: m.id,
            voices: m.supported_voices.unwrap_or_default(),
        })
        .collect())
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: Vec<ChatMessage<'a>>,
    temperature: f32,
    /// Without a bound, OpenRouter reserves the model's full context for its
    /// cost check and answers 402 ("can only afford N tokens") even on a
    /// funded key. A translation never needs the whole context.
    max_tokens: u32,
}

/// Output budget for one translation: a floor that keeps OpenRouter's cost
/// check small on short input, scaled up for long input and capped at
/// [`MAX_OUTPUT_TOKENS`].
///
/// The cap is 4096, not the model's full context: OpenRouter reserves the
/// whole `max_tokens` budget for its cost check, so a larger budget makes
/// small balances answer 402 ("can only afford N tokens"). Prompt plus budget
/// stays inside a typical 16k-context model for inputs of realistic length;
/// only a very long, very non-Latin text can get close.
fn max_output_tokens(input_chars: usize) -> u32 {
    (input_chars as u32)
        .saturating_mul(3)
        .clamp(1024, MAX_OUTPUT_TOKENS)
}

/// Ceiling for [`max_output_tokens`]. OpenRouter reserves the whole budget
/// for its cost check and small balances answer 402 above it, so the cap
/// stays at the value the first bound used (4096).
const MAX_OUTPUT_TOKENS: u32 = 4096;

#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
    #[serde(default)]
    model: Option<String>,
    #[allow(dead_code)]
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Choice {
    message: ResponseMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct ResponseMessage {
    content: String,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct Usage {
    prompt_tokens: u32,
    completion_tokens: u32,
    total_tokens: u32,
}

// --- Translation logic ---

fn build_system_prompt(target_lang: &str, source_lang: Option<&str>) -> String {
    match source_lang {
        Some(src) => format!(
            "You are a professional translator. Translate the following text from {src} to {target}. \
             Respond with ONLY the translation, no explanation, no commentary, no extra text.",
            src = src,
            target = target_lang,
        ),
        None => format!(
            "You are a professional translator. Translate the following text to {target}. \
             If the text is already in {target}, return it unchanged. \
             Respond with ONLY the translation, no explanation, no commentary, no extra text.",
            target = target_lang,
        ),
    }
}

impl Translator for OpenaiTranslator {
    #[instrument(skip(self, request), fields(provider = "openai_compatible", model = %self.model))]
    fn translate(&self, request: TranslationRequest) -> Result<TranslationResult, TranslateError> {
        let text = request.text.trim();
        if text.is_empty() {
            return Err(TranslateError::EmptyText);
        }
        let char_count = text.chars().count();
        if char_count > MAX_TEXT_LENGTH {
            return Err(TranslateError::TextTooLong(char_count));
        }

        let system = build_system_prompt(&request.target_lang, request.source_lang.as_deref());

        let body = ChatRequest {
            model: &self.model,
            temperature: 0.3,
            max_tokens: max_output_tokens(char_count),
            messages: vec![
                ChatMessage {
                    role: "system",
                    content: &system,
                },
                ChatMessage {
                    role: "user",
                    content: text,
                },
            ],
        };

        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        debug!(url = %url, "sending OpenAI-compatible translation request");

        let mut req = self
            .client
            .post(&url)
            .header("content-type", "application/json");

        // Ollama and some local servers don't require an API key.
        // We still send the Authorization header if a key is configured.
        if !self.api_key.is_empty() {
            req = req.bearer_auth(&self.api_key);
        }

        let response = req.json(&body).send()?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().unwrap_or_default();
            warn!(status = %status, body = %body, "OpenAI-compatible API error");
            return Err(TranslateError::Api(format!(
                "HTTP {}: {}",
                status,
                if body.is_empty() {
                    "no response body".to_string()
                } else {
                    body
                }
            )));
        }

        // Read the body as text first: some retired or misrouted endpoints
        // answer `200 OK` with a plain-text body, and reqwest's JSON error
        // ("error decoding response body") would hide what was actually
        // received. A short snippet makes the cause visible to the user.
        let body_text = response
            .text()
            .map_err(|e| TranslateError::Parse(format!("failed to read response: {e}")))?;
        parse_chat_response(&body_text, &self.model)
    }

    fn is_configured(&self) -> bool {
        // base_url is required; api_key is optional (some local servers don't need one)
        !self.base_url.is_empty()
    }

    fn provider_name(&self) -> &'static str {
        "openai_compatible"
    }
}

/// Turn a successful chat-completions body into a [`TranslationResult`].
///
/// Split from the HTTP call so the failure shapes stay testable: a plain
/// `OK` body (a retired endpoint), a non-JSON body, a missing choice, and a
/// length-cut answer all become distinct, readable errors.
fn parse_chat_response(
    body_text: &str,
    default_model: &str,
) -> Result<TranslationResult, TranslateError> {
    // A retired or misrouted service can answer `200 OK` with a plain-text
    // body; say what it said instead of a JSON decode error.
    if body_text.trim().eq_ignore_ascii_case("ok") {
        return Err(TranslateError::Api(
            "the endpoint answered \"OK\" instead of a translation — it may be retired or the base URL is wrong"
                .to_string(),
        ));
    }
    let parsed: ChatResponse = serde_json::from_str(body_text).map_err(|e| {
        TranslateError::Parse(format!(
            "unexpected response from chat API (not JSON): {e}; body starts with: {}",
            truncate(body_text, 120)
        ))
    })?;

    let choice = parsed
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| TranslateError::Parse("no choices in response".to_string()))?;
    // A length stop means the answer is cut mid-sentence; showing it as
    // a finished translation would silently lose the rest of the text.
    if choice.finish_reason.as_deref() == Some("length") {
        return Err(TranslateError::Api(
            "answer cut off: the model hit the output limit for this text".to_string(),
        ));
    }
    let translated_text = choice.message.content.trim().to_string();

    if translated_text.is_empty() {
        return Err(TranslateError::Parse(
            "OpenAI response contained empty translation".to_string(),
        ));
    }

    Ok(TranslationResult {
        translated_text,
        detected_lang: None,
        model: parsed.model.unwrap_or_else(|| default_model.to_string()),
        provider: "openai_compatible".to_string(),
    })
}

/// Cut a string to `max` chars on a char boundary, with an ellipsis.
fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max).collect();
        format!("{cut}\u{2026}")
    }
}

/// What a provider reports about a key's credit and free-tier usage.
///
/// OpenRouter answers `GET {base_url}/key` with this shape. Other
/// OpenAI-compatible providers do not implement the endpoint; callers treat
/// the error as "unknown" and keep the stored model.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KeyInfo {
    /// True when the key has never been topped up.
    #[serde(default)]
    pub is_free_tier: bool,
    /// Credit left in dollars, when the provider reports a spend limit.
    #[serde(default)]
    pub limit_remaining: Option<f64>,
    /// Free-model requests used and allowed today.
    #[serde(default)]
    pub free_model_daily_requests: Option<DailyFreeRequests>,
}

/// Today's free-model allowance for a key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyFreeRequests {
    #[serde(default)]
    pub used: u64,
    #[serde(default)]
    pub limit: u64,
    #[serde(default)]
    pub remaining: u64,
}

impl KeyInfo {
    /// Whether the key can pay for a model.
    ///
    /// A reported `limit_remaining` is authoritative. When the provider does
    /// not report one, a key that is not on the free tier is assumed to have
    /// credit, so a stored paid choice is never silently replaced.
    pub fn has_credit(&self) -> bool {
        match self.limit_remaining {
            Some(left) => left > 0.0,
            None => !self.is_free_tier,
        }
    }
}

/// Read a key's credit and free-tier usage from `GET {base_url}/key`.
///
/// Blocking, like the rest of this module; callers run it on a background
/// executor. Accepts the wrapped `{"data": {…}}` body OpenRouter returns and
/// a bare object, so OpenAI-compatible proxies that flatten the response work
/// too.
pub fn fetch_key_info(api_key: &str, base_url: &str) -> Result<KeyInfo, TranslateError> {
    let url = format!("{}/key", base_url.trim_end_matches('/'));
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("dicto-translate/0.1")
        .build()?;
    let resp = client.get(&url).bearer_auth(api_key).send()?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if !status.is_success() {
        return Err(TranslateError::Api(format!(
            "key API error {status}: {}",
            truncate(&body, 200)
        )));
    }
    let value: serde_json::Value = serde_json::from_str(&body).map_err(|e| {
        TranslateError::Parse(format!(
            "key response is not JSON: {e}; body: {}",
            truncate(&body, 200)
        ))
    })?;
    let object = value.get("data").cloned().unwrap_or(value);
    serde_json::from_value(object)
        .map_err(|e| TranslateError::Parse(format!("unexpected key response shape: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_system_prompt_with_source() {
        let prompt = build_system_prompt("English", Some("French"));
        assert!(prompt.contains("from French to English"));
        assert!(prompt.contains("ONLY the translation"));
    }

    #[test]
    fn test_build_system_prompt_auto_detect() {
        let prompt = build_system_prompt("English", None);
        assert!(prompt.contains("to English"));
        assert!(prompt.contains("already in English, return it unchanged"));
    }

    #[test]
    fn test_empty_text_error() {
        let t = OpenaiTranslator::builder()
            .api_key("test".into())
            .base_url("http://localhost:11434/v1".into())
            .build();
        let err = t
            .translate(TranslationRequest {
                text: "   ".into(),
                source_lang: None,
                target_lang: "French".into(),
            })
            .unwrap_err();
        assert!(matches!(err, TranslateError::EmptyText));
    }

    #[test]
    fn test_is_configured_requires_base_url() {
        let t = OpenaiTranslator::builder().api_key("test".into()).build();
        // No base_url set → falls back to default → configured
        assert!(t.is_configured());

        let t = OpenaiTranslator::builder().build();
        // Also falls back to default base URL
        assert!(t.is_configured());
    }

    fn parse_key(body: &str) -> KeyInfo {
        let value: serde_json::Value = serde_json::from_str(body).unwrap();
        let object = value.get("data").cloned().unwrap_or(value);
        serde_json::from_value(object).unwrap()
    }

    #[test]
    fn output_budget_scales_with_the_input_and_stays_bounded() {
        assert_eq!(max_output_tokens(0), 1024);
        assert_eq!(max_output_tokens(100), 1024);
        assert_eq!(max_output_tokens(1000), 3000);
        // The budget stops at the cap instead of growing to the full context:
        // OpenRouter reserves max_tokens for its cost check.
        assert_eq!(max_output_tokens(2000), MAX_OUTPUT_TOKENS);
        assert_eq!(max_output_tokens(10_000), MAX_OUTPUT_TOKENS);
    }

    #[test]
    fn ipv6_loopback_is_a_local_endpoint() {
        for url in [
            "http://localhost:11434/v1",
            "http://127.0.0.1:1234/v1",
            "http://my-box.local:8000/v1",
            "http://[::1]:11434/v1",
            "http://[::1]",
            "  HTTP://[::1]:8080/v1  ",
            "http://user:pass@localhost:11434/v1",
        ] {
            assert!(is_local_endpoint(url), "{url}");
        }
        for url in [
            "https://api.openrouter.ai/api/v1",
            "https://api.openai.com/v1",
            "http://[2001:db8::1]:11434/v1",
            "http://localhost:8080@evil.example/v1",
            "",
        ] {
            assert!(!is_local_endpoint(url), "{url}");
        }
    }

    #[test]
    fn the_length_limit_counts_characters_not_bytes() {
        let t = OpenaiTranslator::builder()
            .api_key("test".into())
            .base_url("http://localhost:11434/v1".into())
            .build();
        // Persian is 2 bytes per char: the limit must count characters,
        // not bytes, or a 5k-char text would be rejected as "10k".
        let err = t
            .translate(TranslationRequest {
                text: "س".repeat(MAX_TEXT_LENGTH + 1),
                source_lang: None,
                target_lang: "English".into(),
            })
            .unwrap_err();
        assert!(matches!(err, TranslateError::TextTooLong(n) if n == MAX_TEXT_LENGTH + 1));
    }

    #[test]
    fn a_plain_ok_body_names_the_retired_service() {
        let err = parse_chat_response("OK\r\n", "m").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("retired"), "{msg}");
        assert!(msg.contains("OK"), "{msg}");
    }

    #[test]
    fn a_non_json_body_shows_what_arrived() {
        let err = parse_chat_response("<html>bad gateway</html>", "m").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("not JSON"), "{msg}");
        assert!(msg.contains("bad gateway"), "{msg}");
    }

    #[test]
    fn a_length_cut_answer_is_an_error_not_a_translation() {
        let body =
            r#"{"choices":[{"message":{"content":"نصفه"},"finish_reason":"length"}],"model":"m"}"#;
        let err = parse_chat_response(body, "m").unwrap_err();
        assert!(err.to_string().contains("cut off"), "{err}");
    }

    #[test]
    fn key_info_reads_the_wrapped_body() {
        let info = parse_key(
            r#"{"data":{"is_free_tier":true,"limit_remaining":0,
                "free_model_daily_requests":{"used":3,"limit":50,"remaining":47}}}"#,
        );
        assert!(info.is_free_tier);
        assert!(!info.has_credit());
        let daily = info.free_model_daily_requests.unwrap();
        assert_eq!((daily.used, daily.limit, daily.remaining), (3, 50, 47));
    }

    #[test]
    fn key_info_accepts_a_flat_body() {
        let info = parse_key(r#"{"is_free_tier":false,"limit_remaining":12.5}"#);
        assert!(info.has_credit());
    }

    #[test]
    fn credit_falls_back_to_the_free_tier_flag() {
        // No spend limit reported: an unpaid key has no credit, a paid key does.
        assert!(!parse_key(r#"{"is_free_tier":true}"#).has_credit());
        assert!(parse_key(r#"{"is_free_tier":false}"#).has_credit());
        // A reported zero beats the flag.
        assert!(!parse_key(r#"{"is_free_tier":false,"limit_remaining":0}"#).has_credit());
    }
}
