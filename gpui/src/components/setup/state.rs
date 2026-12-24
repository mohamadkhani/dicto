//! Where the setup walk is, and the rules that build it.
//!
//! Kept free of gpui so the ordering and failure rules stay unit-testable.
//! The wizard's rendering lives in the parent module.

use mdict_rs::settings::providers::{self, PRESETS, ProviderPreset};

/// One step of the guided card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WizardStep {
    Privacy,
    Dictionaries,
    Provider,
    Key,
    Connect,
}

impl WizardStep {
    pub(crate) fn label(self) -> &'static str {
        match self {
            WizardStep::Privacy => "Privacy",
            WizardStep::Dictionaries => "Dictionaries",
            WizardStep::Provider => "AI provider",
            WizardStep::Key => "AI key",
            WizardStep::Connect => "AI connect",
        }
    }
}

/// Everything the guided setup remembers between renders.
///
/// The step list is a snapshot taken when the modal opens, so a step that
/// becomes satisfied while the user is inside (picking a provider, granting
/// consent) cannot make the list shrink under the cursor. On the next open,
/// [`pending_steps`] simply leaves satisfied work out.
#[derive(Debug, Clone, Default)]
pub struct SetupState {
    pub steps: Vec<WizardStep>,
    pub cursor: usize,
    /// Preset id (`openrouter`, `github`, …), not a display name.
    pub provider: Option<&'static str>,
    /// Probe result per preset id. `None` means "still checking".
    pub reach: Vec<(&'static str, Option<dicto_translate::reach::Reach>)>,
    pub probing: bool,
    /// The full form is open under the card (base URL and friends).
    pub advanced: bool,
    /// The last Test on the Connect step passed. Sticky: changing a model
    /// afterwards does not send the user back to the key step.
    pub connected: bool,
    /// The "What did Test just check?" explanation is open.
    pub show_details: bool,
    /// Dictionaries step: 0 = import, 1 = download.
    pub dict_tab: usize,
}

impl SetupState {
    /// Build the walk for the current settings.
    ///
    /// Only unfinished first-run work is included: a decided privacy choice,
    /// at least one dictionary, and a working AI provider are each skipped.
    /// When nothing is pending the assistant still opens the AI walk, because
    /// changing providers is exactly what the settings entry is for.
    /// The walk the app offers on its own: only work that is still missing.
    pub fn open(settings: &mdict_rs::settings::Settings) -> Self {
        Self::build(settings, false)
    }

    /// The walk behind the explicit "Setup assistant" action: every step,
    /// including ones already finished, so the user can revisit them.
    pub fn open_all(settings: &mdict_rs::settings::Settings) -> Self {
        Self::build(settings, true)
    }

    fn build(settings: &mdict_rs::settings::Settings, full: bool) -> Self {
        let pending = pending_steps(settings);
        let steps = if full {
            all_steps()
        } else if pending.is_empty() {
            ai_steps()
        } else {
            pending.clone()
        };

        let mut setup = Self {
            steps,
            ..Self::default()
        };

        // The explicit assistant always starts at the top: seeing the whole
        // walk is the point of pressing "Open". The automatic first-run walk
        // still starts at the first missing step.
        let start = if full {
            WizardStep::Privacy
        } else {
            pending.first().copied().unwrap_or(WizardStep::Provider)
        };
        setup.go_to(start);

        // An interrupted AI setup continues where it stopped instead of
        // asking for the provider again. A URL that matches no built-in
        // preset is the custom endpoint, not an unknown state.
        let base = settings.quick_translate.api_base_url.trim();
        if matches!(
            start,
            WizardStep::Provider | WizardStep::Key | WizardStep::Connect
        ) && !settings.quick_translate.is_ready()
            && !base.is_empty()
        {
            setup.provider = Some(
                providers::detect(base)
                    .map(|p| p.id)
                    .unwrap_or(providers::CUSTOM.id),
            );
            if settings.quick_translate.api_key.is_empty() {
                setup.go_to(WizardStep::Key);
            } else {
                setup.go_to(WizardStep::Connect);
            }
        }
        setup
    }

    pub fn current(&self) -> WizardStep {
        self.steps
            .get(self.cursor)
            .copied()
            .unwrap_or(WizardStep::Provider)
    }

    pub fn has_ai(&self) -> bool {
        self.steps.iter().any(|step| {
            matches!(
                step,
                WizardStep::Provider | WizardStep::Key | WizardStep::Connect
            )
        })
    }

    pub fn advance(&mut self) {
        if self.cursor + 1 < self.steps.len() {
            self.cursor += 1;
        }
    }

