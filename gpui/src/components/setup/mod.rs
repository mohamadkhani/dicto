//! The first-run setup wizard.
//!
//! One modal asks for the first-run work that is still missing — privacy,
//! dictionaries, the AI key — and leaves out what is already done. The step
//! list and its rules are in [`state`]; this module renders it and opens the
//! dialog. The dictionary Import/Download panels and the consent explanation
//! are the same components the settings tabs use.

use gpui::{
    AppContext as _, AsyncApp, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::Sizable as _;
use gpui_component::WindowExt as _;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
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
/// flight or once results exist, so every render of the AI step is free to
/// call it.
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

    // One top-level step (AI alone, e.g. the settings assistant on a
    // configured install) would be a row with a single circle: skip it and
    // let the sub-steps be the progress row.
    if setup.steps.len() > 1 {
        content = content.child(stepper(&setup, &state, window));
    }

    if setup.current() == WizardStep::Ai {
        // When AI is the only top-level step (e.g. the settings assistant on
        // a configured install), the main card is hidden: the sub-steps then
        // carry the progress display and get the prominent card style.
        content = content.child(ai_stepper(&setup, &state, window, setup.steps.len() == 1));
        content = content.child(match setup.ai_step {
            AiStep::Provider => choose_body(&state, &setup, cx),
            AiStep::Key => key_body(&state, provider, window, cx),
            AiStep::Connect => connect_body(&state, &setup, provider, window, cx),
        });
    } else {
        content = content.child(match setup.current() {
            WizardStep::Privacy => privacy_step(&state),
            WizardStep::Dictionaries => dictionaries_step(&state, &setup, window, cx),
            WizardStep::Ai => unreachable!("handled above"),
        });
    }

    if setup.current() == WizardStep::Ai && setup.ai_step == AiStep::Provider {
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

/// Vertical shift that puts a digit's ink in the middle of its line box.
///
/// GPUI centres the line box on the baseline, and the baseline sits so that
/// the font's ascent is above it and its descent below it. A digit's ink is
/// much shorter than that ascent, so its centre ends up above the box
/// centre by `(ascent - descent - ink_height) / 2`. Moving the digit down
/// by that amount centres the visible ink, not the em box. `descent` is
/// reported with a negative sign on some backends, so its magnitude is used.
fn digit_nudge(window: &Window, font_size: gpui::Pixels) -> gpui::Pixels {
    let text_system = window.text_system();
    let font_id = text_system.resolve_font(&window.text_style().font());
    let ascent = text_system.ascent(font_id, font_size);
    let descent = text_system.descent(font_id, font_size).abs();
    // Vazirmatn's lining digits reach ~90% of cap height.
    let ink_height = text_system.cap_height(font_id, font_size) * 0.9;
    (descent + ink_height - ascent) / 2.
}

/// A round badge with a number, the digit centred on its ink.
fn numbered_circle(
    window: &Window,
    number: usize,
    diameter: f32,
    font_size: f32,
    color: gpui::Hsla,
) -> gpui::AnyElement {
    h_flex()
        .size(px(diameter))
        .items_center()
        .justify_center()
        .rounded(px(diameter / 2.))
        .border_1()
        .border_color(color)
        .child(
            div()
                .relative()
                .top(digit_nudge(window, px(font_size)))
                .text_size(px(font_size))
                .text_color(color)
                .child(SharedString::from(number.to_string())),
        )
        .into_any_element()
}

/// A filled variant for the active level-1 step.
fn numbered_circle_filled(
    window: &Window,
    number: usize,
    diameter: f32,
    font_size: f32,
) -> gpui::AnyElement {
    h_flex()
        .size(px(diameter))
        .items_center()
        .justify_center()
        .rounded(px(diameter / 2.))
        .bg(colors::primary())
        .child(
            div()
                .relative()
                .top(digit_nudge(window, px(font_size)))
                .text_size(px(font_size))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors::bg())
                .child(SharedString::from(number.to_string())),
        )
        .into_any_element()
}

/// A round badge with a check mark (SVG, so it is centred by the box).
fn check_circle(diameter: f32, color: gpui::Hsla) -> gpui::AnyElement {
    h_flex()
        .size(px(diameter))
        .items_center()
        .justify_center()
        .rounded(px(diameter / 2.))
        .border_1()
        .border_color(color)
        .child(
            Icon::new(IconName::Check)
                .text_color(color)
                .size(px(diameter * 0.58)),
        )
        .into_any_element()
}

/// Where a stepper segment goes when clicked. Only finished steps get a
/// click target (to revisit them); the current and future segments do not.
#[derive(Clone, Copy)]
enum StepAction {
    Top(WizardStep),
    Ai(AiStep),
}

/// Inputs for one prominent stepper segment.
struct SegmentProps<'a> {
    id: String,
    label: &'static str,
    number: usize,
    done: bool,
    active: bool,
    action: StepAction,
    state: &'a Entity<DictState>,
}

