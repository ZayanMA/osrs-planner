//! Port of the `/api/providers` shape from `backend/src/providers/*.ts`. `claude-code` and
//! `anthropic-api`'s status checks are plain config/settings lookups in the TS code too (no
//! subprocess or network call), so they're ported exactly rather than stubbed. `ollama`'s check
//! calls out to the Ollama server, which belongs with the rest of that provider's chat logic in
//! #89 — stubbed here with a TODO rather than wiring up `reqwest` for a status check alone.

use crate::AppState;
use serde::Serialize;

#[derive(Serialize)]
pub struct ProviderStatus {
    pub id: &'static str,
    pub label: &'static str,
    pub ready: bool,
    pub detail: String,
}

#[derive(Serialize)]
pub struct ProvidersResponse {
    pub default: String,
    pub providers: Vec<ProviderStatus>,
}

pub fn providers_response(
    state: &AppState,
    settings: &planner_core::settings::Settings,
) -> ProvidersResponse {
    let config = &state.config;

    // TODO(#90): once Claude Code mode runs through the user's own `claude` CLI instead of the
    // bundled Agent SDK, this should check the CLI is installed (and maybe its version), not
    // just assume ready like providers/claudeCode.ts's status() does today.
    let claude_code = ProviderStatus {
        id: "claude-code",
        label: "Claude Code (your Claude login)",
        ready: true,
        detail: format!(
            "Uses the Claude account you're logged into with Claude Code on this machine, model {}.",
            settings.claude_code_model
        ),
    };

    // Exact port of anthropicApi.ts's status(): no runtime check, just whether a key is set.
    let anthropic_api = ProviderStatus {
        id: "anthropic-api",
        label: "Anthropic API key",
        ready: config.anthropic_api_key.is_some(),
        detail: match &config.anthropic_api_key {
            Some(_) => format!("Pay-per-use API, model {}.", settings.anthropic_model),
            None => format!(
                "Set ANTHROPIC_API_KEY in {} to enable.",
                config.settings_location
            ),
        },
    };

    // TODO(#89): ollama.ts's status() pings `{OLLAMA_URL}/api/tags` and checks the configured
    // model is pulled. That needs the chat provider's HTTP plumbing, so it's stubbed here.
    let ollama = ProviderStatus {
        id: "ollama",
        label: "Local model (Ollama)",
        ready: false,
        detail: "Ollama status isn't checked yet (#89).".to_string(),
    };

    ProvidersResponse {
        default: config.default_provider.clone(),
        providers: vec![claude_code, anthropic_api, ollama],
    }
}