    pub fn go_to(&mut self, step: WizardStep) {
        if let Some(ix) = self.steps.iter().position(|s| *s == step) {
            self.cursor = ix;
        }
    }
}

/// Every step, in order. Used by the explicit assistant action.
pub fn all_steps() -> Vec<WizardStep> {
    vec![
        WizardStep::Privacy,
        WizardStep::Dictionaries,
        WizardStep::Provider,
        WizardStep::Key,
        WizardStep::Connect,
    ]
}

/// The three AI steps, for the fallback walk when only the provider matters.
fn ai_steps() -> Vec<WizardStep> {
    vec![WizardStep::Provider, WizardStep::Key, WizardStep::Connect]
}

/// First-run work that is still unfinished, in the order it is asked for.
pub fn pending_steps(settings: &mdict_rs::settings::Settings) -> Vec<WizardStep> {
    let mut steps = Vec::new();
    if matches!(
        settings.telemetry_consent,
        mdict_rs::settings::TelemetryConsent::Undecided
    ) {
        steps.push(WizardStep::Privacy);
    }
    if settings.dictionaries.is_empty() {
        steps.push(WizardStep::Dictionaries);
    }
    if !settings.quick_translate.is_ready() {
        steps.extend([WizardStep::Provider, WizardStep::Key, WizardStep::Connect]);
    }
    steps
}

/// The preset with this id, if it is a built-in.
pub fn preset(id: &str) -> Option<&'static ProviderPreset> {
    if id == providers::CUSTOM.id {
        return Some(&providers::CUSTOM);
    }
    PRESETS.iter().find(|p| p.id == id)
}

/// The provider list, reachable services first.
///
/// The probe decides the order and the built-in order breaks ties, so the
/// list never shuffles while checking. Nothing here asks the user about their
/// network: the per-row labels and the Test button carry that information.
pub fn order(
    reach: &[(&'static str, Option<dicto_translate::reach::Reach>)],
) -> Vec<&'static ProviderPreset> {
    use dicto_translate::reach::Reach;

    let rank = |p: &ProviderPreset| match reach.iter().find(|(id, _)| *id == p.id) {
        Some((_, Some(Reach::Reachable))) => 0,
        // Still checking: keep the built-in order rather than guessing.
        Some((_, None)) | None => 1,
        Some((_, Some(_))) => 2,
    };
    let mut sorted: Vec<&'static ProviderPreset> = PRESETS.iter().collect();
    sorted.sort_by_key(|p| rank(p));
    sorted
}

/// What went wrong with a Test, in the terms the card can act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// 401, or "invalid api key" — the key is wrong.
    KeyRejected,
    /// 403 / 451 — the network or the origin is refused. No key fixes it.
    Blocked,
    /// 429, or "rate limit" — wait.
    RateLimited,
    /// 402, or "insufficient credit" — top up.
    NoCredit,
    /// Something else: show the provider's own words.
    Other,
}

/// Read the provider's error text as one of the four situations the card
/// knows how to answer.
///
/// The status code is the reliable signal, and the API errors carry it in
/// their message (`"HTTP 403: …"`, `"API error 401 Unauthorized: …"`). The
/// word checks are a fallback for providers that report the reason without
/// a code.
pub fn classify(message: &str) -> FailureKind {
    for token in message.split(|c: char| !c.is_ascii_digit()) {
        let Ok(code) = token.parse::<u16>() else {
            continue;
        };
        if token.len() != 3 || !(100..600).contains(&code) {
            continue;
        }
        return match code {
            401 => FailureKind::KeyRejected,
            402 => FailureKind::NoCredit,
            403 | 451 => FailureKind::Blocked,
            429 => FailureKind::RateLimited,
            // Any other status is an ordinary failure; the message below
            // says what the provider said.
            _ => FailureKind::Other,
        };
    }

    let lower = message.to_ascii_lowercase();
    if lower.contains("insufficient") || lower.contains("no credit") || lower.contains("quota") {
        FailureKind::NoCredit
    } else if lower.contains("rate limit") || lower.contains("too many") {
        FailureKind::RateLimited
    } else if lower.contains("forbidden") || lower.contains("blocked") {
        FailureKind::Blocked
    } else if lower.contains("unauthorized")
        || lower.contains("invalid api key")
        || lower.contains("incorrect api key")
        || lower.contains("key is empty")
    {
        FailureKind::KeyRejected
    } else {
        FailureKind::Other
    }
}