/// One segment of the prominent card stepper.
///
/// The same visual language for level 1 (the wizard's main steps) and for
/// level 2 when it stands alone (AI as the only step): a surface card with
/// equal-width segments, a small numbered (or checked) circle, and a primary
/// tint on the active segment.
fn step_segment(window: &Window, p: SegmentProps<'_>) -> gpui::AnyElement {
    let SegmentProps {
        id,
        label,
        number,
        done,
        active,
        action,
        state,
    } = p;
    let color = if done {
        colors::success()
    } else if active {
        colors::text()
    } else {
        colors::text_secondary()
    };
    let badge = if done {
        check_circle(18., color)
    } else if active {
        numbered_circle_filled(window, number, 18., 10.)
    } else {
        numbered_circle(window, number, 18., 10., color)
    };

    let seg = h_flex()
        .flex_1()
        .h(px(32.))
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(px(6.))
        .child(badge)
        .child(
            div()
                .text_size(px(12.))
                .text_color(color)
                .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                .child(SharedString::from(label)),
        );
    let seg = if active {
        seg.bg(colors::primary().opacity(0.14))
            .border_1()
            .border_color(colors::primary().opacity(0.45))
    } else if done {
        seg.hover(|h| h.bg(colors::hover()))
    } else {
        seg
    };

    if done {
        let go_state = state.clone();
        seg.id(SharedString::from(id))
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                go_state.update(cx, |s, cx| {
                    // A sample button disappears when leaving the connected
                    // screen; its audio must not keep playing under the next
                    // step.
                    s.stop_sample_clips();
                    match action {
                        StepAction::Top(step) => s.qt_setup.go_to(step),
                        StepAction::Ai(step) => s.qt_setup.go_to_ai(step),
                    }
                    cx.notify();
                });
            })
            .into_any_element()
    } else {
        seg.into_any_element()
    }
}

/// The prominent progress row: a surface card with equal-width segments.
fn stepper(setup: &SetupState, state: &Entity<DictState>, window: &Window) -> gpui::AnyElement {
    let mut row = h_flex().w_full().items_center().gap(px(4.));
    for (ix, step) in setup.steps.iter().enumerate() {
        row = row.child(step_segment(
            window,
            SegmentProps {
                id: format!("qt-wizard-step-{ix}"),
                label: step.label(),
                number: ix + 1,
                done: ix < setup.cursor,
                active: ix == setup.cursor,
                action: StepAction::Top(*step),
                state,
            },
        ));
    }

    v_flex()
        .w_full()
        .p(px(4.))
        .rounded(px(8.))
        .bg(colors::surface())
        .border_1()
        .border_color(colors::border())
        .child(row)
        .into_any_element()
}

