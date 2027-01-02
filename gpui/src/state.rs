use std::path::PathBuf;

use mdict_rs::settings::{DictEntry, QuickTranslateSettings, WordLookupSettings};

use crate::catalog::DictCatalogEntry;
use crate::html::Block;
use crate::quick_translate::QuickTranslateEngine;
use crate::word_lookup::WordLookupEngine;

#[derive(Debug, Clone)]
pub struct DictResult {
    /// Short name for tab labels.
    pub short_name: String,
    pub blocks: Vec<Block>,
    /// The dictionary's bundled pronunciation clip for the headword
    /// (first `sound://` resource in the entry), if any. The quick
    /// lookup popup plays this before falling back to TTS.
    pub audio: Option<String>,
}

pub struct ImportFile {
    pub path: PathBuf,
    pub name: String,
    pub status: ImportStatus,
}

pub enum ImportStatus {
    Pending,
    Copying,
    Indexing,
    Done,
    Error(String),
}

#[derive(Debug, Clone)]
pub enum CatalogState {
    Idle,
    Loading,
    Loaded {
        base_url: String,
        entries: Vec<DictCatalogEntry>,
    },
    Error(String),
}

/// Which engine currently owns the shared Quick popup window.
///
/// The translate and lookup engines each carry their own `Visible` state, so
/// the popup cannot infer the mode from "whichever is visible" — a previous
/// mode can still be visible when a new trigger arrives. This explicit
/// owner decides what the window renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickPopupMode {
    Translate,
    Lookup,
}

#[derive(Debug, Clone)]
pub enum DictDownloadStatus {
    Idle,
    Downloading {
        progress: f32,
        speed: String,
        current_file: String,
    },
    Done,
    Error(String),
}

pub struct DictState {
    /// Scroll handle for the word list panel, used to auto-scroll to the
    /// selected item during keyboard navigation.
    pub word_list_scroll: gpui::ScrollHandle,
    /// One entry per dictionary that had a hit for the current word, in
    /// settings order. Parsed blocks are cached so the detail panel
    /// never re-parses HTML on render.
    pub results: Vec<DictResult>,
    pub active_result: usize,

    pub result_word: Option<String>,
    pub is_searching: bool,
    pub suggestions: Vec<String>,
    pub selected_suggestion: Option<usize>,

    /// Working copy of the dictionary list used by the settings dialog.
    /// Edits mutate this in place; Save persists it, Cancel reloads from disk.
    pub dictionaries: Vec<DictEntry>,

    /// Background-indexing progress. `indexing_total == 0` means idle.
    pub indexing_total: usize,
    pub indexing_done: usize,
    pub indexing_current: Option<String>,

    /// True when the dicts directory was empty at startup — shows import modal.
    pub show_import_modal: bool,
    /// Files being imported via the init/settings modal.
    pub import_files: Vec<ImportFile>,

    /// Active tab in the settings dialog: 0 = General, 1 = Dictionaries,
    /// 2 = Import, 3 = Download, 4 = Quick Translate, 5 = About (see the
    /// `TAB_*` constants in `components::settings_window`).
    pub settings_active_tab: usize,

    pub catalog: CatalogState,
    pub download_status: DictDownloadStatus,
    pub download_active_id: Option<String>,
    /// Cached `.version` marker per catalog entry id. Refreshed on the
    /// background executor so the catalog list never stats the disk while
    /// rendering.
    pub installed_dict_versions: std::collections::HashMap<String, Option<String>>,

    /// Quick Translate settings snapshot (loaded from disk, editable in UI).
    pub quick_translate: QuickTranslateSettings,

    /// Word Lookup settings snapshot (loaded from disk, editable in UI).
    pub word_lookup: WordLookupSettings,

    /// Hotkey backend identifier — "x11", "xdg-portal", "tray_menu", or
    /// "none".
    pub hotkey_backend: String,

    /// Whether the app should define the OS-level shortcuts automatically
    /// (portal / GNOME custom keybindings). Mirrors `Settings::auto_shortcuts`.
    pub auto_shortcuts: bool,