/// Title and next action for each failure. The point of the four cases is
/// that they do not lead to the same place: a rejected key is fixed on the
/// provider page, a block is fixed by switching provider or VPN, a rate
/// limit by waiting, and missing credit at the provider's billing page.
pub fn failure_copy(kind: FailureKind) -> (&'static str, &'static str) {
    match kind {
        FailureKind::KeyRejected => (
            "Key rejected",
            "Copy the key again from the provider page. Extra spaces count.",
        ),
        FailureKind::Blocked => (
            "Service blocked on your network",
            "Pick a provider marked reachable, or turn on your VPN.",
        ),
        FailureKind::RateLimited => (
            "Model is busy",
            "The provider is rate-limiting this model right now. Pick another free model, \
             or wait a moment and test again.",
        ),
        FailureKind::NoCredit => (
            "Not enough credit",
            "The key cannot cover this request. Pick a free model, or top up at the \
             provider; your settings stay as they are.",
        ),
        FailureKind::Other => (
            "Could not connect",
            "Check the details below, then test again.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dicto_translate::reach::Reach;

    fn reach(pairs: &[(&'static str, Reach)]) -> Vec<(&'static str, Option<Reach>)> {
        pairs.iter().map(|(id, r)| (*id, Some(*r))).collect()
    }

    fn ids(list: &[&'static ProviderPreset]) -> Vec<&'static str> {
        list.iter().map(|p| p.id).collect()
    }

    #[test]
    fn auto_mode_puts_reachable_services_first() {
        let reach = reach(&[
            ("openrouter", Reach::Blocked),
            ("github", Reach::Reachable),
            ("local", Reach::Unreachable),
        ]);
        assert_eq!(ids(&order(&reach)), vec!["github", "openrouter", "local"]);
    }

    #[test]
    fn auto_mode_keeps_the_built_in_order_while_checking() {
        let checking: Vec<(&'static str, Option<Reach>)> =
            PRESETS.iter().map(|p| (p.id, None)).collect();
        assert_eq!(
            ids(&order(&checking)),
            vec!["openrouter", "github", "local"]
        );
    }

    #[test]
    fn a_rejected_key_and_a_blocked_network_are_different_problems() {
        assert_eq!(
            classify("HTTP 401 Unauthorized: bad key"),
            FailureKind::KeyRejected
        );
        assert_eq!(
            classify("API error 403 Forbidden: nope"),
            FailureKind::Blocked
        );
        assert_eq!(classify("HTTP 451: legal reasons"), FailureKind::Blocked);
    }

    #[test]
    fn rate_limits_and_credit_are_told_apart() {
        assert_eq!(
            classify("HTTP 429 Too Many Requests"),
            FailureKind::RateLimited
        );
        assert_eq!(classify("HTTP 402 Payment Required"), FailureKind::NoCredit);
        assert_eq!(
            classify("insufficient credit on this key"),
            FailureKind::NoCredit
        );
    }

    #[test]
    fn every_failure_case_gives_a_different_next_step() {
        let mut next_steps = std::collections::HashSet::new();
        for kind in [
            FailureKind::KeyRejected,
            FailureKind::Blocked,
            FailureKind::RateLimited,
            FailureKind::NoCredit,
        ] {
            let (title, next) = failure_copy(kind);
            assert!(!title.is_empty());
            assert!(next_steps.insert(next), "duplicate next step for {title}");
        }
    }

    #[test]
    fn an_unrecognised_failure_keeps_the_generic_message() {
        assert_eq!(classify("connection reset by peer"), FailureKind::Other);
        assert_eq!(failure_copy(FailureKind::Other).0, "Could not connect");
    }

    #[test]
    fn an_interrupted_setup_resumes_on_the_key_step() {
        // Privacy and dictionaries already handled: only the AI walk is left.
        let mut settings = mdict_rs::settings::Settings::default();
        settings.telemetry_consent = mdict_rs::settings::TelemetryConsent::OptedOut;
        settings.dictionaries = vec![mdict_rs::settings::DictEntry {
            path: "dictionary.mdx".into(),
            enabled: true,
            short_name: String::new(),
        }];
        settings.quick_translate.api_base_url = "https://openrouter.ai/api/v1".into();

        let setup = SetupState::open(&settings);
        assert_eq!(setup.provider, Some("openrouter"));
        assert_eq!(setup.current(), WizardStep::Key);

        // A ready provider has no pending work; the assistant then opens the
        // provider list so the user can switch services.
        settings.quick_translate.api_key = "sk-1".into();
        let ready = SetupState::open(&settings);
        assert_eq!(ready.current(), WizardStep::Provider);
    }
}
