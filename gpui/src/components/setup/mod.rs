//! The first-run setup wizard.
//!
//! One modal asks for the first-run work that is still missing — privacy,
//! dictionaries, the AI key — and leaves out what is already done. The step
//! list and its rules are in [`state`]; this module renders it and opens the
//! dialog. The dictionary Import/Download panels and the consent explanation
//! are the same components the settings tabs use.

use gpui::{
    AppContext as _, AsyncApp, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::WindowExt as _;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{h_flex, v_flex};
use mdict_rs::settings::providers::{self, PRESETS, ProviderPreset};

use crate::colors;
use crate::components::quick_translate_panel::{
    divider, free_filter_segments, hint_line, input_row, tts_model_picker_row, tts_voice_picker_row,
};
use crate::state::{DictState, QtKeyTest};

mod state;
pub use state::*;

/// Probe every built-in provider once, off the UI thread.
///
/// The function is idempotent: it returns immediately while a probe is in
/// flight or once results exist. "Check again" calls [`reprobe`] instead.
pub fn start_probe(state: &Entity<DictState>, cx: &mut gpui::App) {
    let (probing, has_results) = {
        let s = state.read(cx);
        (s.qt_setup.probing, !s.qt_setup.reach.is_empty())
    };
    if probing || has_results {
        return;
    }
    probe(state, cx);
}

fn probe(state: &Entity<DictState>, cx: &mut gpui::App) {
    state.update(cx, |s, cx| {
        s.qt_setup.probing = true;
        s.qt_setup.reach = PRESETS.iter().map(|p| (p.id, None)).collect();
        cx.notify();
    });

    let state = state.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let base_urls: Vec<&'static str> = PRESETS.iter().map(|p| p.base_url).collect();
        let results = cx
            .background_executor()
            .spawn(async move { dicto_translate::reach::probe_all(&base_urls) })
            .await;

        cx.update(|cx| {
            cx.update_entity(&state, |s, cx| {
                s.qt_setup.reach = PRESETS
                    .iter()
                    .map(|p| p.id)
                    .zip(results.into_iter().map(Some))
                    .collect();
                s.qt_setup.probing = false;
                cx.notify();
            });
        });
    })
    .detach();
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/// The whole guided card.
pub fn setup_card(
    state: Entity<DictState>,
    window: &mut Window,
    cx: &mut gpui::App,
) -> gpui::AnyElement {
    // The wizard can be opened from the banner or the popup, before the
    // settings tab ever rendered. It shares that tab's input entities, so
    // make sure they exist before a step reads one.
    let settings = state.read(cx).quick_translate.clone();
    crate::components::quick_translate_panel::ensure_qt_inputs(&state, &settings, window, cx);

    let setup = state.read(cx).qt_setup.clone();
    if setup.has_ai() {
        start_probe(&state, cx);
    }
    let provider = setup.provider.and_then(preset);

    let mut content = v_flex()
        // The tab's body is a scroll container. A single tall child would be
        // compressed to the viewport height (flex-shrink defaults to 1), so
        // its lower rows never became scrollable content.
        .flex_shrink_0()
        .gap(px(10.))
        .w_full();

    content = content.child(stepper(&setup, &state));

    content = content.child(match setup.current() {
        WizardStep::Privacy => privacy_step(&state),
        WizardStep::Dictionaries => dictionaries_step(&state, &setup, window, cx),
        WizardStep::Provider => choose_body(&state, &setup, cx),
        WizardStep::Key => key_body(&state, provider, cx),
        WizardStep::Connect => connect_body(&state, &setup, provider, window, cx),
    });

    if setup.current() == WizardStep::Provider {
        content = content.child(
            div()
                .text_size(px(12.))
                .text_color(colors::text_secondary())
                .child(SharedString::from(
                    "The offline dictionary keeps working without any of this.",
                )),
        );
    }

    content.into_any_element()
}

fn stepper(setup: &SetupState, state: &Entity<DictState>) -> gpui::AnyElement {
    let mut row = h_flex()
        .w_full()
        .h(px(24.))
        .items_center()
        .gap(px(6.))
        .flex_wrap();

    for (ix, step) in setup.steps.iter().enumerate() {
        let done = ix < setup.cursor;
        let active = ix == setup.cursor;
        let color = if done {
            colors::success()
        } else if active {
            colors::text()
        } else {
            colors::text_secondary()
        };

        let mark = if done {
            "✓".to_string()
        } else {
            (ix + 1).to_string()
        };
        let circle = v_flex()
            .size(px(18.))
            .justify_center()
            .rounded(px(9.))
            .border_1()
            .border_color(color)
            .child(
                div()
                    .w_full()
                    .text_align(gpui::TextAlign::Center)
                    .line_height(px(12.))
                    .text_size(px(10.))
                    .text_color(color)
                    .child(SharedString::from(mark)),
            );

        let item = h_flex().items_center().gap(px(5.)).child(circle).child(
            div()
                .text_size(px(12.))
                .text_color(color)
                .child(SharedString::from(step.label())),
        );
        let item = if done {
            let go_state = state.clone();
            item.id(SharedString::from(format!("qt-wizard-step-{ix}")))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    go_state.update(cx, |s, cx| {
                        s.qt_setup.cursor = ix;
                        cx.notify();
                    });
                })
                .into_any_element()
        } else {
            item.into_any_element()
        };
        row = row.child(item);

        if ix + 1 < setup.steps.len() {
            row = row.child(div().w(px(10.)).h(px(1.)).bg(colors::border()));
        }
    }

    row.into_any_element()
}

