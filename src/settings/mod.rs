//! User-editable settings persisted to `~/.config/mdict-dict/settings.toml`.
//!
//! Tracks the list of MDX dictionaries (path + enabled flag) in the order
//! the user wants them queried. New `.mdx` files dropped into the mdict
//! directory get appended (enabled by default); removed files are dropped
//! on next save.

use std::fs;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::config::{APP_NAME, discover_mdx_files};

pub mod free;
pub mod providers;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub dictionaries: Vec<DictEntry>,
    /// Telemetry opt-in state. Stored here so it persists in settings.toml
    /// without coupling this crate to any analytics dependency.
    #[serde(default)]
    pub telemetry_consent: TelemetryConsent,
    /// Anonymous installation id (UUID v4), generated once on first launch.
    /// Local-only; identifies an installation, never a person.
    #[serde(default)]
    pub installation_id: Option<String>,
    /// Quick Translate feature: global hotkey + LLM translation settings.
    /// Stored in the core crate as plain data so the GPUI app and
    /// `dicto-translate` crate both have access without circular deps.
    #[serde(default)]
    pub quick_translate: QuickTranslateSettings,
    /// Word Lookup feature: global hotkey + local dictionary popup settings.
    /// Same plain-data placement as `quick_translate`.
    #[serde(default)]
    pub word_lookup: WordLookupSettings,
    /// Automatically define the OS-level shortcuts for the quick actions
    /// (XDG GlobalShortcuts portal, or GNOME custom keybindings when the
    /// portal is unavailable). Default on — the user should not have to
    /// create shortcuts by hand.
    #[serde(default = "default_auto_shortcuts")]
    pub auto_shortcuts: bool,
    /// User dismissed the "install Window Calls" hint (GNOME Wayland popup
    /// placement). Persisted so it is shown at most once per decision.
    #[serde(default)]
    pub window_calls_hint_dismissed: bool,
    /// User dismissed the "configure Quick Translate AI" hint banner.
    /// Persisted so it is shown at most once per decision.
    #[serde(default)]
    pub ai_setup_hint_dismissed: bool,
    /// User dismissed the "enable Word Lookup" nudge banner.
    /// Persisted so it is shown at most once per decision.
    #[serde(default)]
    pub word_lookup_hint_dismissed: bool,
    /// User dismissed the "start in tray at login" nudge banner.
    /// Persisted so it is shown at most once per decision. NOTE: the
    /// feature's own state is NOT stored here — it is read from "does the
    /// OS autostart entry exist" (see `dicto::autostart`).
    #[serde(default)]
    pub start_in_tray_hint_dismissed: bool,
}

impl Default for Settings {
    /// Manual impl because `auto_shortcuts` defaults to ON — the derived
    /// `Default` would give `false` for the bool.
    fn default() -> Self {
        Self {
            dictionaries: Vec::new(),
            telemetry_consent: TelemetryConsent::default(),
            installation_id: None,
            quick_translate: QuickTranslateSettings::default(),
            word_lookup: WordLookupSettings::default(),
            auto_shortcuts: default_auto_shortcuts(),
            window_calls_hint_dismissed: false,
            ai_setup_hint_dismissed: false,
            word_lookup_hint_dismissed: false,
            start_in_tray_hint_dismissed: false,
        }
    }
}

fn default_auto_shortcuts() -> bool {
    true
}

/// Three-state telemetry consent, persisted in settings.toml.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryConsent {
    /// Never shown the consent prompt yet → app shows it on launch.
    #[default]
    Undecided,
    /// User opted in → anonymous usage events are sent.
    OptedIn,
    /// User declined → nothing is sent, ever, until they re-enable.
    OptedOut,
}

