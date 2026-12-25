//! Option catalogs for the Quick Translate settings UI.
//!
//! Translation and TTS models are NOT hardcoded here: both pickers load
//! their catalogs live from the endpoint's `/models` API
//! (`dicto_translate::openai::list_models` / `list_tts_models`), filtered
//! to chat-capable and speech-capable models respectively. A user's current
//! setting always stays visible in its picker as a "Custom: …" entry.
//!
//! The one exception is [`OPENAI_TTS_MODELS`]: a fallback list used when an
//! endpoint serves TTS models without listing them in /models (OpenRouter
//! does exactly that — verified 2026-10). The persisted settings
//! (`QuickTranslateSettings` / `TtsSettings`) stay as plain strings; this
//! module only constrains *which* strings the UI offers.

use crate::state::QtKeyTest;

// ---------------------------------------------------------------------------
// TTS: fallback models
// ---------------------------------------------------------------------------

/// Fallback TTS models shown when the endpoint's /models load finds none.
///
/// Important: some endpoints (OpenRouter) serve TTS models but exclude
/// them from /models entirely (verified 2026-10: none of OpenRouter's
/// TTS-collection models appear in /api/v1/models). This list is scraped
/// from OpenRouter's own "Text-to-Speech Models" collection plus OpenAI's
/// classic TTS models, so those endpoints stay usable.
pub const OPENAI_TTS_MODELS: &[&str] = &[
    // OpenAI
    "gpt-4o-mini-tts",
    "tts-1",
    "tts-1-hd",
    // OpenRouter TTS collection (verified 2026-10-03)
    "bytedance-seed/seed-audio-1-0",
    "canopylabs/orpheus-3b-0.1-ft",
    "deepgram/aura-2",
    "deepgram/flux-tts",
    "fish-audio/s1",
    "fish-audio/s2-pro",
    "fish-audio/s2.1-pro",
    "fish-audio/s2.1-pro-free:free",
    "google/gemini-3.1-flash-tts-preview",
    "google/gemini-3.8-flash-lite-tts",
    "google/gemini-3.8-flash-tts",
    "google/gemini-3.8-flash-tts-20260922",
    "hexgrad/kokoro-82m",
    "microsoft/mai-voice-2",
    "microsoft/mai-voice-2-flash",
    "microsoft/mai-voice-2.1",
    "microsoft/mai-voice-2.1-flash",
    "microsoft/mai-voice-2.1-20261001",
    "microsoft/mai-voice-2.1-flash-20261001",
    "minimax/speech-2.8-hd",
    "minimax/speech-2.8-turbo",
    "mistralai/voxtral-mini-tts-2603",
    "qwen/qwen-audio-3.0-tts-flash",
    "qwen/qwen-audio-3.0-tts-plus",
    "sesame/csm-1b",
    "x-ai/grok-voice-tts-1.0",
    "zyphra/zonos-v0.1-hybrid",
    "zyphra/zonos-v0.1-transformer",
];

/// Cut a model list down to free variants when that picker's "Free models
/// only" switch is on. Translation and voice each have their own switch.
///
/// The switch is a *filter*, not a policy: when the endpoint publishes no
/// free variant at all (OpenAI, a local server), the full list comes back
/// untouched so the picker never ends up empty.
pub fn filter_free(ids: &[String], free_only: bool) -> Vec<String> {
    if !free_only || !ids.iter().any(|id| mdict_rs::settings::free::is_free(id)) {
        return ids.to_vec();
    }
    ids.iter()
        .filter(|id| mdict_rs::settings::free::is_free(id))
        .cloned()
        .collect()
}

/// Secondary line under a model picker: what the switch is showing.
///
/// The count is the honest answer to "did the filter change anything?" —
/// with the switch on, the number of rows a user can open is the free
/// count, not the endpoint's total. `total == 0` means nothing is loaded
/// yet, so there is nothing to say.
pub(crate) fn free_hint(free_only: bool, total: usize, free_n: usize) -> Option<String> {
    if total == 0 {
        return None;
    }
    Some(if !free_only {
        format!("All {total} models")
    } else if free_n == 0 {
        // The switch is a filter, not a policy: an endpoint with no free
        // variant keeps its full list, and the line says why.
        format!("No free models here — showing all {total}")
    } else {
        format!("Showing {free_n} free of {total} models")
    })
}