    /// Quick Translate engine (hotkey + translator + popup state).
    ///
    /// Stored as an option so we can lazily initialize or replace it
    /// when settings change.
    pub quick_translate_engine: Option<QuickTranslateEngine>,

    /// Word Lookup engine (lookup hotkey + popup state). Shares the popup
    /// window with the translate engine — only one is visible at a time.
    pub word_lookup_engine: Option<WordLookupEngine>,

    /// Scroll handle for the lookup popup's horizontal related-words row.
    /// Lives on the state so the scroll offset survives re-renders and the
    /// wheel handler can drive it (see `related_words_row`).
    pub wl_related_scroll: gpui::ScrollHandle,

    /// TTS playback controllers — one per Speak slot so the source and the
    /// translation can play independently without their controls/state mixing.
    /// Each owns its rodio stream + sink so clips can be paused/seeked/replayed
    /// without re-synthesizing. State is observable via `snapshot()`; the popup
    /// polls `poll_progress()` on a timer to drive each seek bar.
    pub playback_source: crate::playback::PlaybackController,
    pub playback_translation: crate::playback::PlaybackController,
    /// The two voice samples on the wizard's connected screen
    /// (`qt-voice-sample-en` / `qt-voice-sample-fa`). Kept off the popup
    /// slots so a sample never overwrites or pauses popup audio.
    pub playback_sample_en: crate::playback::PlaybackController,
    pub playback_sample_fa: crate::playback::PlaybackController,

    /// Editable text-input states for the Quick Translate settings fields.
    /// Lazily created on first render of the settings tab and persisted so
    /// focus/cursor survives re-renders. `None` until the tab is first shown.
    pub qt_api_key_input: Option<gpui::Entity<gpui_component::input::InputState>>,
    pub qt_base_url_input: Option<gpui::Entity<gpui_component::input::InputState>>,
    pub qt_model_input: Option<gpui::Entity<gpui_component::input::InputState>>,
    pub qt_target_lang_input: Option<gpui::Entity<gpui_component::input::InputState>>,
    /// Adaptive model picker (chips/dropdown) for the settings tab — the
    /// same `OptionPicker` the popup's Options panel uses. Lazily created
    /// on first render, then reconciled from the live settings.
    pub qt_model_picker: Option<gpui::Entity<crate::components::option_picker::OptionPicker>>,
    /// Adaptive target-language picker for the settings tab (same pattern
    /// as `qt_model_picker`).
    pub qt_target_lang_picker: Option<gpui::Entity<crate::components::option_picker::OptionPicker>>,
    /// Adaptive TTS model picker for the settings tab (same pattern as
    /// `qt_model_picker`).
    pub qt_tts_model_picker: Option<gpui::Entity<crate::components::option_picker::OptionPicker>>,
    /// Adaptive TTS voice picker — shown when the selected model publishes
    /// its voices; otherwise the free-text voice input is used instead.
    pub qt_tts_voice_picker: Option<gpui::Entity<crate::components::option_picker::OptionPicker>>,
    /// TTS settings input fields (lazily created, same pattern as above).
    pub qt_tts_api_key_input: Option<gpui::Entity<gpui_component::input::InputState>>,
    pub qt_tts_base_url_input: Option<gpui::Entity<gpui_component::input::InputState>>,

    /// Handle to the currently-open Quick Translate popup window, if any.
    /// Kept so we can close it before opening a new one on a fresh trigger.
    /// The popup's root view is a `gpui_component::Root` wrapping the
    /// `TranslatePopupView` — the Original text editor (`Input`) requires a
    /// `Root` at the window root (it registers itself as the focused input).
    pub qt_popup_window: Option<gpui::WindowHandle<gpui_component::Root>>,
    /// Set while a tokenless re-trigger is replacing the popup window: the
    /// window-closed observer must NOT hide the popup engine for this
    /// programmatic close (the poll loop reopens the window next tick).
    pub qt_replace_pending: bool,
    /// Which engine owns the shared popup window. `None` while the popup is
    /// closed. Set by every trigger path, which also hides the other
    /// engine's state so a stale visible mode can never win the render.
    pub qt_popup_mode: Option<QuickPopupMode>,
    /// Bumped on every trigger. Background jobs capture it at spawn time;
    /// when a result lands after the user switched modes (or triggered
    /// again), the generation no longer matches and the result is dropped
    /// instead of resurrecting the old popup state.
    pub qt_popup_generation: u64,
    /// Last user-chosen Quick Translate popup position (window origin),
    /// recorded by the popup's bounds observer while the user drags it.
    /// The next popup opens here instead of screen-center. X11 only in
    /// practice: Wayland compositors never report window moves, so there
    /// the restore goes through `window_move` and the GNOME Shell
    /// extension instead. Session-scoped: `None` until the user moves the
    /// popup once.
    pub qt_popup_pos: Option<gpui::Point<gpui::Pixels>>,