/// Quick Translate feature settings.
///
/// Controls the global hotkey, LLM provider configuration, and target
/// language for the selection-translation popup. Stored here in the core
/// crate as plain data so both the GPUI UI and the `dicto-translate`
/// crate can use them without circular dependencies.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuickTranslateSettings {
    /// Whether the quick-translate feature is enabled.
    #[serde(default)]
    pub enabled: bool,
    /// Hotkey string in "Mod+Mod+Key" format, e.g. "Ctrl+Alt+D".
    #[serde(default = "default_hotkey")]
    pub hotkey: String,
    /// Which LLM provider to use. Always `OpenAiCompatible` — the variant
    /// exists for old-settings parse compatibility only.
    #[serde(default)]
    pub llm_provider: LlmProvider,
    /// API key for the configured LLM provider.
    /// Stored in plaintext; future work may move to OS keyring.
    #[serde(default)]
    pub api_key: String,
    /// Base URL for the API, e.g. "https://api.openai.com/v1". Required.
    #[serde(default)]
    pub api_base_url: String,
    /// Model name, e.g. "claude-sonnet-4-6" or "gpt-4o-mini".
    #[serde(default = "default_model")]
    pub model: String,
    /// Offer only free models in the translation picker.
    ///
    /// The setting starts on, so a key with no credit works out of the box.
    /// A key that has credit can turn it off, but a key without credit stays
    /// on free models regardless — a paid model would answer 402. The voice
    /// picker has its own switch in [`TtsSettings::free_only`].
    #[serde(default = "default_true")]
    pub free_only: bool,
    /// Target language for translation, e.g. "English", "Persian".
    #[serde(default = "default_target_lang")]
    pub target_lang: String,
    /// Text-to-speech settings for the popup's Speak button.
    #[serde(default)]
    pub tts: TtsSettings,
}

impl QuickTranslateSettings {
    /// Whether the AI provider is fully configured: a base URL and, unless
    /// the endpoint is local, a key. Shared by the state and the setup
    /// wizard so "is this step still needed?" has one answer.
    pub fn is_ready(&self) -> bool {
        !self.api_base_url.trim().is_empty()
            && (!self.api_key.is_empty() || providers::is_local_url(&self.api_base_url))
    }
}

impl Default for QuickTranslateSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            hotkey: default_hotkey(),
            llm_provider: LlmProvider::default(),
            api_key: String::new(),
            api_base_url: String::new(),
            model: default_model(),
            free_only: true,
            target_lang: default_target_lang(),
            tts: TtsSettings::default(),
        }
    }
}

/// Word Lookup feature settings.
///
/// Controls the global hotkey (and enable flag) for the quick dictionary
/// lookup popup: select a word anywhere, press the hotkey, and a small
/// popup shows the local-dictionary definition. Lookups always run against
/// the local MDict dictionaries — no network, no API key.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WordLookupSettings {
    /// Whether the word-lookup feature is enabled.
    #[serde(default)]
    pub enabled: bool,
    /// Hotkey string in "Mod+Mod+Key" format, e.g. "Ctrl+Alt+W".
    #[serde(default = "default_lookup_hotkey")]
    pub hotkey: String,
}

impl Default for WordLookupSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            hotkey: default_lookup_hotkey(),
        }
    }
}

fn default_lookup_hotkey() -> String {
    "Ctrl+Alt+W".to_string()
}

/// Text-to-speech settings.
///
/// When `enabled`, the popup's Speak button synthesizes speech via an
/// OpenAI-compatible `/audio/speech` endpoint (OpenAI, Groq, OpenRouter,
/// local servers). When disabled, it falls back to the platform TTS
/// (espeak-ng on Linux).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsSettings {
    /// Use the AI TTS API instead of the platform TTS.
    #[serde(default)]
    pub enabled: bool,
    /// API key for the TTS provider.
    #[serde(default)]
    pub api_key: String,
    /// Base URL, e.g. "https://api.openai.com/v1".
    #[serde(default = "default_tts_base_url")]
    pub api_base_url: String,
    /// TTS model, e.g. "gpt-4o-mini-tts" or "tts-1".
    #[serde(default = "default_tts_model")]
    pub model: String,
    /// Offer only free models in the voice picker. Same rule as the
    /// translation switch: separate, because the two pickers are separate.
    #[serde(default = "default_true")]
    pub free_only: bool,
    /// Voice name, e.g. "alloy", "nova", "shimmer".
    #[serde(default = "default_tts_voice")]
    pub voice: String,
}