/// The inputs a `/models` load depends on: the endpoint and the key.
///
/// The list changes when the endpoint changes, and an endpoint that
/// refuses a keyless request answers the same request once a key is
/// present — so both parts decide whether a cached list is still the
/// right list. Whitespace around a pasted URL is not a different
/// endpoint, hence the trim.
pub(crate) fn load_key(base_url: &str, api_key: &str) -> (String, String) {
    (base_url.trim().to_string(), api_key.to_string())
}

// ---------------------------------------------------------------------------
// Load bookkeeping
// ---------------------------------------------------------------------------
//
// A `/models` load (translation or voice) keeps state on `DictState`: the
// status it shows, the endpoint + key currently in flight, the endpoint + key
// last requested, and a generation counter. The rules live here as plain
// functions so they can be tested without GPUI.

/// Mark the start of a load for `target` (endpoint + key) and return the
/// generation the request must carry.
///
/// A duplicate click for the target already in flight returns `None`: the
/// request in flight is about to answer for it. A different target — the
/// endpoint or key changed while a load was running — supersedes the old
/// request instead: the generation moves on so its response is dropped
/// ([`response_is_current`]), and the new request owns the status. The
/// target is recorded before the request goes out, so a failed attempt is
/// not retried in a loop.
pub(crate) fn start_load(
    status: &mut QtKeyTest,
    loading_for: &mut Option<(String, String)>,
    loaded_for: &mut Option<(String, String)>,
    generation: &mut u64,
    target: (String, String),
) -> Option<u64> {
    if matches!(status, QtKeyTest::Running) && loading_for.as_ref() == Some(&target) {
        return None;
    }
    *generation = generation.wrapping_add(1);
    *status = QtKeyTest::Running;
    *loaded_for = Some(target.clone());
    *loading_for = Some(target);
    Some(*generation)
}

/// Whether a response started at `started` still owns the status and the
/// cached model list. A newer load for another target, or an edit of the
/// endpoint or key, moved the generation on.
pub(crate) fn response_is_current(generation: u64, started: u64) -> bool {
    generation == started
}

/// The request that owns the status finished with `outcome`.
pub(crate) fn finish_load(
    status: &mut QtKeyTest,
    loading_for: &mut Option<(String, String)>,
    outcome: QtKeyTest,
) {
    *loading_for = None;
    *status = outcome;
}

/// The endpoint or key was edited: whatever was in flight describes the old
/// target, so move the generation on and return the status to Idle. Its late
/// response is dropped instead of writing models for an endpoint the user
/// already left, and the status can never stay stuck on "Loading…".
pub(crate) fn invalidate_load(
    status: &mut QtKeyTest,
    loading_for: &mut Option<(String, String)>,
    generation: &mut u64,
) {
    *generation = generation.wrapping_add(1);
    *status = QtKeyTest::Idle;
    *loading_for = None;
}

// ---------------------------------------------------------------------------
// Target languages
// ---------------------------------------------------------------------------