    /// GNOME window-calls extension probe (popup placement on Wayland).
    /// `None` while the startup probe is still running; `Some(true)` means
    /// the extension is missing/disabled and the hint banner should show.
    pub window_calls_missing: Option<bool>,
    /// User dismissed the window-calls hint (persisted in settings.toml).
    pub window_calls_hint_dismissed: bool,

    /// User dismissed the "configure Quick Translate AI" hint banner
    /// (persisted in settings.toml).
    pub ai_setup_hint_dismissed: bool,

    /// User dismissed the "enable Word Lookup" nudge banner
    /// (persisted in settings.toml).
    pub word_lookup_hint_dismissed: bool,

    /// User dismissed the "start in tray at login" nudge banner
    /// (persisted in settings.toml). The feature's own state is read from
    /// the OS autostart entry, not from settings.
    pub start_in_tray_hint_dismissed: bool,

    /// True while Word Lookup's hotkey is being registered off the UI
    /// thread. Drives the "Registering…" state next to the toggle.
    pub word_lookup_registering: bool,
    /// Monotonic token for the async enable flow. A completed background
    /// registration only attaches its manager if this still matches, so a
    /// rapid off/on sequence can't attach a stale manager.
    pub word_lookup_toggle_gen: u64,

    /// Live result of the [Test] button next to the translation API key
    /// field in the settings tab.
    pub qt_translation_test: QtKeyTest,
    /// Bumped whenever the translation test's input changes or a new test
    /// starts. A response carries the generation it was started under and is
    /// dropped when it no longer matches, so a slow answer for an old key or
    /// model can never mark the current one as tested.
    pub qt_translation_test_gen: u64,
    /// Live result of the [Test] button next to the TTS API key field in
    /// the settings tab.
    pub qt_tts_test: QtKeyTest,
    /// Generation counter for [`Self::qt_tts_test`], same rule as
    /// [`Self::qt_translation_test_gen`].
    pub qt_tts_test_gen: u64,
    /// Live result of the "Refresh models" action next to the Model
    /// picker (OpenAI-compatible provider only).
    pub qt_models_load: QtKeyTest,
    /// Generation counter for [`Self::qt_models_load`]: a load for a new
    /// endpoint or key supersedes the one in flight; the older response is
    /// dropped without touching the status the newest request owns.
    pub qt_models_load_gen: u64,
    /// Live result of the "Refresh TTS models" action under the TTS Model
    /// picker.
    pub qt_tts_models_load: QtKeyTest,
    /// Generation counter for [`Self::qt_tts_models_load`], same rule as
    /// [`Self::qt_models_load_gen`].
    pub qt_tts_models_load_gen: u64,
    /// Model ids fetched from the OpenAI-compatible /models endpoint.
    /// Empty = never loaded → the model picker falls back to the hardcoded
    /// catalog.
    pub qt_openai_models: Vec<String>,
    /// TTS-capable models fetched from /models (TTS-filtered), with the
    /// voices each model publishes. Empty = never loaded → the TTS model
    /// picker falls back to the hardcoded list.
    pub qt_tts_models: Vec<dicto_translate::openai::TtsModel>,
    /// Credit and free-tier usage reported by the provider's `/key`
    /// endpoint, refreshed by the last successful Test. `None` when the
    /// provider has no such endpoint or the probe has not run yet.
    pub qt_key_info: Option<dicto_translate::openai::KeyInfo>,
    /// Set once per app run after the popup's automatic models/voices
    /// load — prevents repeated background fetches from its poll tick.
    pub qt_models_autoloaded: bool,
    /// Endpoint + key the translation model list was last loaded (or is
    /// being loaded) for. The settings tab re-runs the load when this no
    /// longer matches the live settings, which covers switching providers
    /// and pasting a key after the first attempt failed.
    pub qt_models_loaded_for: Option<(String, String)>,
    /// Same bookkeeping for the TTS model list, which has its own
    /// endpoint and key.
    pub qt_tts_models_loaded_for: Option<(String, String)>,
    /// Endpoint + key of the model list request currently in flight, if any.
    /// Lets a duplicate request for the same target be ignored while one is
    /// running, without blocking a request for a newly edited target.
    pub qt_models_loading_for: Option<(String, String)>,
    /// Same for the TTS model list request in flight.
    pub qt_tts_models_loading_for: Option<(String, String)>,
    /// Note under the translation picker after its free-only filter moved
    /// the selection off a paid model, e.g. "Switched from A to B". Cleared
    /// on the next manual pick or filter change.
    pub qt_free_note: Option<String>,
    /// Same note for the voice picker, which switches on its own.
    pub qt_free_note_tts: Option<String>,
    /// The guided "turn on Quick Translate" card: which step is open, which
    /// provider was picked, and the last reachability probe. Kept on the
    /// state so a re-render (or a settings round-trip) never loses the
    /// user's place mid-setup.
    pub qt_setup: crate::components::setup::SetupState,
}