impl Default for TtsSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            api_key: String::new(),
            api_base_url: default_tts_base_url(),
            model: default_tts_model(),
            free_only: true,
            voice: default_tts_voice(),
        }
    }
}

fn default_tts_base_url() -> String {
    "https://api.openai.com/v1".to_string()
}

fn default_tts_model() -> String {
    "gpt-4o-mini-tts".to_string()
}

fn default_tts_voice() -> String {
    "alloy".to_string()
}

fn default_hotkey() -> String {
    "Ctrl+Alt+D".to_string()
}

fn default_model() -> String {
    "gpt-4o-mini".to_string()
}

fn default_target_lang() -> String {
    "English".to_string()
}

/// LLM provider for AI-powered translation.
///
/// Only OpenAI-compatible endpoints are supported. The `Anthropic` variant
/// is kept solely so settings.toml files written by older versions still
/// parse; on load it is coerced to [`LlmProvider::OpenAiCompatible`] (see
/// `load_from_disk`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LlmProvider {
    /// Kept for old-settings parse compatibility; coerced on load.
    Anthropic,
    /// Any OpenAI-compatible endpoint (OpenAI, OpenRouter, Groq, z.ai,
    /// Ollama, llama.cpp, vLLM…).
    #[default]
    OpenAiCompatible,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictEntry {
    pub path: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// User-chosen short name for tab titles. Empty string means "auto-generate".
    #[serde(default)]
    pub short_name: String,
}

fn default_enabled() -> bool {
    true
}

/// Serde default for switches that start on, such as the free-model
/// filters.
fn default_true() -> bool {
    true
}

pub fn settings_path() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from(".config"));
    base.join(APP_NAME).join("settings.toml")
}

fn load_from_disk() -> Settings {
    let path = settings_path();
    if !path.exists() {
        return Settings::default();
    }
    match fs::read_to_string(&path) {
        Ok(s) => match toml::from_str(&s) {
            Ok(mut parsed) => {
                migrate(&mut parsed);
                parsed
            }
            Err(e) => {
                warn!("settings: parse failed ({e}); using defaults");
                Settings::default()
            }
        },
        Err(e) => {
            warn!("settings: read failed ({e}); using defaults");
            Settings::default()
        }
    }
}

/// One-time migrations for settings written by older versions. Currently:
/// coerce the removed Anthropic provider to OpenAI-compatible, give it the
/// OpenAI base URL when the file has none (Anthropic used a different
/// endpoint, so the old base URL — if any — would be wrong anyway), and move
/// an OpenRouter base URL off the OpenAI placeholder model, which OpenRouter
/// does not serve.
fn migrate(s: &mut Settings) {
    let qt = &mut s.quick_translate;
    if qt.llm_provider == LlmProvider::Anthropic {
        qt.llm_provider = LlmProvider::OpenAiCompatible;
        if qt.api_base_url.is_empty() {
            qt.api_base_url = "https://api.openai.com/v1".to_string();
        }
    }
    // GitHub Models was retired in 2026 and its host now answers 200 "OK"
    // to every request, so a settings file still pointing there can never
    // work. Move it to OpenRouter's free tier; the old key belonged to
    // GitHub and is cleared so the first Test explains what is missing
    // instead of sending a GitHub token to OpenRouter.
    if qt
        .api_base_url
        .trim()
        .trim_end_matches('/')
        .eq_ignore_ascii_case(RETIRED_GITHUB_MODELS)
    {
        // A key that was already pasted there may belong to OpenRouter (it
        // starts with `sk-or-`); keep it. A GitHub token cannot work on the
        // new endpoint, so it is dropped.
        let keep_key = is_openrouter_key(&qt.api_key);
        qt.api_base_url = free::OPENROUTER_BASE_URL.to_string();
        if !keep_key {
            qt.api_key.clear();
        }
        qt.model = free::FREE_TEXT_MODELS[0].to_string();
        let voice = qt.tts.api_base_url.trim().trim_end_matches('/');
        if voice.is_empty() || voice.eq_ignore_ascii_case(RETIRED_GITHUB_MODELS) {
            let keep_voice_key = is_openrouter_key(&qt.tts.api_key);
            qt.tts.api_base_url = free::OPENROUTER_BASE_URL.to_string();
            if !keep_voice_key {
                qt.tts.api_key.clear();
            }
            qt.tts.model = free::FREE_TTS_MODELS[0].to_string();
        }
    }
    let placeholder = qt.model.is_empty() || qt.model == "gpt-4o-mini";
    if placeholder && free::is_openrouter(&qt.api_base_url) {
        qt.model = free::default_text_model_for(&qt.api_base_url).to_string();
    }
}

