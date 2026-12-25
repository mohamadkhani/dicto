//! Text-to-speech for arbitrary text.
//!
//! Two backends:
//! 1. **AI TTS** — an OpenAI-compatible `/audio/speech` endpoint (OpenAI,
//!    Groq, OpenRouter, local servers). Used when [`TtsSettings::enabled`]
//!    is set and fully configured. Higher quality, natural voices.
//! 2. **Platform TTS** — shells out to the OS TTS (`espeak-ng` on Linux,
//!    `say` on macOS, PowerShell `System.Speech` on Windows). Always
//!    available as a fallback; needs no configuration or network.
//!
//! Both backends play through `rodio` so we share the audio backend with the
//! rest of the app (`audio.rs`).

use std::io::Cursor;
use std::process::Command;
use std::thread;

use mdict_rs::settings::TtsSettings;
use tracing::{info, warn};

/// Speak `text` using the AI TTS client if configured, else the platform TTS.///
/// `lang_hint` is an optional BCP-47 tag (e.g. `"fa"`, `"en"`) used to pick a
/// voice when the provider/platform supports it. It is best-effort.
///
/// Runs on a background thread so the UI never blocks on the HTTP request or
/// audio decoding.
#[allow(dead_code)]
pub fn speak(text: &str, lang_hint: Option<&str>, tts: Option<&TtsSettings>) {
    if text.trim().is_empty() {
        return;
    }
    let text = text.to_string();
    let lang = lang_hint.map(str::to_string);
    let tts = tts.cloned();
    thread::spawn(move || {
        if let Err(e) = speak_blocking(&text, lang.as_deref(), tts.as_ref()) {
            warn!("tts: playback failed: {e}");
        }
    });
}

/// Synthesize `text` to an in-memory audio buffer (MP3/WAV bytes) without
/// playing. Tries the AI TTS endpoint when configured, else platform TTS.
/// Exposed so the playback controller can fetch bytes on a background task and
/// own the decode + play lifecycle (pause/seek/replay).
pub(crate) fn synthesize_bytes(
    text: &str,
    lang_hint: Option<&str>,
    tts: Option<&TtsSettings>,
) -> anyhow::Result<Vec<u8>> {
    // An English-only voice reading Persian text is worse than the system
    // voice, so the language check comes before the AI attempt.
    if let Some(tts) =
        tts.filter(|t| t.enabled && !t.api_key.is_empty() && ai_voice_speaks(lang_hint, t))
    {
        match AiTtsClient::new(tts).synthesize(text, lang_hint) {
            Ok(bytes) => {
                info!(model = %tts.model, voice = %tts.voice, "tts: synthesized via AI");
                return Ok(bytes);
            }
            Err(e) => {
                // Fall through to platform TTS — don't leave the user silent.
                warn!(error = %e, "tts: AI TTS failed, falling back to platform TTS");
            }
        }
    }
    synthesize_platform(text, lang_hint)
}

#[allow(dead_code)]
fn speak_blocking(
    text: &str,
    lang_hint: Option<&str>,
    tts: Option<&TtsSettings>,
) -> anyhow::Result<()> {
    let bytes = synthesize_bytes(text, lang_hint, tts)?;
    play_bytes(&bytes)
}

// ---------------------------------------------------------------------------
// AI TTS (OpenAI-compatible /audio/speech)
// ---------------------------------------------------------------------------

/// Whether the configured AI voice can be trusted for this language.
///
/// Providers describe voices, not languages, so there is no general answer.
/// The one fact the app already documents is that OpenRouter's free voices
/// are English-only (`settings::free::FREE_TTS_MODELS`): sending Persian text
/// to them produces a mangled English reading, which is worse than the
/// platform voice. For those, the Persian side falls back to the system
/// voice; every other combination stays on the AI voice.
pub fn ai_voice_speaks(lang_hint: Option<&str>, tts: &TtsSettings) -> bool {
    let primary = lang_hint
        .map(|lang| lang.split('-').next().unwrap_or(lang))
        .unwrap_or("");
    if primary != "fa" {
        return true;
    }
    !mdict_rs::settings::free::FREE_TTS_MODELS.contains(&tts.model.as_str())
}

/// Client for an OpenAI-compatible text-to-speech endpoint.
///
/// Mirrors the blocking-`reqwest` pattern used by the translation clients in
/// the `dicto-translate` crate.
struct AiTtsClient {
    client: reqwest::blocking::Client,
    api_key: String,
    endpoint: String,
    model: String,
    voice: String,
}