/// Outcome of a settings-tab key test. `Ok`/`Err` carry a short,
/// display-ready message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QtKeyTest {
    Idle,
    Running,
    Ok(String),
    Err(String),
}

impl DictState {
    pub fn new() -> Self {
        let settings = mdict_rs::settings::current();
        let qt_settings = settings.quick_translate.clone();
        let wl_settings = settings.word_lookup.clone();
        let engine = if qt_settings.enabled {
            Some(QuickTranslateEngine::new(qt_settings.clone()))
        } else {
            None
        };
        // The word-lookup engine ALWAYS exists (unlike the translate
        // engine): triggers via IPC / tray must be able to show the
        // "enable me" popup instead of failing silently. Only its hotkey
        // registration is gated on `enabled`.
        let word_lookup_engine = Some(WordLookupEngine::new(wl_settings.clone()));
        let backend = engine
            .as_ref()
            .map(|e| e.backend_name().to_string())
            .unwrap_or_else(|| "none".to_string());
        let auto_shortcuts = settings.auto_shortcuts;
        let word_lookup_hint_dismissed = settings.word_lookup_hint_dismissed;
        let start_in_tray_hint_dismissed = settings.start_in_tray_hint_dismissed;

        // The guided setup card starts where the stored configuration left
        // off: on the provider list with nothing configured, on the key step
        // for a known provider without a key, and out of the way once a key
        // (or a local server) is in place.
        let qt_setup = crate::components::setup::SetupState::default();

        let state = Self {
            word_list_scroll: gpui::ScrollHandle::new(),
            results: Vec::new(),
            active_result: 0,
            result_word: None,
            is_searching: false,
            suggestions: Vec::new(),
            selected_suggestion: None,
            dictionaries: settings.dictionaries,
            indexing_total: 0,
            indexing_done: 0,
            indexing_current: None,
            show_import_modal: mdict_rs::config::discover_mdx_files().is_empty(),
            import_files: Vec::new(),
            settings_active_tab: 0,
            catalog: CatalogState::Idle,
            download_status: DictDownloadStatus::Idle,
            download_active_id: None,
            installed_dict_versions: std::collections::HashMap::new(),
            quick_translate: qt_settings,
            word_lookup: wl_settings,
            hotkey_backend: backend,
            auto_shortcuts,
            word_lookup_hint_dismissed,
            start_in_tray_hint_dismissed,
            word_lookup_registering: false,
            word_lookup_toggle_gen: 0,
            quick_translate_engine: engine,
            word_lookup_engine,
            wl_related_scroll: gpui::ScrollHandle::new(),
            qt_api_key_input: None,
            qt_base_url_input: None,
            qt_model_input: None,
            qt_model_picker: None,
            qt_target_lang_input: None,
            qt_target_lang_picker: None,
            qt_tts_model_picker: None,
            qt_tts_voice_picker: None,
            qt_tts_api_key_input: None,
            qt_tts_base_url_input: None,
            qt_popup_window: None,
            qt_replace_pending: false,
            qt_popup_mode: None,
            qt_popup_generation: 0,
            qt_popup_pos: None,
            window_calls_missing: if crate::window_move::placement_hint_relevant() {
                None
            } else {
                Some(false)
            },
            window_calls_hint_dismissed: settings.window_calls_hint_dismissed,
            ai_setup_hint_dismissed: settings.ai_setup_hint_dismissed,
            qt_translation_test: QtKeyTest::Idle,
            qt_translation_test_gen: 0,
            qt_tts_test: QtKeyTest::Idle,
            qt_tts_test_gen: 0,
            qt_models_load: QtKeyTest::Idle,
            qt_models_load_gen: 0,
            qt_tts_models_load: QtKeyTest::Idle,
            qt_tts_models_load_gen: 0,
            qt_openai_models: Vec::new(),
            qt_tts_models: Vec::new(),
            qt_key_info: None,
            qt_models_autoloaded: false,
            qt_models_loaded_for: None,
            qt_tts_models_loaded_for: None,
            qt_models_loading_for: None,
            qt_tts_models_loading_for: None,
            qt_free_note: None,
            qt_free_note_tts: None,
            qt_setup,
            playback_source: crate::playback::PlaybackController::default(),
            playback_translation: crate::playback::PlaybackController::default(),
            playback_sample_en: crate::playback::PlaybackController::default(),
            playback_sample_fa: crate::playback::PlaybackController::default(),
        };

        // Reconcile the OS-level shortcut state with the settings on
        // startup — the "auto keyboard shortcut definition" entry point.
        state.sync_os_bindings();
        state
    }