/// The retired GitHub Models base URL that older settings files may hold.
const RETIRED_GITHUB_MODELS: &str = "https://models.github.ai/inference";

/// OpenRouter keys carry this prefix; anything else on the retired endpoint
/// (a GitHub token) cannot be used there.
fn is_openrouter_key(key: &str) -> bool {
    key.trim_start().starts_with("sk-or-")
}

/// Reconcile a stored settings list with what's currently on disk:
/// new files get appended (enabled by default), missing files dropped.
fn merge_with_disk(mut s: Settings) -> Settings {
    let on_disk = discover_mdx_files();
    let known: std::collections::HashSet<String> = on_disk.iter().cloned().collect();

    s.dictionaries.retain(|d| known.contains(&d.path));

    let mut existing: std::collections::HashSet<String> =
        s.dictionaries.iter().map(|d| d.path.clone()).collect();
    for path in on_disk {
        if !existing.contains(&path) {
            s.dictionaries.push(DictEntry {
                path: path.clone(),
                enabled: true,
                short_name: String::new(),
            });
            existing.insert(path);
        }
    }
    s
}

static SETTINGS: LazyLock<RwLock<Settings>> = LazyLock::new(|| {
    let merged = merge_with_disk(load_from_disk());
    if let Err(e) = save(&merged) {
        warn!("settings: initial save failed: {e}");
    }
    RwLock::new(merged)
});

pub fn current() -> Settings {
    SETTINGS.read().unwrap().clone()
}

/// Replace the settings on disk and in memory. Caller is responsible for
/// telling the rest of the system to react (re-index, rebuild pools).
pub fn update(new: Settings) -> anyhow::Result<()> {
    replace(&SETTINGS, new, save)
}

/// Shared body of [`update`]: write through `persist` first, and only then
/// swap the in-memory cache. A failed write leaves memory matching the disk.
fn replace(
    cache: &RwLock<Settings>,
    new: Settings,
    persist: impl FnOnce(&Settings) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let cleaned = merge_with_disk(new);
    persist(&cleaned)?;
    *cache.write().unwrap() = cleaned;
    Ok(())
}

/// Persist only the telemetry consent, preserving every other field.
/// Returns the newly saved settings so the caller can re-init telemetry
/// without a separate read.
pub fn update_consent(consent: TelemetryConsent) -> anyhow::Result<Settings> {
    let mut current = current();
    current.telemetry_consent = consent;
    // Bypass merge_with_disk — consent has nothing to do with the dict list,
    // and merging could reorder/drop entries based on disk state.
    save(&current)?;
    *SETTINGS.write().unwrap() = current.clone();
    Ok(current)
}

/// Persist the "install Window Calls" hint dismissal, preserving every
/// other field (same pattern as [`update_consent`]).
pub fn set_window_calls_hint_dismissed(dismissed: bool) -> anyhow::Result<()> {
    let mut current = current();
    if current.window_calls_hint_dismissed == dismissed {
        return Ok(());
    }
    current.window_calls_hint_dismissed = dismissed;
    save(&current)?;
    *SETTINGS.write().unwrap() = current;
    Ok(())
}