/// First-run privacy choice, reusing the consent dialog's explanation.
fn privacy_step(_state: &Entity<DictState>) -> gpui::AnyElement {
    v_flex()
        .w_full()
        .gap(px(14.))
        .child(crate::components::consent_dialog::consent_body())
        .into_any_element()
}

/// First-run dictionaries: the existing Import and Download panels, side by
/// side behind a small switch instead of two separate dialogs.
fn dictionaries_step(
    state: &Entity<DictState>,
    setup: &SetupState,
    window: &mut Window,
    cx: &mut gpui::App,
) -> gpui::AnyElement {
    use crate::state::ImportStatus;

    let tab = setup.dict_tab;
    let is_importing = state
        .read(cx)
        .import_files
        .iter()
        .any(|f| matches!(f.status, ImportStatus::Copying | ImportStatus::Indexing));

    let segment = |label: &'static str, value: usize| {
        let active = tab == value;
        let seg_state = state.clone();
        let mut seg = div()
            .id(SharedString::from(format!("qt-wizard-dict-tab-{value}")))
            .px(px(12.))
            .py(px(4.))
            .rounded(px(4.))
            .text_size(px(12.))
            .cursor_pointer()
            .child(SharedString::from(label));
        seg = if active {
            seg.bg(colors::primary()).text_color(colors::bg())
        } else {
            seg.text_color(colors::text_secondary())
                .hover(|s| s.bg(colors::hover()))
        };
        seg.on_click(move |_, _, cx| {
            seg_state.update(cx, |s, cx| {
                s.qt_setup.dict_tab = value;
                cx.notify();
            });
        })
        .into_any_element()
    };

    let body = if tab == 0 {
        crate::components::import_panel::import_panel_content(state.clone(), is_importing, cx)
    } else {
        crate::components::download_panel::download_tab_content(state.clone(), window, cx)
    };

    v_flex()
        .w_full()
        .gap(px(10.))
        .child(
            h_flex()
                .gap(px(2.))
                .p(px(2.))
                .rounded(px(6.))
                .border_1()
                .border_color(colors::border())
                .child(segment("Import files", 0))
                .child(segment("Download", 1)),
        )
        .child(body)
        .into_any_element()
}

/// Step 1: the provider rows, in probe order.
fn choose_body(
    state: &Entity<DictState>,
    setup: &SetupState,
    cx: &mut gpui::App,
) -> gpui::AnyElement {
    // A custom endpoint gets its own small form; the list would only be in
    // the way after the choice is made.
    if setup.provider == Some(providers::CUSTOM.id) {
        return custom_endpoint_body(state, cx);
    }

    let providers = order(&setup.reach);

    // One list, the way the rest of the settings presents lists: a bordered
    // container with hairline separators, not a stack of cards.
    let mut list = v_flex()
        .w_full()
        .rounded(px(6.))
        .border_1()
        .border_color(colors::border());
    for preset in providers.iter() {
        let reach = setup
            .reach
            .iter()
            .find(|(id, _)| *id == preset.id)
            .and_then(|(_, r)| *r);
        // Every preset is followed by the custom row, so the divider stays.
        list = list.child(provider_row(state, preset, reach, setup.probing, false));
    }
    list = list.child(custom_provider_row(state));

    v_flex()
        .w_full()
        .gap(px(10.))
        .child(step_caption())
        .child(list)
        .into_any_element()
}

/// Small line that says which feature the current step belongs to.
fn step_caption() -> gpui::AnyElement {
    div()
        .text_size(px(12.))
        .text_color(colors::text_secondary())
        .child(SharedString::from(
            "Quick Translate · AI translation settings",
        ))
        .into_any_element()
}

/// The custom-endpoint form shown in place of the provider list.
fn custom_endpoint_body(state: &Entity<DictState>, cx: &mut gpui::App) -> gpui::AnyElement {
    let back_state = state.clone();

    v_flex()
        .w_full()
        .gap(px(10.))
        .child(step_caption())
        .child(
            div()
                .id("qt-setup-custom-back")
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(colors::text_secondary())
                .hover(|s| s.text_color(colors::text()))
                .child(SharedString::from("← Back to the list"))
                .on_click(move |_, _, cx| {
                    back_state.update(cx, |s, cx| {
                        s.qt_setup.provider = None;
                        cx.notify();
                    });
                }),
        )
        .child(input_row(
            "Base URL",
            &state.read(cx).qt_base_url_input.clone().unwrap(),
            false,
            cx,
        ))
        .child(
            div()
                .text_size(px(12.))
                .text_color(colors::text_secondary())
                .child(SharedString::from(
                    "The OpenAI-compatible endpoint, usually ending in /v1 \
                     (for example https://api.example.com/v1).",
                )),
        )
        .into_any_element()
}

/// Reachability as the settings elsewhere reports state: a coloured line of
/// text, no pill.
fn reach_label(
    reach: Option<dicto_translate::reach::Reach>,
    probing: bool,
) -> Option<(String, gpui::Hsla)> {
    use dicto_translate::reach::Reach;
    match reach {
        Some(Reach::Reachable) => Some(("✓ reachable".to_string(), colors::success())),
        Some(Reach::Blocked) => Some(("✕ blocked on your network".to_string(), colors::error())),
        Some(Reach::Unreachable) => Some(("no answer".to_string(), colors::update())),
        None if probing => Some(("checking…".to_string(), colors::text_secondary())),
        None => None,
    }
}