    /// Make `mode` the owner of the shared popup window.
    ///
    /// Only one engine may be visible at a time, so the previous mode's popup
    /// state is hidden here. The generation bump also invalidates any
    /// in-flight job from an earlier trigger: its late result must not
    /// resurrect the mode the user just left.
    pub fn begin_popup_mode(&mut self, mode: QuickPopupMode) {
        self.qt_popup_mode = Some(mode);
        self.qt_popup_generation = self.qt_popup_generation.wrapping_add(1);
        match mode {
            QuickPopupMode::Translate => {
                if let Some(engine) = self.word_lookup_engine.as_mut() {
                    engine.hide_popup();
                }
            }
            QuickPopupMode::Lookup => {
                if let Some(engine) = self.quick_translate_engine.as_mut() {
                    engine.hide_popup();
                }
            }
        }
    }

    /// Whether an async job started at `generation` for `mode` may still
    /// write its result into the popup: the popup must still be owned by
    /// the same mode and no newer trigger may have happened.
    pub fn popup_job_is_current(&self, generation: u64, mode: QuickPopupMode) -> bool {
        self.qt_popup_mode == Some(mode) && self.qt_popup_generation == generation
    }

    /// Whether the active mode's engine currently has popup content to show.
    /// Only the owning engine counts — a stale `Visible` state left in the
    /// other engine must not keep the window open.
    pub fn popup_visible(&self) -> bool {
        match self.qt_popup_mode {
            Some(QuickPopupMode::Translate) => self
                .quick_translate_engine
                .as_ref()
                .is_some_and(|e| e.popup_status().is_visible()),
            Some(QuickPopupMode::Lookup) => self
                .word_lookup_engine
                .as_ref()
                .is_some_and(WordLookupEngine::is_visible),
            None => false,
        }
    }

    /// Backend of whichever engine currently holds a hotkey manager — the
    /// effective trigger layer (Quick Translate's manager when present, else
    /// Word Lookup's).
    fn effective_hotkey_backend(&self) -> String {
        self.quick_translate_engine
            .as_ref()
            .map(|e| e.backend_name().to_string())
            .or_else(|| {
                self.word_lookup_engine
                    .as_ref()
                    .map(|e| e.backend_name().to_string())
            })
            .unwrap_or_else(|| "none".to_string())
    }