/// Persist the "configure Quick Translate AI" hint dismissal, preserving
/// every other field (same pattern as [`update_consent`]).
pub fn set_ai_setup_hint_dismissed(dismissed: bool) -> anyhow::Result<()> {
    let mut current = current();
    if current.ai_setup_hint_dismissed == dismissed {
        return Ok(());
    }
    current.ai_setup_hint_dismissed = dismissed;
    save(&current)?;
    *SETTINGS.write().unwrap() = current;
    Ok(())
}

/// Persist the "enable Word Lookup" nudge dismissal, preserving every
/// other field (same pattern as [`update_consent`]).
pub fn set_word_lookup_hint_dismissed(dismissed: bool) -> anyhow::Result<()> {
    let mut current = current();
    if current.word_lookup_hint_dismissed == dismissed {
        return Ok(());
    }
    current.word_lookup_hint_dismissed = dismissed;
    save(&current)?;
    *SETTINGS.write().unwrap() = current;
    Ok(())
}

/// Persist the "start in tray at login" nudge dismissal, preserving every
/// other field (same pattern as [`update_consent`]).
pub fn set_start_in_tray_hint_dismissed(dismissed: bool) -> anyhow::Result<()> {
    let mut current = current();
    if current.start_in_tray_hint_dismissed == dismissed {
        return Ok(());
    }
    current.start_in_tray_hint_dismissed = dismissed;
    save(&current)?;
    *SETTINGS.write().unwrap() = current;
    Ok(())
}

/// Generate + persist the installation id if none exists yet. Returns the id
/// (newly generated or existing). Cheap to call every launch — it's a no-op
/// once an id is present.
pub fn ensure_installation_id() -> anyhow::Result<String> {
    let mut current = current();
    if let Some(id) = current.installation_id.clone() {
        return Ok(id);
    }
    let id = format_uuid_v4();
    current.installation_id = Some(id.clone());
    save(&current)?;
    *SETTINGS.write().unwrap() = current;
    Ok(id)
}

/// Minimal RFC 4122 v4 UUID generator without an extra dependency: 16 random
/// bytes with the v4 and variant bits set, formatted as 8-4-4-4-12.
fn format_uuid_v4() -> String {
    use rand::Rng;
    let mut rng = rand::rng();
    let mut bytes = [0u8; 16];
    rng.fill(&mut bytes);
    // Version 4
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    // Variant (RFC 4122)
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    let b = bytes;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    )
}

/// Persist settings to disk.
pub fn save(s: &Settings) -> anyhow::Result<()> {
    let path = settings_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let body = toml::to_string_pretty(s)?;
    fs::write(&path, body)?;
    info!(
        "settings: saved {} entries to {}",
        s.dictionaries.len(),
        path.display()
    );
    Ok(())
}

/// MDX paths the user wants queried, in display order.
pub fn enabled_mdx() -> Vec<String> {
    current()
        .dictionaries
        .into_iter()
        .filter(|d| d.enabled)
        .map(|d| d.path)
        .collect()
}

/// Look up a user-specified short_name override for the given MDX path.
/// Returns `None` if no override is set (meaning auto-generate).
pub fn short_name_override(mdx_path: &str) -> Option<String> {
    let s = current();
    s.dictionaries
        .iter()
        .find(|d| d.path == mdx_path)
        .and_then(|d| {
            if d.short_name.is_empty() {
                None
            } else {
                Some(d.short_name.clone())
            }
        })
}