/// The "bring your own endpoint" row, styled exactly like a preset row.
fn custom_provider_row(state: &Entity<DictState>) -> gpui::AnyElement {
    let state = state.clone();
    h_flex()
        .id("qt-setup-custom-provider")
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(10.))
        .px(px(12.))
        .py(px(9.))
        .cursor_pointer()
        .hover(|s| s.bg(colors::hover()))
        .child(
            v_flex()
                .gap(px(2.))
                .min_w(px(0.))
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(colors::text())
                        .child(SharedString::from("Another OpenAI-compatible service")),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(colors::text_secondary())
                        .child(SharedString::from(
                            "Point Dicto at any endpoint that speaks the OpenAI API.",
                        )),
                ),
        )
        .child(
            div()
                .text_size(px(14.))
                .text_color(colors::text_secondary())
                .child(SharedString::from("›")),
        )
        .on_click(move |_, _, cx| {
            state.update(cx, |s, cx| {
                s.qt_setup.provider = Some(providers::CUSTOM.id);
                cx.notify();
            });
        })
        .into_any_element()
}

fn provider_row(
    state: &Entity<DictState>,
    preset: &'static ProviderPreset,
    reach: Option<dicto_translate::reach::Reach>,
    probing: bool,
    is_last: bool,
) -> gpui::AnyElement {
    let state = state.clone();
    let id = preset.id;

    let mut row = h_flex()
        .id(SharedString::from(format!("qt-setup-pick-{id}")))
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(10.))
        .px(px(12.))
        .py(px(9.))
        .cursor_pointer()
        .hover(|s| s.bg(colors::hover()));
    if !is_last {
        row = row.border_b_1().border_color(colors::border());
    }

    let mut name_row = h_flex().items_center().gap(px(8.)).flex_wrap().child(
        div()
            .text_size(px(14.))
            .text_color(colors::text())
            .child(SharedString::from(preset.name)),
    );
    if let Some((text, color)) = reach_label(reach, probing) {
        name_row = name_row.child(
            div()
                .text_size(px(11.))
                .text_color(color)
                .child(SharedString::from(text)),
        );
    }

    row.child(
        v_flex().gap(px(2.)).min_w(px(0.)).child(name_row).child(
            div()
                .text_size(px(12.))
                .text_color(colors::text_secondary())
                .child(SharedString::from(preset.tagline)),
        ),
    )
    .child(
        div()
            .text_size(px(14.))
            .text_color(colors::text_secondary())
            .child(SharedString::from("›")),
    )
    .on_click(move |_, window, cx| {
        let (key, voice_key) = state.update(cx, |s, cx| {
            providers::apply(preset, &mut s.quick_translate);
            s.qt_setup.provider = Some(id);
            s.qt_setup.go_to(WizardStep::Key);
            s.qt_setup.connected = false;
            s.qt_setup.advanced = false;
            s.qt_translation_test = QtKeyTest::Idle;
            s.save_settings(cx);
            s.reload_translator(cx);
            cx.notify();
            (
                s.quick_translate.api_key.clone(),
                s.quick_translate.tts.api_key.clone(),
            )
        });
        // A key belongs to the service that issued it, so switching providers
        // clears both fields. Push that into the visible inputs too: the next
        // render's reconcile skips a focused field, and the old key would
        // otherwise be typed back into settings.
        sync_key_inputs(&state, key, voice_key, window, cx);
    })
    .into_any_element()
}

/// Step 2: how to get a key, with a real link to the provider page.
fn key_body(
    state: &Entity<DictState>,
    provider: Option<&'static ProviderPreset>,
    cx: &mut gpui::App,
) -> gpui::AnyElement {
    let Some(provider) = provider else {
        return v_flex().into_any_element();
    };

    let mut body = v_flex().gap(px(10.)).child(step_caption()).child(
        div()
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(colors::text())
            .child(SharedString::from(provider.name)),
    );

    // Numbered walkthrough. A checklist is easier to follow than a paragraph
    // of prose, and each line is one action on the provider's dashboard.
    let mut steps = v_flex().gap(px(6.));
    for (ix, step) in provider.steps.iter().enumerate() {
        steps = steps.child(
            h_flex()
                .items_start()
                .gap(px(8.))
                .child(
                    v_flex()
                        .size(px(16.))
                        .justify_center()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(colors::border())
                        .child(
                            div()
                                .w_full()
                                .text_align(gpui::TextAlign::Center)
                                .line_height(px(12.))
                                .text_size(px(10.))
                                .text_color(colors::text_secondary())
                                .child(SharedString::from((ix + 1).to_string())),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(13.))
                        .text_color(colors::text())
                        .child(SharedString::from(*step)),
                ),
        );
    }
    body = body.child(steps);

    if let Some(url) = provider.key_url {
        let label = if provider.key_label.is_empty() {
            "Open the provider page"
        } else {
            provider.key_label
        };
        body = body.child(
            h_flex()
                .id(SharedString::from(format!(
                    "qt-setup-key-link-{}",
                    provider.id
                )))
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(6.))
                .border_1()
                .border_color(colors::border())
                .bg(colors::bg())
                .cursor_pointer()
                .hover(|s| s.border_color(colors::primary()))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(colors::primary())
                        .child(SharedString::from(format!("{label} ↗"))),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(colors::text_secondary())
                        .child(SharedString::from("opens in your browser")),
                )
                .on_click(move |_, _, cx| cx.open_url(url)),
        );
    }

    if !provider.signup_note.is_empty() {
        body = body.child(
            div()
                .text_size(px(12.))
                .text_color(colors::text_secondary())
                .child(SharedString::from(provider.signup_note)),
        );
    }

    // A blocked provider is worth saying out loud here, before the user
    // spends time on a key that will never work from this network.
    if blocked_from_here(state.read(cx), provider) {
        body = body.child(crate::components::banner::warning_banner(
            "Blocked on your network",
            "This service does not answer from your network. A VPN is required. \
             If you do not have one, go back and pick a provider marked reachable.",
        ));
    }

    body.into_any_element()
}