/// Common target languages for translation. The popup sends these to the LLM
/// as the `target_lang`, so full names work better than codes.
pub const TARGET_LANGS: &[&str] = &[
    "English", "Persian", "Arabic", "French", "German", "Spanish", "Italian", "Russian", "Chinese",
    "Japanese", "Korean", "Turkish", "Hindi",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::QtKeyTest;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| (*id).to_string()).collect()
    }

    #[test]
    fn filter_keeps_only_free_variants_when_on() {
        let all = ids(&["gpt-4o-mini", "google/gemma-4-26b-a4b-it:free"]);
        assert_eq!(
            filter_free(&all, true),
            ids(&["google/gemma-4-26b-a4b-it:free"])
        );
    }

    #[test]
    fn filter_is_a_no_op_when_off() {
        let all = ids(&["gpt-4o-mini", "google/gemma-4-26b-a4b-it:free"]);
        assert_eq!(filter_free(&all, false), all);
    }

    #[test]
    fn endpoint_without_free_models_keeps_its_list() {
        let all = ids(&["gpt-4o-mini", "tts-1"]);
        assert_eq!(filter_free(&all, true), all);
    }

    #[test]
    fn hint_says_nothing_before_a_load() {
        assert_eq!(free_hint(true, 0, 0), None);
    }

    #[test]
    fn hint_reports_the_filtered_count() {
        // 422 models loaded, 6 of them free: the pull-down offers 6.
        assert_eq!(
            free_hint(true, 422, 6).as_deref(),
            Some("Showing 6 free of 422 models")
        );
    }

    #[test]
    fn hint_explains_an_endpoint_without_free_variants() {
        assert_eq!(
            free_hint(true, 3, 0).as_deref(),
            Some("No free models here — showing all 3")
        );
    }

    #[test]
    fn hint_names_the_total_when_the_filter_is_off() {
        assert_eq!(free_hint(false, 422, 6).as_deref(), Some("All 422 models"));
    }

    #[test]
    fn load_key_ignores_whitespace_around_the_url() {
        // A pasted URL often carries a trailing space or newline; that is
        // the same endpoint, so it must not look like a change to the
        // automatic loader (and refetch on every render).
        assert_eq!(
            load_key(" https://openrouter.ai/api/v1\n", "sk-1"),
            load_key("https://openrouter.ai/api/v1", "sk-1")
        );
    }

    #[test]
    fn load_key_tracks_the_key() {
        // A keyed endpoint answers only after the key is entered.
        assert_ne!(
            load_key("https://api.openai.com/v1", ""),
            load_key("https://api.openai.com/v1", "sk-1")
        );
    }

    fn target(url: &str, key: &str) -> (String, String) {
        load_key(url, key)
    }

    #[test]
    fn a_duplicate_load_for_the_same_target_is_ignored() {
        let mut status = QtKeyTest::Idle;
        let mut loading = None;
        let mut loaded = None;
        let mut generation = 0;

        let first = start_load(
            &mut status,
            &mut loading,
            &mut loaded,
            &mut generation,
            target("https://a.example/v1", ""),
        );
        assert!(first.is_some());
        assert_eq!(status, QtKeyTest::Running);

        // Same target while still running: no second request.
        let again = start_load(
            &mut status,
            &mut loading,
            &mut loaded,
            &mut generation,
            target("https://a.example/v1", ""),
        );
        assert_eq!(again, None);
        assert_eq!(generation, first.unwrap());
    }

    #[test]
    fn a_load_for_a_new_target_supersedes_the_one_in_flight() {
        let mut status = QtKeyTest::Idle;
        let mut loading = None;
        let mut loaded = None;
        let mut generation = 0;

        let first = start_load(
            &mut status,
            &mut loading,
            &mut loaded,
            &mut generation,
            target("https://a.example/v1", ""),
        )
        .unwrap();
        // The user pastes a key (or switches URL) while the first is running.
        let second = start_load(
            &mut status,
            &mut loading,
            &mut loaded,
            &mut generation,
            target("https://a.example/v1", "sk-1"),
        )
        .unwrap();

        assert_ne!(first, second);
        assert_eq!(status, QtKeyTest::Running);
        assert_eq!(loading, Some(target("https://a.example/v1", "sk-1")));
        assert_eq!(loaded, Some(target("https://a.example/v1", "sk-1")));
        // The old response no longer owns the status, so dropping it leaves
        // the newer request's "Loading…" in place...
        assert!(!response_is_current(generation, first));
        assert_eq!(status, QtKeyTest::Running);

        // ...and the newer response finishes it.
        assert!(response_is_current(generation, second));
        finish_load(&mut status, &mut loading, QtKeyTest::Ok("done".into()));
        assert_eq!(status, QtKeyTest::Ok("done".into()));
        assert_eq!(loading, None);
    }

    #[test]
    fn an_edit_invalidates_the_load_in_flight_and_unsticks_the_status() {
        let mut status = QtKeyTest::Idle;
        let mut loading = None;
        let mut loaded = None;
        let mut generation = 0;

        let first = start_load(
            &mut status,
            &mut loading,
            &mut loaded,
            &mut generation,
            target("https://a.example/v1", ""),
        )
        .unwrap();
        // Editing the endpoint/key returns the status to Idle so the button
        // is usable again and autoload can retry; the generation moves on
        // so the old response is dropped.
        invalidate_load(&mut status, &mut loading, &mut generation);
        assert_eq!(status, QtKeyTest::Idle);
        assert_eq!(loading, None);
        assert!(!response_is_current(generation, first));

        // A fresh load is allowed after the edit.
        let second = start_load(
            &mut status,
            &mut loading,
            &mut loaded,
            &mut generation,
            target("https://a.example/v1", ""),
        )
        .unwrap();
        assert!(response_is_current(generation, second));
    }
}