/// MDD paths corresponding to enabled MDX entries (matched by stem).
pub fn enabled_mdd() -> Vec<String> {
    enabled_mdx()
        .into_iter()
        .map(|mdx| {
            let p = PathBuf::from(&mdx);
            p.with_extension("mdd").to_string_lossy().to_string()
        })
        .filter(|p| PathBuf::from(p).exists())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_retired_github_models_endpoint_moves_to_openrouter_free() {
        let mut s = Settings::default();
        s.quick_translate.api_base_url = "https://models.github.ai/inference".to_string();
        s.quick_translate.api_key = "github_pat_old".to_string();
        s.quick_translate.model = "openai/gpt-4.1-mini".to_string();
        s.quick_translate.tts.api_base_url = "https://models.github.ai/inference".to_string();
        s.quick_translate.tts.api_key = "github_pat_old".to_string();

        migrate(&mut s);

        assert_eq!(s.quick_translate.api_base_url, free::OPENROUTER_BASE_URL);
        assert!(s.quick_translate.api_key.is_empty());
        assert_eq!(s.quick_translate.model, free::FREE_TEXT_MODELS[0]);
        assert_eq!(
            s.quick_translate.tts.api_base_url,
            free::OPENROUTER_BASE_URL
        );
        assert!(s.quick_translate.tts.api_key.is_empty());
        assert_eq!(s.quick_translate.tts.model, free::FREE_TTS_MODELS[0]);
    }

    #[test]
    fn a_github_endpoint_holding_an_openrouter_key_keeps_the_key() {
        let mut s = Settings::default();
        s.quick_translate.api_base_url = "https://models.github.ai/inference".to_string();
        s.quick_translate.api_key = "sk-or-v1-abc".to_string();

        migrate(&mut s);

        assert_eq!(s.quick_translate.api_base_url, free::OPENROUTER_BASE_URL);
        assert_eq!(s.quick_translate.api_key, "sk-or-v1-abc");
        assert_eq!(s.quick_translate.model, free::FREE_TEXT_MODELS[0]);
    }

    #[test]
    fn update_writes_the_file_before_it_replaces_the_cache() {
        let cache = RwLock::new(Settings::default());
        let mut next = Settings::default();
        next.quick_translate.api_key = "sk-or-new".to_string();
        next.telemetry_consent = TelemetryConsent::OptedIn;

        let mut persisted = None;
        replace(&cache, next, |cleaned| {
            persisted = Some(cleaned.clone());
            Ok(())
        })
        .unwrap();

        // The exact cleaned settings reached the writer...
        let persisted = persisted.expect("persist called");
        assert_eq!(persisted.quick_translate.api_key, "sk-or-new");
        assert_eq!(persisted.telemetry_consent, TelemetryConsent::OptedIn);
        // ...and memory now holds them, so a later update_consent-style read
        // of `current()` keeps the fresh key and consent.
        let cached = cache.read().unwrap().clone();
        assert_eq!(cached.quick_translate.api_key, "sk-or-new");
        assert_eq!(cached.telemetry_consent, TelemetryConsent::OptedIn);
    }

    #[test]
    fn a_failed_write_leaves_the_cache_untouched() {
        let mut initial = Settings::default();
        initial.quick_translate.api_key = "sk-or-kept".to_string();
        let cache = RwLock::new(initial);

        let mut next = Settings::default();
        next.quick_translate.api_key = "sk-or-lost".to_string();
        let err = replace(&cache, next, |_| anyhow::bail!("disk full")).unwrap_err();
        assert!(err.to_string().contains("disk full"));
        assert_eq!(cache.read().unwrap().quick_translate.api_key, "sk-or-kept");
    }

    #[test]
    fn a_separate_voice_endpoint_is_left_alone_by_the_github_migration() {
        let mut s = Settings::default();
        s.quick_translate.api_base_url = "https://models.github.ai/inference".to_string();
        s.quick_translate.tts.api_base_url = "https://voice.example/v1".to_string();
        s.quick_translate.tts.api_key = "voice-key".to_string();

        migrate(&mut s);

        assert_eq!(s.quick_translate.api_base_url, free::OPENROUTER_BASE_URL);
        assert_eq!(
            s.quick_translate.tts.api_base_url,
            "https://voice.example/v1"
        );
        assert_eq!(s.quick_translate.tts.api_key, "voice-key");
    }
}