/// The AI step's sub-steps: Provider → Key → Connect.
///
/// Next to the main stepper it is a quiet breadcrumb — no card, no numbers,
/// so it never competes with the real progress row. When AI is the only
/// step (the main stepper is hidden) it takes the prominent card style so
/// the user can still see where they are in the three sub-steps.
fn ai_stepper(
    setup: &SetupState,
    state: &Entity<DictState>,
    window: &Window,
    prominent: bool,
) -> gpui::AnyElement {
    const ORDER: [AiStep; 3] = [AiStep::Provider, AiStep::Key, AiStep::Connect];
    let pos = |step: AiStep| ORDER.iter().position(|s| *s == step).unwrap_or(0);
    let current = pos(setup.ai_step);

    if prominent {
        let mut row = h_flex().w_full().items_center().gap(px(4.));
        for (ix, step) in ORDER.iter().enumerate() {
            row = row.child(step_segment(
                window,
                SegmentProps {
                    id: format!("qt-wizard-ai-step-{ix}"),
                    label: step.label(),
                    number: ix + 1,
                    done: ix < current,
                    active: ix == current,
                    action: StepAction::Ai(*step),
                    state,
                },
            ));
        }
        return v_flex()
            .w_full()
            .p(px(4.))
            .rounded(px(8.))
            .bg(colors::surface())
            .border_1()
            .border_color(colors::border())
            .child(row)
            .into_any_element();
    }

    let mut row = h_flex().items_center().gap(px(6.));
    for (ix, step) in ORDER.iter().enumerate() {
        let done = ix < current;
        let active = ix == current;
        let color = if done {
            colors::success()
        } else if active {
            colors::text()
        } else {
            colors::text_secondary()
        };

        let label = div()
            .text_size(px(11.))
            .text_color(color)
            .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
            .child(SharedString::from(step.label()));
        let item = h_flex().items_center().child(label);
        let item = if done {
            let go_state = state.clone();
            let target = *step;
            item.id(SharedString::from(format!("qt-wizard-ai-step-{ix}")))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    go_state.update(cx, |s, cx| {
                        s.stop_sample_clips();
                        s.qt_setup.go_to_ai(target);
                        cx.notify();
                    });
                })
                .into_any_element()
        } else {
            item.into_any_element()
        };
        row = row.child(item);

        if ix + 1 < ORDER.len() {
            row = row.child(
                div()
                    .text_size(px(11.))
                    .text_color(colors::border())
                    .child(SharedString::from("›")),
            );
        }
    }

    h_flex().w_full().py(px(2.)).child(row).into_any_element()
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
        list = list.child(provider_row(state, preset, reach, setup.probing));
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
) -> gpui::AnyElement {
    let state = state.clone();
    let id = preset.id;

    let row = h_flex()
        .id(SharedString::from(format!("qt-setup-pick-{id}")))
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(10.))
        .px(px(12.))
        .py(px(9.))
        .cursor_pointer()
        .hover(|s| s.bg(colors::hover()))
        .border_b_1()
        .border_color(colors::border());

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
            s.qt_setup.go_to_ai(AiStep::Key);
            s.qt_setup.connected = false;
            s.qt_setup.advanced = false;
            // The provider's endpoint and key were just replaced: a test
            // still in flight describes the previous service, and the old
            // target's model list / running load no longer fits. A voice
            // endpoint of its own keeps its list.
            s.reset_translation_test();
            s.qt_models_loaded_for = None;
            s.invalidate_models_load();
            if s.quick_translate.tts.api_base_url == s.quick_translate.api_base_url {
                s.qt_tts_models_loaded_for = None;
                s.invalidate_tts_models_load();
            }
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
    window: &Window,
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
                .child(numbered_circle(
                    window,
                    ix + 1,
                    16.,
                    10.,
                    colors::text_secondary(),
                ))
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
                s.reset_translation_test();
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
                s.reset_translation_test();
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
                            // Same rule as the settings tab: a paid model the
                            // filter just hid must not stay selected and keep
                            // playing. A changed voice also stops the sample
                            // clips and drops the old "Test voice" result.
                            let (switched, model_changed) = {
                                let before = s.quick_translate.tts.model.clone();
                                let switched =
                                    crate::components::quick_translate_panel::apply_tts_free_filter(
                                        s, want,
                                    );
                                (switched, switched && s.quick_translate.tts.model != before)
                            };
                            if switched {
                                s.invalidate_tts_clips_for_settings(None, None);
                            }
                            if model_changed {
                                s.stop_sample_clips();
                            }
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
        // A voice with no name of its own takes the model's default: show
        // just the model instead of a dangling "model · " separator.
        let voice_label = if tts.voice.is_empty() {
            tts.model.clone()
        } else {
            format!("{} · {}", tts.model, tts.voice)
        };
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
                        voice_label
                    } else {
                        String::from("Your computer speaks this side.")
                    })),
            );
        if speaks {
            let snapshot = if lang == "en" {
                state.read(cx).playback_sample_en.snapshot()
            } else {
                state.read(cx).playback_sample_fa.snapshot()
            };
            row = row.child(play_sample_button(
                state,
                match lang {
                    "en" => "qt-voice-sample-en",
                    _ => "qt-voice-sample-fa",
                },
                lang,
                sample.to_string(),
                tts,
                snapshot,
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
        s.stop_sample_clips();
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

/// The explicit assistant action (Settings → General): every step,
/// including finished ones, starting from Privacy.
///
/// The wizard is a one-off walk, not a settings page: a clean modal keeps the
/// form behind it untouched and gives every step the whole width.
pub fn open_assistant(state: Entity<DictState>, window: &mut Window, cx: &mut gpui::App) {
    let setup = SetupState::open_all(&mdict_rs::settings::current());
    open_with_steps(state, setup, window, cx);
}

/// Entry points that only need what is missing (banner, popup).
///
/// The user asked for the AI setup explicitly here, so the walk always
/// includes the AI step — even after a previous "Skip for now" or "Later"
/// dismissed the automatic first-run prompt. It starts at the first pending
/// step, which is the AI step when nothing else is missing.
pub fn open_pending(state: Entity<DictState>, window: &mut Window, cx: &mut gpui::App) {
    let mut setup = SetupState::open(&mdict_rs::settings::current());
    if !setup.has_ai() {
        setup.steps.push(WizardStep::Ai);
    }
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
        s.stop_sample_clips();
        s.qt_setup = setup;
        // A fresh walk starts with no test shown; any test still in flight
        // from a previous open must not land in it.
        s.reset_translation_test();
    });

    // Never taller than the window it lives in: the card is positioned at
    // `margin_top` and is not shrunk to fit, so size it from the window on
    // every render (see `fit_dialog`); the builder re-runs when the window
    // resizes.
    let close_state = state.clone();
    window.open_dialog(cx, move |dialog, window, _cx| {
        let state = state.clone();
        let close_state = close_state.clone();
        let fit = crate::components::dialog_fit::fit_dialog(window, 560., 600.);
        dialog
            .title(div().child("Set up Dicto"))
            .w(fit.width)
            .h(fit.height)
            .margin_top(fit.margin_top)
            .close_button(true)
            .overlay_closable(true)
            // The dialog can close without going through our buttons (X,
            // Escape, overlay click): stop a sample that is still playing
            // so audio does not outlive its button, and record an implicit
            // privacy choice, exactly as the standalone consent dialog did.
            .on_close(move |_, _, cx| {
                let on_privacy = close_state.read(cx).qt_setup.current() == WizardStep::Privacy;
                // Only when the user never pressed Allow / Don't Allow: those
                // already persisted their choice before closing. Closing the
                // privacy step without choosing means "don't ask again", so
                // the first-run wizard does not reopen just for privacy.
                if on_privacy
                    && matches!(
                        mdict_rs::settings::current().telemetry_consent,
                        mdict_rs::settings::TelemetryConsent::Undecided
                    )
                {
                    crate::components::consent_dialog::set_consent(
                        mdict_rs::settings::TelemetryConsent::OptedOut,
                        cx,
                    );
                }
                close_state.update(cx, |s, cx| {
                    s.stop_sample_clips();
                    cx.notify();
                });
            })
            .content(move |content, window, cx| {
                // Body scrolls, actions stay put: the primary action must
                // never be below the fold, and a step that happens to be the
                // last one still has a way out. The column takes whatever
                // height the dialog's content area has, rather than a
                // guessed fixed height — a guess smaller than the real area
                // left an empty strip under the action bar and made a short
                // step scroll by that difference.
                content.child(
                    v_flex()
                        .flex_1()
                        .min_h(px(0.))
                        .w_full()
                        .child(
                            div().flex_1().min_h(px(0.)).w_full().child(
                                div()
                                    .id("qt-setup-modal")
                                    .size_full()
                                    .p(px(16.))
                                    .overflow_y_scrollbar()
                                    .child(setup_card(state.clone(), window, cx)),
                            ),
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
    let next_label = if setup.at_end() { "Finish" } else { "Next" };
    // The privacy and dictionary screens have no Back button: privacy is
    // decided by Allow / Don't Allow, and nothing comes before the
    // dictionary screen.
    let current = setup.current();

    let actions = match current {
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
                    next_label,
                    move |window, cx| advance_or_close(&next, window, cx),
                ))
                .into_any_element()
        }
        WizardStep::Ai => match setup.ai_step {
            AiStep::Provider => {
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
                                next_label,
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
                                    .child(SharedString::from("Next")),
                            )
                            .into_any_element()
                    }
                } else {
                    h_flex().into_any_element()
                }
            }
            AiStep::Key => {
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
                                s.qt_setup.go_to_ai(AiStep::Provider);
                                cx.notify();
                            });
                        },
                    ))
                    .child(primary_button_win(
                        "qt-wizard-key-next",
                        label,
                        move |_, cx| {
                            next.update(cx, |s, cx| {
                                s.qt_setup.go_to_ai(AiStep::Connect);
                                cx.notify();
                            });
                        },
                    ))
                    .into_any_element()
            }
            AiStep::Connect if setup.connected => {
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
            AiStep::Connect => {
                let back = state.clone();
                let test = state.clone();
                let running = matches!(state.read(cx).qt_translation_test, QtKeyTest::Running);
                h_flex()
                    .gap(px(8.))
                    .child(ghost_button_win(
                        "qt-wizard-connect-back",
                        "Back",
                        move |_, cx| {
                            back.update(cx, |s, cx| {
                                s.stop_sample_clips();
                                s.qt_setup.go_to_ai(AiStep::Key);
                                cx.notify();
                            });
                        },
                    ))
                    .child(if running {
                        // A test is already in flight: the button stays
                        // visible but inert so a double click cannot send a
                        // second request against the same key.
                        primary_button_disabled("qt-wizard-test", "Testing…")
                    } else {
                        primary_button_win("qt-wizard-test", "Test & save", move |_, cx| {
                            crate::components::quick_translate_panel::run_translation_test(
                                test.clone(),
                                cx,
                            );
                        })
                    })
                    .into_any_element()
            }
        },
    };

    // The AI step can be skipped as a whole; the settings entry in the
    // banner's "Set up" and the Setup assistant still open it. Privacy is not
    // skippable, and the dictionary step already advances without requiring a
    // file.
    let skip = current == WizardStep::Ai;

    // Positions never change between steps: Skip (when there is one) is the
    // leftmost button, the primary action stays at the far right. Clicking
    // "Next" twice therefore never lands on Skip.
    let mut bar = h_flex()
        .w_full()
        .items_center()
        .justify_end()
        .gap(px(12.))
        .px(px(16.))
        .py(px(12.))
        .border_t_1()
        .border_color(colors::border());

    if skip {
        let skip_state = state.clone();
        bar = bar.child(ghost_button_win(
            "qt-wizard-skip",
            "Skip for now",
            move |window, cx| {
                skip_state.update(cx, |s, cx| {
                    s.stop_sample_clips();
                    // Skipping the AI step is the same decision as "Later" on
                    // the hint banner: persist it so the first-run walk stops
                    // asking and the banner stays hidden.
                    s.ai_setup_hint_dismissed = true;
                    s.save_settings(cx);
                    cx.notify();
                });
                window.close_dialog(cx);
            },
        ));
    }

    bar.child(actions).into_any_element()
}

