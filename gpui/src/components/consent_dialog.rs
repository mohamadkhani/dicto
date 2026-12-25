//! First-run telemetry consent, shown as a step of the setup wizard.
//!
//! Shown exactly once, on launch, when [`TelemetryConsent`] is `Undecided`
//! (true for both fresh installs and upgraders whose pre-telemetry
//! `settings.toml` lacks the field). The user makes an explicit choice:
//!
//! - **Allow** → persists `OptedIn` and re-inits telemetry so events start
//!   flowing immediately (no restart).
//! - **Don't Allow** → persists `OptedOut`.
//! - **close/X** → treated as `OptedOut` (implicit, respectful "not now, and
//!   don't ask again"). The user can still flip it on later via the
//!   Settings → General tab.
//!
//! Closing → `OptedOut` means the dialog never nags: it appears at most once
//! per installation, on the first launch where consent is undecided.

use gpui::{FontWeight, IntoElement, ParentElement, SharedString, Styled, div, px};
use gpui_component::{h_flex, v_flex};

use crate::colors;

/// The consent explanation, shared by the standalone dialog and the setup
/// wizard. Buttons are left to the caller: the dialog closes itself, the
/// wizard advances to the next step.
pub(crate) fn consent_body() -> gpui::AnyElement {
    v_flex()
        .w_full()
        .gap(px(14.))
        .child(
            div()
                .text_size(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors::text())
                .child(SharedString::from("Help improve Dicto")),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_color(colors::text_secondary())
                .child(SharedString::from(
                    "Allow Dicto to collect anonymous usage statistics? \
                     This helps fix bugs and prioritize features. You can \
                     change this anytime in Settings \u{2192} Telemetry.",
                )),
        )
        .child(summary_list(
            "What we collect",
            &[
                "Lookups performed (count only)",
                "Pronunciation plays and playback failures",
                "Dictionaries imported (count, never names)",
                "Operating system, app version, system locale",
                "Indexing/import errors (paths stripped)",
            ],
        ))
        .child(summary_list(
            "What we never collect",
            &[
                "Which words you look up",
                "Dictionary contents or names",
                "Your name, username, or personal data",
            ],
        ))
        .into_any_element()
}

/// Persist a consent decision and re-initialize the global telemetry client
/// so the choice takes effect immediately in the current process — opt-in
/// starts an `AptabaseClient` and events begin flowing without a restart;
/// opt-out swaps in `NullTelemetry` and pending events stop. Either way the
/// persisted decision is also picked up on next launch. Also used by the
/// General settings tab's Allow / Don't Allow buttons.
pub(crate) fn set_consent(consent: mdict_rs::settings::TelemetryConsent, _cx: &mut gpui::App) {
    if let Err(e) = mdict_rs::settings::update_consent(consent) {
        tracing::warn!("telemetry: failed to persist consent: {e}");
        return;
    }
    let settings = mdict_rs::settings::current();
    let opted_in = matches!(
        settings.telemetry_consent,
        mdict_rs::settings::TelemetryConsent::OptedIn
    );
    dicto_telemetry::init(
        opted_in,
        settings.installation_id.unwrap_or_default(),
        env!("APP_VERSION").to_string(),
    );
}

fn summary_list(title: &str, items: &[&str]) -> gpui::AnyElement {
    let mut list = v_flex().gap(px(2.));
    for item in items {
        list = list.child(
            h_flex()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(colors::text())
                .child(
                    div()
                        .text_color(colors::text_secondary())
                        .child(SharedString::from("\u{2022}")),
                )
                .child(SharedString::from((*item).to_string())),
        );
    }
    v_flex()
        .w_full()
        .gap(px(3.))
        .child(
            div()
                .text_size(px(11.))
                .text_color(colors::text_secondary())
                .child(SharedString::from(title.to_string())),
        )
        .child(list)
        .into_any_element()
}