impl AiTtsClient {
    fn new(tts: &TtsSettings) -> Self {
        // Trim a trailing slash so `{base}/audio/speech` always joins cleanly.
        let base = tts.api_base_url.trim_end_matches('/').to_string();
        let endpoint = format!("{base}/audio/speech");
        Self {
            client: reqwest::blocking::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .expect("failed to build tts reqwest client"),
            api_key: tts.api_key.clone(),
            endpoint,
            model: if tts.model.is_empty() {
                "gpt-4o-mini-tts".to_string()
            } else {
                tts.model.clone()
            },
            // Empty means "the model's own default" (see the OpenRouter
            // preset): `speech_body` then leaves `voice` out entirely.
            voice: tts.voice.trim().to_string(),
        }
    }

    /// POST the text to `/audio/speech` and return the raw audio bytes.
    /// MP3 is requested because rodio decodes it everywhere; the one model
    /// that only emits PCM16 (`gemini-3.1-flash-tts-preview`) answers with
    /// headerless samples, so those get a WAV header before playback.
    fn synthesize(&self, text: &str, lang_hint: Option<&str>) -> anyhow::Result<Vec<u8>> {
        let body = speech_body(&self.model, &self.voice, lang_hint, text);
        let resp = self
            .client
            .post(&self.endpoint)
            .bearer_auth(&self.api_key)
            .header("Content-Type", "application/json")
            .json(&body)
            .send()?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().unwrap_or_default();
            anyhow::bail!("tts: API error {status}: {body}");
        }
        let bytes = resp.bytes()?.to_vec();
        if bytes.is_empty() {
            anyhow::bail!("tts: API returned empty audio");
        }
        Ok(if is_pcm_only_model(&self.model) {
            wav_from_pcm16(&bytes, PCM_SAMPLE_RATE, PCM_CHANNELS)
        } else {
            bytes
        })
    }
}

/// Gemini's native TTS models are reachable through the same
/// `/audio/speech` route, but they take a voice **object**
/// (`{"name": …, "languageCode": …}`) rather than a bare voice name, and the
/// `languageCode` has to match the text being spoken.
///
/// The shape is the one Gemini's own TTS API documents for its prebuilt
/// voices.
fn is_gemini_tts(model: &str) -> bool {
    let lower = model.to_lowercase();
    lower.contains("gemini") && lower.contains("tts")
}

/// `gemini-3.1-flash-tts-preview` is the only speech model that rejects MP3:
/// it returns raw PCM16 (24 kHz, mono) and must be asked for `pcm`.
fn is_pcm_only_model(model: &str) -> bool {
    model.to_lowercase().contains("gemini-3.1-flash-tts")
}

/// Gemini emits headerless PCM16 at 24 kHz mono.
const PCM_SAMPLE_RATE: u32 = 24_000;
const PCM_CHANNELS: u16 = 1;

/// The `/audio/speech` request body.
///
/// Kept separate from the HTTP call so the shape can be asserted in tests:
/// Gemini needs a voice object with a language code, every other
/// OpenAI-compatible provider gets the plain voice string it documents. An
/// empty voice is left out of the body so the model uses its own default:
/// a made-up name like `"alloy"` is rejected by providers that only accept
/// their own voices (the free OpenRouter speech models), and the playback
/// then silently falls back to the system voice.
fn speech_body(
    model: &str,
    voice: &str,
    lang_hint: Option<&str>,
    input: &str,
) -> serde_json::Value {
    let response_format = if is_pcm_only_model(model) {
        "pcm"
    } else {
        "mp3"
    };
    let mut body = serde_json::json!({
        "model": model,
        "input": input,
        "response_format": response_format,
    });
    // Empty means "the model's own default" (see the OpenRouter preset).
    let voice = voice.trim();
    if !voice.is_empty() {
        // Gemini's native TTS models take a voice object `{name, languageCode}`
        // instead of a bare name, and the language code has to match the
        // text; every other provider gets the plain voice string.
        body["voice"] = if is_gemini_tts(model) {
            serde_json::json!({
                "name": voice,
                "languageCode": language_code(lang_hint),
            })
        } else {
            serde_json::json!(voice)
        };
    }
    body
}

/// BCP-47 `languageCode` for the text being spoken.
///
/// The popup hands us a bare ISO-639-1 tag (`"fa"`, `"en"`), because that is
/// what the platform voices want; Gemini wants a regional tag. A hint that
/// already carries a region is passed through untouched, and an unknown
/// language falls back to `en-US` — Gemini detects the spoken language on its
/// own, so the code only needs to pair the voice with it.
fn language_code(lang_hint: Option<&str>) -> String {
    let Some(hint) = lang_hint.map(str::trim).filter(|h| !h.is_empty()) else {
        return "en-US".to_string();
    };
    if hint.len() >= 5 && hint.contains('-') {
        return hint.to_string();
    }
    let mapped = match hint.to_lowercase().as_str() {
        "fa" => "fa-IR",
        "en" => "en-US",
        "ar" => "ar-EG",
        "bn" => "bn-BD",
        "de" => "de-DE",
        "es" => "es-ES",
        "fr" => "fr-FR",
        "hi" => "hi-IN",
        "id" => "id-ID",
        "it" => "it-IT",
        "ja" => "ja-JP",
        "ko" => "ko-KR",
        "mr" => "mr-IN",
        "nl" => "nl-NL",
        "pl" => "pl-PL",
        "pt" => "pt-BR",
        "ro" => "ro-RO",
        "ru" => "ru-RU",
        "ta" => "ta-IN",
        "te" => "te-IN",
        "th" => "th-TH",
        "tr" => "tr-TR",
        "uk" => "uk-UA",
        "vi" => "vi-VN",
        "zh" => "cmn-CN",
        _ => "en-US",
    };
    mapped.to_string()
}