    /// Fire-and-forget reconciliation of the OS shortcut state (GNOME
    /// custom keybindings etc.) with the current settings. Cheap to call
    /// repeatedly — the work runs on a background thread and converges.
    pub fn sync_os_bindings(&self) {
        #[cfg(target_os = "linux")]
        crate::hotkey::os_binding::sync(
            &self.quick_translate,
            &self.word_lookup,
            self.auto_shortcuts,
            &self.effective_hotkey_backend(),
        );
        #[cfg(not(target_os = "linux"))]
        let _ = self.effective_hotkey_backend();
    }

    /// Whether the Quick Translate AI provider is fully configured:
    /// a base URL and (unless the server is local) an API key. The setup
    /// hint banner shows while this is false.
    pub fn translation_ready(&self) -> bool {
        self.quick_translate.is_ready()
    }

    /// Reload the hotkey registrations after settings change.
    pub fn reload_hotkey(&mut self, _cx: &mut gpui::App) {
        let settings = self.quick_translate.clone();

        if let Some(engine) = self.quick_translate_engine.as_mut() {
            engine.update_settings(settings);
            self.hotkey_backend = engine.backend_name().to_string();
        } else if settings.enabled {
            // `new` no longer registers; this rarely-hit branch (engine
            // absent) registers inline. Post-startup the portal handle is
            // settled, so this is fast.
            let mut engine = QuickTranslateEngine::new(settings.clone());
            engine.set_hotkey_manager(crate::quick_translate::make_hotkey_manager(settings));
            self.hotkey_backend = engine.backend_name().to_string();
            self.quick_translate_engine = Some(engine);
        }

        // Word Lookup engine always exists; update_settings handles the
        // enable/hotkey lifecycle.
        let wl_settings = self.word_lookup.clone();
        if let Some(engine) = self.word_lookup_engine.as_mut() {
            engine.update_settings(wl_settings);
        } else {
            // See the QT branch above: `new` no longer registers.
            let mut engine = WordLookupEngine::new(wl_settings.clone());
            engine.set_hotkey_manager(crate::word_lookup::make_hotkey_manager(wl_settings));
            self.word_lookup_engine = Some(engine);
        }

        // Keep the OS-level shortcuts in step with the new settings.
        self.sync_os_bindings();
    }

    /// Reload the translator after settings change.
    pub fn reload_translator(&mut self, _cx: &mut gpui::App) {
        let settings = self.quick_translate.clone();

        if let Some(engine) = self.quick_translate_engine.as_mut() {
            engine.update_settings(settings);
        } else if settings.enabled {
            // `new` no longer registers; this rarely-hit branch (engine
            // absent) registers inline (fast post-startup, see reload_hotkey).
            let mut engine = QuickTranslateEngine::new(settings.clone());
            engine.set_hotkey_manager(crate::quick_translate::make_hotkey_manager(settings));
            self.quick_translate_engine = Some(engine);
        }
    }

    /// Persist quick_translate settings to disk along with the full settings.
    ///
    /// Goes through [`mdict_rs::settings::update`] so the in-memory cache
    /// changes with the disk. Writing the file directly left that cache stale,
    /// and the next `current()`-based write (consent, dictionary import) would
    /// then overwrite the freshly saved settings with old values.
    pub fn save_settings(&mut self, _cx: &mut gpui::App) {
        let mut current = mdict_rs::settings::current();
        current.dictionaries = self.dictionaries.clone();
        current.quick_translate = self.quick_translate.clone();
        current.word_lookup = self.word_lookup.clone();
        current.auto_shortcuts = self.auto_shortcuts;
        current.ai_setup_hint_dismissed = self.ai_setup_hint_dismissed;
        current.word_lookup_hint_dismissed = self.word_lookup_hint_dismissed;
        current.start_in_tray_hint_dismissed = self.start_in_tray_hint_dismissed;
        if let Err(e) = mdict_rs::settings::update(current) {
            tracing::warn!("settings: save failed: {e}");
        }

        // The tray menu shows the quick-translate / lookup items only while
        // the feature is enabled, labeled with their configured hotkey —
        // keep it in step with the settings.
        crate::tray::sync_menu_visibility(
            self.quick_translate.enabled,
            self.word_lookup.enabled,
            &self.quick_translate.hotkey,
            &self.word_lookup.hotkey,
        );
    }