/// Push key values into the visible `InputState`s.
///
/// Used after a provider switch, whose whole point is that the previous
/// service's key is gone. `reconcile` in the panel would do this on the next
/// render unless the field has focus — and clicking a provider row does not
/// necessarily take focus away from the key field.
fn sync_key_inputs(
    state: &Entity<DictState>,
    key: String,
    voice_key: String,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    if let Some(input) = state.read(cx).qt_api_key_input.clone() {
        input.update(cx, |input, cx| input.set_value(key, window, cx));
    }
    if let Some(input) = state.read(cx).qt_tts_api_key_input.clone() {
        input.update(cx, |input, cx| input.set_value(voice_key, window, cx));
    }
}

fn blocked_from_here(state: &DictState, provider: &ProviderPreset) -> bool {
    state
        .qt_setup
        .reach
        .iter()
        .find(|(id, _)| *id == provider.id)
        .and_then(|(_, r)| *r)
        == Some(dicto_translate::reach::Reach::Blocked)
}

/// Step 3: the key, the test, and — once connected — the model and voice.
fn connect_body(
    state: &Entity<DictState>,
    setup: &SetupState,
    provider: Option<&'static ProviderPreset>,
    window: &mut Window,
    cx: &mut gpui::App,
) -> gpui::AnyElement {
    let Some(provider) = provider else {
        return v_flex().into_any_element();
    };

    if setup.connected {
        return connected_body(state, setup, provider, window, cx);
    }

    let mut body = v_flex().gap(px(10.)).child(step_caption());

    if provider.keyed() {
        body = body.child(input_row(
            "API key",
            &state.read(cx).qt_api_key_input.clone().unwrap(),
            true,
            cx,
        ));
        body = body.child(
            div()
                .text_size(px(12.))
                .text_color(colors::text_secondary())
                .child(SharedString::from(format!(
                    "Stored only on this computer. It is never sent anywhere except {}.",
                    provider.name
                ))),
        );
    } else {
        body = body.child(
            div()
                .px(px(10.))
                .py(px(7.))
                .rounded(px(6.))
                .border_1()
                .border_color(colors::border())
                .bg(colors::bg())
                .text_size(px(13.))
                .text_color(colors::text())
                .child(SharedString::from(format!(
                    "No key needed for {}.",
                    provider.name
                ))),
        );
    }

    body = body.child(test_status(state.read(cx)));

    // The mockup's disclosure: the answer to "what just happened?" without
    // pushing another paragraph into the main flow.
    let details_state = state.clone();
    body = body.child(
        div()
            .id("qt-setup-test-details")
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(colors::text_secondary())
            .hover(|s| s.text_color(colors::text()))
            .child(SharedString::from("What did Test just check?"))
            .on_click(move |_, _, cx| {
                details_state.update(cx, |s, cx| {
                    s.qt_setup.show_details = !s.qt_setup.show_details;
                    cx.notify();
                });
            }),
    );
    if setup.show_details {
        body = body.child(
            div()
                .text_size(px(11.))
                .text_color(colors::text_secondary())
                .child(SharedString::from(format!(
                    "Reachability of {}, key acceptance, one real translation of \
                     “The quick brown fox…”, and the free requests left on the key \
                     today. It saves the settings only when all of them pass.",
                    provider.base_url
                ))),
        );
    }

    body.into_any_element()
}

/// The line under Test: idle, running, success, or the classified failure.
fn test_status(state: &DictState) -> gpui::AnyElement {
    match &state.qt_translation_test {
        QtKeyTest::Idle => hint_line(
            "Nothing is sent until you press Test.".to_string(),
            colors::text_secondary(),
        ),
        QtKeyTest::Running => hint_line("Testing…".to_string(), colors::text_secondary()),
        QtKeyTest::Ok(msg) => hint_line(format!("✓ Connected. {msg}"), colors::success()),
        QtKeyTest::Err(msg) => {
            let kind = classify(msg);
            let (title, next) = failure_copy(kind);
            v_flex()
                .gap(px(2.))
                .child(hint_line(format!("✗ {title}"), colors::error()))
                .child(hint_line(next.to_string(), colors::text_secondary()))
                // The provider's own words stay visible: the four cases are
                // a summary, not a replacement for the evidence.
                .child(hint_line(msg.clone(), colors::text_secondary()))
                .into_any_element()
        }
    }
}