/// Wrap headerless 16-bit PCM in a RIFF/WAVE header so `rodio` can decode it.
fn wav_from_pcm16(pcm: &[u8], sample_rate: u32, channels: u16) -> Vec<u8> {
    const HEADER_LEN: usize = 44;
    let block_align = channels * 2;
    let byte_rate = sample_rate * u32::from(block_align);
    let data_len = u32::try_from(pcm.len()).unwrap_or(u32::MAX);

    let mut wav = Vec::with_capacity(HEADER_LEN + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(pcm);
    wav
}

/// Verify the AI TTS configuration by synthesizing one short clip without
/// playing it. Returns the clip size on success. Used by the settings
/// tab's [Test] button to catch wrong keys/URLs at configuration time.
pub fn test_synthesis(tts: &TtsSettings) -> anyhow::Result<usize> {
    let bytes = AiTtsClient::new(tts).synthesize("This is a test.", None)?;
    Ok(bytes.len())
}

// ---------------------------------------------------------------------------
// Platform TTS fallback
// ---------------------------------------------------------------------------

fn synthesize_platform(text: &str, lang_hint: Option<&str>) -> anyhow::Result<Vec<u8>> {
    #[cfg(target_os = "linux")]
    {
        synthesize_linux(text, lang_hint)
    }
    #[cfg(target_os = "macos")]
    {
        return synthesize_macos(text, lang_hint);
    }
    #[cfg(target_os = "windows")]
    {
        return synthesize_windows(text, lang_hint);
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        anyhow::bail!("tts: unsupported platform");
    }
}

#[cfg(target_os = "linux")]
fn synthesize_linux(text: &str, lang_hint: Option<&str>) -> anyhow::Result<Vec<u8>> {
    for cmd in ["espeak-ng", "espeak"] {
        if Command::new(cmd).arg("--version").output().is_err() {
            continue;
        }
        let mut command = Command::new(cmd);
        command.arg("--stdout");
        if let Some(lang) = lang_hint {
            let primary = lang.split('-').next().unwrap_or(lang);
            command.args(["-v", primary]);
        }
        command.arg(text);
        let output = command.output()?;
        if !output.status.success() || output.stdout.is_empty() {
            anyhow::bail!(
                "tts: {cmd} produced no audio: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        return Ok(output.stdout);
    }
    anyhow::bail!("tts: neither espeak-ng nor espeak is installed")
}

#[cfg(target_os = "macos")]
fn synthesize_macos(text: &str, lang_hint: Option<&str>) -> anyhow::Result<Vec<u8>> {
    let mut command = Command::new("say");
    command.args(["--data-format=LEF32@22050", "--output=-"]);
    if let Some(lang) = lang_hint {
        let primary = lang.split('-').next().unwrap_or(lang);
        command.args(["-v", primary]);
    }
    command.arg(text);
    let output = command.output()?;
    if output.stdout.is_empty() {
        anyhow::bail!("tts: say produced no audio");
    }
    Ok(output.stdout)
}

#[cfg(target_os = "windows")]
fn synthesize_windows(text: &str, _lang_hint: Option<&str>) -> anyhow::Result<Vec<u8>> {
    let tmp = std::env::temp_dir().join(format!("dicto-tts-{}.wav", std::process::id()));
    let script = format!(
        r#"Add-Type -AssemblyName System.Speech; \
         $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
         $s.SetOutputToWaveFile('{}'); $s.Speak(''' + {} + '''); $s.Dispose()"#,
        tmp.display(),
        text.replace('\'', "''")
    );
    let status = Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .status()?;
    if !status.success() {
        anyhow::bail!("tts: powershell speech failed");
    }
    let bytes = std::fs::read(&tmp)?;
    let _ = std::fs::remove_file(&tmp);
    Ok(bytes)
}

/// Decode and play an in-memory audio buffer through rodio (mirrors
/// `audio::try_play_buffer` but without the telemetry / fallback paths).
#[allow(dead_code)]
fn play_bytes(bytes: &[u8]) -> anyhow::Result<()> {
    let (_stream, handle) = rodio::OutputStream::try_default()
        .map_err(|e| anyhow::anyhow!("no default audio output: {e}"))?;
    let sink = rodio::Sink::try_new(&handle).map_err(|e| anyhow::anyhow!("sink: {e}"))?;
    let decoder = rodio::Decoder::new(Cursor::new(bytes.to_vec()))
        .map_err(|e| anyhow::anyhow!("decode: {e}"))?;
    sink.append(decoder);
    sink.sleep_until_end();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tts_with_model(model: &str) -> TtsSettings {
        TtsSettings {
            enabled: true,
            api_key: "sk-1".into(),
            model: model.into(),
            ..TtsSettings::default()
        }
    }

    #[test]
    fn english_voices_are_used_for_every_language_except_known_gaps() {
        let tts = tts_with_model("gemini-3.8-flash-lite-tts");
        assert!(ai_voice_speaks(Some("en"), &tts));
        assert!(ai_voice_speaks(Some("fa"), &tts));
        assert!(ai_voice_speaks(None, &tts));
    }

    #[test]
    fn an_english_only_free_voice_falls_back_for_persian() {
        let model = mdict_rs::settings::free::FREE_TTS_MODELS[0];
        let tts = tts_with_model(model);
        assert!(ai_voice_speaks(Some("en"), &tts));
        assert!(ai_voice_speaks(Some("en-US"), &tts));
        assert!(!ai_voice_speaks(Some("fa"), &tts));
        assert!(!ai_voice_speaks(Some("fa-IR"), &tts));
    }

    #[test]
    fn gemini_voices_are_sent_as_an_object_with_a_language_code() {
        let body = speech_body("google/gemini-3.8-flash-tts", "Zephyr", Some("fa"), "سلام");
        assert_eq!(body["voice"]["name"], "Zephyr");
        assert_eq!(body["voice"]["languageCode"], "fa-IR");
        assert_eq!(body["response_format"], "mp3");
    }

    #[test]
    fn other_providers_keep_the_plain_voice_string() {
        let body = speech_body("gpt-audio-1.5", "coral", Some("fa"), "سلام");
        assert_eq!(body["voice"], "coral");
        assert_eq!(body["response_format"], "mp3");
    }

    #[test]
    fn an_empty_voice_is_omitted_so_the_model_uses_its_default() {
        // OpenRouter's free speech models have their own voices: sending a
        // made-up "alloy" makes them reject the request.
        for model in [
            "fish-audio/s2.1-pro-free:free",
            "heygen/heygen-voice-1-turbo:free",
        ] {
            let body = speech_body(model, "", Some("en"), "Hello");
            assert!(body.get("voice").is_none(), "{model}: {body}");
            assert_eq!(body["model"], model);
            assert_eq!(body["input"], "Hello");
        }
        // Gemini formats its voice as an object; with no voice there is
        // nothing to format, so it is left out too.
        let body = speech_body("google/gemini-3.8-flash-tts", "", Some("en"), "Hello");
        assert!(body.get("voice").is_none(), "{body}");
        let body = speech_body("gpt-audio-1.5", "   ", None, "Hello");
        assert!(body.get("voice").is_none(), "{body}");
    }

    #[test]
    fn the_client_trims_the_configured_voice_and_keeps_an_empty_one_empty() {
        let tts = TtsSettings {
            voice: "  ".into(),
            model: "fish-audio/s2.1-pro-free:free".into(),
            ..TtsSettings::default()
        };
        assert!(AiTtsClient::new(&tts).voice.is_empty());
        let tts = TtsSettings {
            voice: " coral ".into(),
            ..TtsSettings::default()
        };
        assert_eq!(AiTtsClient::new(&tts).voice, "coral");
    }

    #[test]
    fn a_regional_hint_is_passed_through_untouched() {
        assert_eq!(language_code(Some("en-GB")), "en-GB");
        assert_eq!(language_code(Some("fa")), "fa-IR");
        assert_eq!(language_code(Some("")), "en-US");
        assert_eq!(language_code(None), "en-US");
        assert_eq!(language_code(Some("xx")), "en-US");
    }

    #[test]
    fn the_31_preview_model_asks_for_pcm() {
        let body = speech_body(
            "google/gemini-3.1-flash-tts-preview",
            "Zephyr",
            Some("en"),
            "hi",
        );
        assert_eq!(body["response_format"], "pcm");
        assert_eq!(body["voice"]["languageCode"], "en-US");
    }

    #[test]
    fn pcm_bytes_are_wrapped_in_a_decodable_wav_header() {
        let pcm = vec![0u8; 48];
        let wav = wav_from_pcm16(&pcm, PCM_SAMPLE_RATE, PCM_CHANNELS);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 36 + 48);
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 24_000);
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 48);
        assert_eq!(wav.len(), 44 + pcm.len());
    }
}