/// Move one screen forward; on the last screen close the walk.
fn advance_or_close(state: &Entity<DictState>, window: &mut Window, cx: &mut gpui::App) {
    let done = state.update(cx, |s, cx| {
        let moved = s.qt_setup.advance();
        if moved {
            cx.notify();
        }
        !moved
    });
    if done {
        window.close_dialog(cx);
    }
}

/// The round sample button on each voice row.
///
/// It runs through the popup's `PlaybackController` pipeline, so the same
/// states apply: a spinning loader while synthesizing (clicks ignored), a
/// pause icon while playing, play to resume, and undo-2 to replay without a
/// second request. Icons are Lucide SVGs — a "▶" text glyph was invisible in
/// the runtime UI font.
fn play_sample_button(
    state: &Entity<DictState>,
    id: &'static str,
    lang: &'static str,
    sample: String,
    tts: mdict_rs::settings::TtsSettings,
    snapshot: crate::playback::PlaybackSnapshot,
) -> gpui::AnyElement {
    use crate::components::translate_popup::playback::{clip_stale, spawn_speak_on};
    use crate::playback::PlaybackState;

    let is_en = lang == "en";
    // A clip synthesized for another text/voice is stale: the button must
    // mean "synthesize new", never pause or replay the wrong audio.
    let stale = clip_stale(&snapshot, &sample, &tts);
    let (icon, loading) = if stale {
        ("icons/play.svg", false)
    } else {
        match snapshot.0 {
            PlaybackState::Idle | PlaybackState::Error(_) => ("icons/play.svg", false),
            PlaybackState::Loading => ("", true),
            PlaybackState::Playing { .. } => ("icons/pause.svg", false),
            PlaybackState::Paused { .. } => ("icons/play.svg", false),
            PlaybackState::Ended { .. } => ("icons/undo-2.svg", false),
        }
    };

    let mut btn = v_flex()
        .id(id)
        .size(px(24.))
        .items_center()
        .justify_center()
        .rounded(px(12.))
        .border_1()
        .border_color(colors::border());
    if loading {
        // Still synthesizing: a spinning loader replaces the icon and the
        // button is inert (no handler) so a second click cannot start a
        // duplicate request.
        btn = btn.opacity(0.75).cursor_default().child(
            gpui_component::spinner::Spinner::new()
                .with_size(px(12.))
                .color(colors::primary()),
        );
        return btn.into_any_element();
    }
    btn = btn.child(
        gpui::svg()
            .path(icon)
            .size(px(12.))
            .text_color(colors::primary()),
    );

    btn.hover(|s| s.bg(colors::hover()))
        .cursor_pointer()
        .on_click({
            let state = state.clone();
            let sample = sample.clone();
            let tts = tts.clone();
            let lang = lang.to_string();
            move |_, _, cx| {
                let controller = sample_controller(is_en);
                let snapshot = controller.0(state.read(cx)).snapshot();
                if clip_stale(&snapshot, &sample, &tts) {
                    spawn_speak_on(
                        state.clone(),
                        controller.0,
                        controller.1,
                        sample.clone(),
                        Some(lang.clone()),
                        tts.clone(),
                        cx,
                    );
                    return;
                }
                match snapshot.0 {
                    PlaybackState::Loading => {}
                    PlaybackState::Idle | PlaybackState::Error(_) => spawn_speak_on(
                        state.clone(),
                        controller.0,
                        controller.1,
                        sample.clone(),
                        Some(lang.clone()),
                        tts.clone(),
                        cx,
                    ),
                    PlaybackState::Playing { .. }
                    | PlaybackState::Paused { .. }
                    | PlaybackState::Ended { .. } => {
                        state.update(cx, |s, cx| {
                            controller.1(s).toggle_pause();
                            cx.notify();
                        });
                    }
                }
            }
        })
        .into_any_element()
}

/// The controller pair for a wizard voice sample, in the shape
/// [`spawn_speak_on`] expects.
type SampleController = (
    for<'a> fn(&'a DictState) -> &'a crate::playback::PlaybackController,
    for<'a> fn(&'a mut DictState) -> &'a mut crate::playback::PlaybackController,
);

fn sample_controller(is_en: bool) -> SampleController {
    if is_en {
        (
            |s: &DictState| &s.playback_sample_en,
            |s: &mut DictState| &mut s.playback_sample_en,
        )
    } else {
        (
            |s: &DictState| &s.playback_sample_fa,
            |s: &mut DictState| &mut s.playback_sample_fa,
        )
    }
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

/// The primary button in its in-flight state: same footprint and colors,
/// but inert (no click handler, default cursor) and dimmed.
fn primary_button_disabled(id: &'static str, label: impl Into<SharedString>) -> gpui::AnyElement {
    div()
        .id(id)
        .cursor_default()
        .px(px(12.))
        .py(px(5.))
        .rounded(px(6.))
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(colors::bg())
        .bg(colors::primary())
        .opacity(0.55)
        .child(label.into())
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