fn connected_body(
    state: &Entity<DictState>,
    setup: &SetupState,
    provider: &'static ProviderPreset,
    window: &mut Window,
    cx: &mut gpui::App,
) -> gpui::AnyElement {
    let settings = state.read(cx).quick_translate.clone();
    let mut body = v_flex().gap(px(10.));

    let is_free = mdict_rs::settings::free::is_free(&settings.model);
    let quota = state
        .read(cx)
        .qt_key_info
        .as_ref()
        .and_then(|info| info.free_model_daily_requests)
        .map(|daily| {
            format!(
                "Free tier: {} of {} requests left today, shared by translation and voice.",
                daily.remaining, daily.limit
            )
        });

    // Same geometry as the inline warnings elsewhere: a bordered box, page
    // background, and a 2px accent on the left.
    let mut banner = v_flex()
        .w_full()
        .gap(px(4.))
        .p(px(10.))
        .rounded(px(6.))
        .border_1()
        .border_color(colors::border())
        .border_l(px(2.))
        .bg(colors::bg())
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(colors::success())
                        .child(SharedString::from(format!("✓ {} connected", provider.name))),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.))
                        .flex_wrap()
                        .children(is_free.then(|| {
                            div()
                                .text_size(px(11.))
                                .text_color(colors::success())
                                .child(SharedString::from("Free model"))
                        }))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(colors::text_secondary())
                                .child(SharedString::from(settings.model.clone())),
                        ),
                ),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(colors::text_secondary())
                .child(SharedString::from(format!(
                    "Translate into {}. Change the target language in the \
                     popup's Options panel.",
                    settings.target_lang
                ))),
        );
    if let Some(quota) = quota {
        banner = banner.child(
            div()
                .text_size(px(11.))
                .text_color(colors::text_secondary())
                .child(SharedString::from(quota)),
        );
    }
    body = body.child(banner);

    body = body.child(model_field(state, &settings, provider, cx));
    body = body.child(voice_section(state, &settings, provider, window, cx));

    // Advanced: the endpoint the preset filled in. The model and voice are
    // above already, so this is only the one field a preset can get wrong.
    if setup.advanced {
        body = body.child(divider());
        body = body.child(
            div()
                .text_size(px(11.))
                .text_color(colors::text_secondary())
                .child(SharedString::from(
                    "These already work. Change them only if you have a reason.",
                )),
        );
        body = body.child(input_row(
            "Base URL",
            &state.read(cx).qt_base_url_input.clone().unwrap(),
            false,
            cx,
        ));
    }

    let hotkey = settings.hotkey.clone();
    body.child(
        div()
            .text_size(px(12.))
            .text_color(colors::text_secondary())
            .child(SharedString::from(format!(
                "Select text anywhere, then press {hotkey}."
            ))),
    )
    .into_any_element()
}

/// The connected view's translation-model block.
///
/// Providers with a curated list get radio rows; the rest get a plain text
/// field, exactly as the mockup falls back to an input. Presented as a
/// settings section (divider + title), not as a card inside a card.
fn model_field(
    state: &Entity<DictState>,
    settings: &mdict_rs::settings::QuickTranslateSettings,
    provider: &'static ProviderPreset,
    cx: &mut gpui::App,
) -> gpui::AnyElement {
    use mdict_rs::settings::free;

    let free_state = state.clone();
    let filter = free_filter_segments("qt-setup-free-text", settings.free_only, move |want, cx| {
        free_state.update(cx, |s, cx| {
            if s.quick_translate.free_only == want {
                return;
            }
            s.quick_translate.free_only = want;
            // Do not leave the selection on a row the filter just hid.
            if want
                && !free::is_free(&s.quick_translate.model)
                && let Some(model) = provider.models.iter().find(|m| m.free)
            {
                s.quick_translate.model = model.id.to_string();
                s.reload_translator(cx);
            }
            s.qt_free_note = None;
            s.save_settings(cx);
            cx.notify();
        });
    });

    let mut section = v_flex().w_full().gap(px(4.)).child(divider()).child(
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(crate::components::quick_translate_panel::section_title(
                "Translation model",
            ))
            .child(filter),
    );

    if provider.models.is_empty() {
        let input = state.read(cx).qt_model_input.clone().unwrap();
        section = section.child(
            div()
                .py(px(4.))
                .child(input_row("Model", &input, false, cx)),
        );
    } else {
        section = section.child(
            v_flex().w_full().py(px(2.)).children(
                provider
                    .models
                    .iter()
                    .filter(|model| !settings.free_only || model.free)
                    .map(|model| {
                        model_radio_row(
                            state,
                            model,
                            settings.model == model.id,
                            settings.free_only,
                        )
                    }),
            ),
        );
        section = section.child(
            div()
                .text_size(px(11.))
                .text_color(colors::text_secondary())
                .child(SharedString::from(
                    "The list is refreshed from the provider when you test.",
                )),
        );
    }

    section.into_any_element()
}

fn model_radio_row(
    state: &Entity<DictState>,
    model: &providers::ModelOption,
    selected: bool,
    free_only: bool,
) -> gpui::AnyElement {
    let state = state.clone();
    let id = model.id;

    let mut row = h_flex()
        .id(SharedString::from(format!("qt-model-{}", model.id)))
        .w_full()
        .items_start()
        .gap(px(8.))
        .px(px(8.))
        .py(px(6.))
        .rounded(px(6.))
        .cursor_pointer();
    row = if selected {
        row.bg(colors::surface_alt())
    } else {
        row.hover(|s| s.bg(colors::hover()))
    };

    row.child(radio_circle(selected))
        .child(
            v_flex()
                .flex_1()
                .min_w(px(0.))
                .gap(px(1.))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(colors::text())
                                .child(SharedString::from(model.label)),
                        )
                        .children((!free_only).then(|| {
                            div()
                                .text_size(px(11.))
                                .text_color(if model.free {
                                    colors::success()
                                } else {
                                    colors::text_secondary()
                                })
                                .child(SharedString::from(if model.free {
                                    "Free"
                                } else {
                                    "Needs credit"
                                }))
                        })),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(colors::text_secondary())
                        .child(SharedString::from(model.id)),
                ),
        )
        .on_click(move |_, _, cx| {
            state.update(cx, |s, cx| {
                s.quick_translate.model = id.to_string();
                s.qt_free_note = None;
                s.qt_translation_test = QtKeyTest::Idle;
                s.save_settings(cx);
                s.reload_translator(cx);
                cx.notify();
            });
        })
        .into_any_element()
}