    /// Stop any active TTS clip that no longer matches what its own slot
    /// would speak: the source clip is compared with the popup's original
    /// text, the translation clip with the translation it shows. A different
    /// TTS key (options changed) invalidates both. Ended/Loading clips are
    /// left alone (their stale affordance is already shown by the popup).
    ///
    /// Each text is compared independently — pass `None` to skip that slot,
    /// which is what a translation result does: it cannot make the source
    /// clip stale, and comparing them was stopping the audio the user was
    /// listening to.
    pub fn invalidate_tts_clips(
        &mut self,
        source: Option<&str>,
        translation: Option<&str>,
        tts_key: Option<&str>,
    ) {
        self.playback_source.invalidate_on_change(source, tts_key);
        self.playback_translation
            .invalidate_on_change(translation, tts_key);
        // The wizard samples have no text slot of their own to compare, but
        // a TTS settings change still makes a playing sample stale.
        self.playback_sample_en.invalidate_on_change(None, tts_key);
        self.playback_sample_fa.invalidate_on_change(None, tts_key);
    }

    /// Stop both wizard voice samples and clear their clips. Called whenever
    /// the setup dialog closes or moves off the connected screen, so audio
    /// cannot keep playing after its button is gone.
    pub fn stop_sample_clips(&mut self) {
        self.playback_sample_en.stop();
        self.playback_sample_fa.stop();
    }

    /// Refresh the wizard voice samples on the main-window poll tick and
    /// report whether either was loading or playing before the tick (the
    /// caller repaints while true so Loading → Playing → Ended shows up).
    pub fn poll_sample_clips(&mut self) -> bool {
        use crate::playback::PlaybackState;

        let busy = |c: &crate::playback::PlaybackController| {
            matches!(
                c.snapshot().0,
                PlaybackState::Playing { .. } | PlaybackState::Loading
            )
        };
        let was_busy = busy(&self.playback_sample_en) || busy(&self.playback_sample_fa);
        self.playback_sample_en.poll_progress();
        self.playback_sample_fa.poll_progress();
        was_busy
    }

    /// Convenience: invalidate using the current `settings.tts` key (for
    /// settings-driven invalidation from the Options panel).
    pub fn invalidate_tts_clips_for_settings(
        &mut self,
        source: Option<&str>,
        translation: Option<&str>,
    ) {
        let key = crate::playback::tts_key(&self.quick_translate.tts);
        self.invalidate_tts_clips(source, translation, Some(&key));
    }

    /// The translation key, endpoint, or model changed: a test still in
    /// flight describes the old configuration, so move its generation on
    /// and return the visible status to Idle. Its late response is dropped.
    pub fn reset_translation_test(&mut self) {
        self.qt_translation_test_gen = self.qt_translation_test_gen.wrapping_add(1);
        self.qt_translation_test = QtKeyTest::Idle;
    }

    /// Same as [`Self::reset_translation_test`] for the voice test.
    pub fn reset_tts_test(&mut self) {
        self.qt_tts_test_gen = self.qt_tts_test_gen.wrapping_add(1);
        self.qt_tts_test = QtKeyTest::Idle;
    }

    /// The translation endpoint or key changed: a model list request still
    /// in flight was for the old target, so move its generation on and
    /// return the status to Idle. Its late response is dropped instead of
    /// writing models for an endpoint the user already left or leaving the
    /// status stuck on "Loading…".
    pub fn invalidate_models_load(&mut self) {
        crate::components::qt_catalog::invalidate_load(
            &mut self.qt_models_load,
            &mut self.qt_models_loading_for,
            &mut self.qt_models_load_gen,
        );
    }

    /// Same as [`Self::invalidate_models_load`] for the voice model list.
    pub fn invalidate_tts_models_load(&mut self) {
        crate::components::qt_catalog::invalidate_load(
            &mut self.qt_tts_models_load,
            &mut self.qt_tts_models_loading_for,
            &mut self.qt_tts_models_load_gen,
        );
    }
}