fn radio_circle(selected: bool) -> gpui::AnyElement {
    let mut circle = v_flex()
        .size(px(12.))
        .mt(px(1.))
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1();
    circle = if selected {
        circle.border_color(colors::primary())
    } else {
        circle.border_color(colors::text_secondary().opacity(0.7))
    };
    if selected {
        circle = circle.child(div().size(px(6.)).rounded(px(3.)).bg(colors::primary()));
    }
    circle.into_any_element()
}

/// The voice half of the card: one AI voice, two languages.
///
/// Providers reachable today publish one multilingual voice rather than a
/// separate English and Persian voice, so both rows show the same choice and
/// each plays its own sample. A provider without any speech model says so
/// per language, because that is where the system voice takes over.
fn voice_section(
    state: &Entity<DictState>,
    settings: &mdict_rs::settings::QuickTranslateSettings,
    provider: &'static ProviderPreset,
    window: &mut Window,
    cx: &mut gpui::App,
) -> gpui::AnyElement {
    let tts_on = settings.tts.enabled && provider.speaks();
    let toggle_state = state.clone();

    let mut section = v_flex().w_full().gap(px(4.)).child(divider());

    let mut head = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(crate::components::quick_translate_panel::section_title(
            "AI voice",
        ));
    if provider.speaks() {
        head = head.child(crate::components::quick_translate_panel::toggle_switch(
            "qt-setup-voice-toggle",
            tts_on,
            move |cx| {
                toggle_state.update(cx, |s, cx| {
                    s.quick_translate.tts.enabled = !tts_on;
                    s.save_settings(cx);
                    s.invalidate_tts_clips_for_settings(None, None);
                    cx.notify();
                });
            },
        ));
    }
    section = section.child(head);
    section = section.child(
        div()
            .text_size(px(12.))
            .text_color(colors::text_secondary())
            .child(SharedString::from(if provider.speaks() {
                "Uses the same key. English first, then the translation."
            } else {
                "None on this provider. Your computer speaks instead."
            })),
    );

    if tts_on {
        let free_state = state.clone();
        let free_on = settings.tts.free_only;
        section = section.child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(colors::text_secondary())
                        .child(SharedString::from("Voice models")),
                )
                .child(free_filter_segments(
                    "qt-setup-free-voice",
                    free_on,
                    move |want, cx| {
                        free_state.update(cx, |s, cx| {
                            s.quick_translate.tts.free_only = want;
                            s.save_settings(cx);
                            cx.notify();
                        });
                    },
                )),
        );
        section = section.child(tts_model_picker_row(settings, state, window, cx));
        if !crate::components::quick_translate_panel::tts_voices_for(settings, state, cx).is_empty()
        {
            section = section.child(tts_voice_picker_row(settings, state, window, cx));
        }
    }

    for (label, lang, sample) in [
        (
            "English",
            "en",
            "The quick brown fox jumps over the lazy dog.",
        ),
        ("Persian", "fa", "سلام! این یک تست صداست."),
    ] {
        let tts = settings.tts.clone();
        // A voice that cannot speak this language is not a voice for it:
        // the row says "system" so the promise in the design holds.
        let speaks = provider.speaks() && tts_on && crate::tts::ai_voice_speaks(Some(lang), &tts);
        let mut row = h_flex()
            .w_full()
            .items_center()
            .gap(px(8.))
            .py(px(4.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(if speaks {
                        colors::success()
                    } else {
                        colors::text_secondary()
                    })
                    .child(SharedString::from(format!(
                        "{label} {}",
                        if speaks { "✓" } else { "→ system" }
                    ))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(px(11.))
                    .text_color(colors::text_secondary())
                    .child(SharedString::from(if speaks {
                        format!("{} · {}", tts.model, tts.voice)
                    } else {
                        String::from("Your computer speaks this side.")
                    })),
            );
        if speaks {
            row = row.child(play_sample_button(
                match lang {
                    "en" => "qt-voice-sample-en",
                    _ => "qt-voice-sample-fa",
                },
                lang,
                sample.to_string(),
                tts,
            ));
        }
        section = section.child(row);
        section = section.child(
            div()
                .text_size(px(11.))
                .text_color(colors::text_secondary())
                .child(SharedString::from(sample)),
        );
    }

    section.into_any_element()
}

/// Leave a working configuration behind and close the setup modal.
fn finish_setup(state: Entity<DictState>, window: &mut Window, cx: &mut gpui::App) {
    state.update(cx, |s, cx| {
        s.qt_setup.connected = false;
        s.qt_setup.advanced = false;
        // The wizard exists to turn the feature on: leaving it off after a
        // successful setup would make the hotkey do nothing.
        s.quick_translate.enabled = true;
        s.save_settings(cx);
        s.reload_hotkey(cx);
        s.reload_translator(cx);
        cx.notify();
    });
    window.close_dialog(cx);
}

/// Open the guided setup in its own dialog.
///
/// The wizard is a one-off walk, not a settings page: a clean modal keeps the
/// form behind it untouched and gives every step the whole width. Each open
/// starts from the first step; a half-finished attempt from last week is more
/// confusing than helpful.
/// The explicit assistant action: every step, including finished ones.
pub fn open_assistant(state: Entity<DictState>, window: &mut Window, cx: &mut gpui::App) {
    let setup = SetupState::open_all(&mdict_rs::settings::current());
    open_with_steps(state, setup, window, cx);
}

/// Entry points that only need what is missing (banner, popup).
pub fn open_pending(state: Entity<DictState>, window: &mut Window, cx: &mut gpui::App) {
    let setup = SetupState::open(&mdict_rs::settings::current());
    open_with_steps(state, setup, window, cx);
}

/// Open the wizard at startup when first-run work is pending.
///
/// It replaces the separate consent prompt and the "get dictionaries"
/// dialog: one walk asks for both, plus the AI key when it is missing.
pub fn open_first_run(state: Entity<DictState>, window: &mut Window, cx: &mut gpui::App) {
    let settings = mdict_rs::settings::current();
    if pending_steps(&settings).is_empty() {
        return;
    }
    let setup = SetupState::open(&settings);
    open_with_steps(state, setup, window, cx);
}

fn open_with_steps(
    state: Entity<DictState>,
    setup: SetupState,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    state.update(cx, |s, _| {
        s.qt_setup = setup;
        s.qt_translation_test = QtKeyTest::Idle;
    });

    // Never taller than the window it lives in: a fixed 600 overflowed the
    // default window and cut the bottom of the dialog.
    let viewport_h = f32::from(window.viewport_size().height);
    let dialog_h = (viewport_h - 120.).clamp(420., 600.);
    let body_h = dialog_h - 104.;

    window.open_dialog(cx, move |dialog, _window, _cx| {
        let state = state.clone();
        dialog
            .title(div().child("Set up Dicto"))
            .w(px(560.))
            .h(px(dialog_h))
            .close_button(true)
            .overlay_closable(true)
            .content(move |content, window, cx| {
                // Body scrolls, actions stay put: the primary action must
                // never be below the fold, and a step that happens to be the
                // last one still has a way out.
                content.child(
                    v_flex()
                        .h(px(body_h))
                        .w_full()
                        .child(
                            div()
                                .id("qt-setup-modal")
                                .flex_1()
                                .min_h(px(0.))
                                .w_full()
                                .p(px(16.))
                                .overflow_y_scrollbar()
                                .child(setup_card(state.clone(), window, cx)),
                        )
                        .child(action_bar(&state, cx)),
                )
            })
    });
}

/// The dialog's fixed action row, one set per step.
fn action_bar(state: &Entity<DictState>, cx: &mut gpui::App) -> gpui::AnyElement {
    use mdict_rs::settings::TelemetryConsent;

    let setup = state.read(cx).qt_setup.clone();
    let last = setup.cursor + 1 >= setup.steps.len();
    let continue_label = if last { "Finish" } else { "Continue" };

    let actions = match setup.current() {
        WizardStep::Privacy => {
            let deny = state.clone();
            let allow = state.clone();
            h_flex()
                .gap(px(8.))
                .child(ghost_button_win(
                    "qt-wizard-privacy-deny",
                    "Don't Allow",
                    move |window, cx| {
                        crate::components::consent_dialog::set_consent(
                            TelemetryConsent::OptedOut,
                            cx,
                        );
                        advance_or_close(&deny, window, cx);
                    },
                ))
                .child(primary_button_win(
                    "qt-wizard-privacy-allow",
                    "Allow",
                    move |window, cx| {
                        crate::components::consent_dialog::set_consent(
                            TelemetryConsent::OptedIn,
                            cx,
                        );
                        advance_or_close(&allow, window, cx);
                    },
                ))
                .into_any_element()
        }
        WizardStep::Dictionaries => {
            let next = state.clone();
            h_flex()
                .child(primary_button_win(
                    "qt-wizard-dict-next",
                    continue_label,
                    move |window, cx| advance_or_close(&next, window, cx),
                ))
                .into_any_element()
        }
        WizardStep::Provider => {
            // The rows themselves move the walk on. Only the custom form has
            // something to submit, and only once it has a URL.
            if setup.provider == Some(providers::CUSTOM.id) {
                let ready = !state
                    .read(cx)
                    .quick_translate
                    .api_base_url
                    .trim()
                    .is_empty();
                if ready {
                    let next = state.clone();
                    h_flex()
                        .child(primary_button_win(
                            "qt-wizard-custom-next",
                            continue_label,
                            move |window, cx| advance_or_close(&next, window, cx),
                        ))
                        .into_any_element()
                } else {
                    h_flex()
                        .child(
                            div()
                                .px(px(12.))
                                .py(px(5.))
                                .rounded(px(6.))
                                .text_size(px(13.))
                                .text_color(colors::text_secondary())
                                .border_1()
                                .border_color(colors::border())
                                .opacity(0.5)
                                .child(SharedString::from("Continue")),
                        )
                        .into_any_element()
                }
            } else {
                h_flex().into_any_element()
            }
        }
        WizardStep::Key => {
            let back = state.clone();
            let next = state.clone();
            let provider = setup.provider.and_then(preset);
            let label = if provider.is_some_and(|p| p.keyed()) {
                "I have a key"
            } else {
                "It's running — test it"
            };
            h_flex()
                .gap(px(8.))
                .child(ghost_button_win(
                    "qt-wizard-key-back",
                    "Back",
                    move |_, cx| {
                        back.update(cx, |s, cx| {
                            s.qt_setup.go_to(WizardStep::Provider);
                            cx.notify();
                        });
                    },
                ))
                .child(primary_button_win(
                    "qt-wizard-key-next",
                    label,
                    move |_, cx| {
                        next.update(cx, |s, cx| {
                            s.qt_setup.go_to(WizardStep::Connect);
                            cx.notify();
                        });
                    },
                ))
                .into_any_element()
        }
        WizardStep::Connect if setup.connected => {
            let adv = state.clone();
            let done = state.clone();
            let try_now = state.clone();
            h_flex()
                .gap(px(8.))
                .child(ghost_button_win(
                    "qt-setup-advanced",
                    if setup.advanced {
                        "Hide advanced"
                    } else {
                        "Advanced"
                    },
                    move |_, cx| {
                        adv.update(cx, |s, cx| {
                            s.qt_setup.advanced = !s.qt_setup.advanced;
                            cx.notify();
                        });
                    },
                ))
                .child(ghost_button_win(
                    "qt-setup-done",
                    "Done",
                    move |window, cx| finish_setup(done.clone(), window, cx),
                ))
                .child(primary_button_win(
                    "qt-setup-try",
                    "Try it now",
                    move |window, cx| finish_setup(try_now.clone(), window, cx),
                ))
                .into_any_element()
        }
        WizardStep::Connect => {
            let back = state.clone();
            let test = state.clone();
            h_flex()
                .gap(px(8.))
                .child(ghost_button_win(
                    "qt-wizard-connect-back",
                    "Back",
                    move |_, cx| {
                        back.update(cx, |s, cx| {
                            s.qt_setup.go_to(WizardStep::Key);
                            cx.notify();
                        });
                    },
                ))
                .child(primary_button_win(
                    "qt-wizard-test",
                    "Test & save",
                    move |_, cx| {
                        crate::components::quick_translate_panel::run_translation_test(
                            test.clone(),
                            cx,
                        );
                    },
                ))
                .into_any_element()
        }
    };

    // The AI steps can be left for later: the banner keeps offering them.
    // Privacy is not skippable, and the dictionary step already advances
    // without requiring a file, so neither needs this.
    let skip = matches!(
        setup.current(),
        WizardStep::Provider | WizardStep::Key | WizardStep::Connect
    );

    let mut bar = h_flex()
        .w_full()
        .items_center()
        .justify_end()
        .gap(px(12.))
        .px(px(16.))
        .py(px(12.))
        .border_t_1()
        .border_color(colors::border())
        .child(actions);

    if skip {
        bar = bar.child(ghost_button_win(
            "qt-wizard-skip",
            "Skip for now",
            move |window, cx| window.close_dialog(cx),
        ));
    }

    bar.into_any_element()
}

/// Continue on a step that is also the last one closes the walk.
fn advance_or_close(state: &Entity<DictState>, window: &mut Window, cx: &mut gpui::App) {
    let last = state.update(cx, |s, cx| {
        let last = s.qt_setup.cursor + 1 >= s.qt_setup.steps.len();
        if !last {
            s.qt_setup.advance();
            cx.notify();
        }
        last
    });
    if last {
        window.close_dialog(cx);
    }
}

/// The mockup's round sample button: a 24px circle with ▶.
fn play_sample_button(
    id: &'static str,
    lang: &'static str,
    sample: String,
    tts: mdict_rs::settings::TtsSettings,
) -> gpui::AnyElement {
    v_flex()
        .id(id)
        .size(px(24.))
        .justify_center()
        .rounded(px(12.))
        .border_1()
        .border_color(colors::border())
        .cursor_pointer()
        .hover(|s| s.bg(colors::hover()))
        .child(
            div()
                .w_full()
                .text_align(gpui::TextAlign::Center)
                .line_height(px(12.))
                .text_size(px(10.))
                .text_color(colors::primary())
                .child(SharedString::from("▶")),
        )
        .on_click(move |_, _, _cx| {
            crate::tts::speak(&sample, Some(lang), Some(&tts));
        })
        .into_any_element()
}

fn primary_button_win(
    id: &'static str,
    label: impl Into<SharedString>,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> gpui::AnyElement {
    div()
        .id(id)
        .cursor_pointer()
        .px(px(12.))
        .py(px(5.))
        .rounded(px(6.))
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(colors::bg())
        .bg(colors::primary())
        .hover(|s| s.opacity(0.9))
        .child(label.into())
        .on_click(move |_, window, cx| on_click(window, cx))
        .into_any_element()
}

fn ghost_button_win(
    id: &'static str,
    label: impl Into<SharedString>,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> gpui::AnyElement {
    div()
        .id(id)
        .cursor_pointer()
        .px(px(12.))
        .py(px(5.))
        .rounded(px(6.))
        .text_size(px(13.))
        .text_color(colors::text())
        .border_1()
        .border_color(colors::border())
        .hover(|s| s.bg(colors::hover()))
        .child(label.into())
        .on_click(move |_, window, cx| on_click(window, cx))
        .into_any_element()
}
