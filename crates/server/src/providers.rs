//! Port of the `/api/providers` shape from `backend/src/providers/*.ts`. `claude-code`'s status
//! check is a plain config/settings lookup in the TS code too (no subprocess or network call),
//! so it's ported exactly rather than stubbed. `anthropic-api` and `ollama` now go through the
//! real providers from `planner-agent` (#89): `AnthropicProvider::status()` is still just a
//! config/settings lookup like the TS code's, but `OllamaProvider::status()` pings Ollama.

use crate::AppState;
use planner_agent::providers::Provider;
use planner_agent::providers::anthropic::AnthropicProvider;
use planner_agent::providers::ollama::OllamaProvider;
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

pub async fn providers_response(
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

    let anthropic_provider = AnthropicProvider::new(config, state.settings.clone());
    let anthropic_status = anthropic_provider.status().await;
    let anthropic_api = ProviderStatus {
        id: "anthropic-api",
        label: anthropic_provider.label(),
        ready: anthropic_status.ready,
        detail: anthropic_status.detail,
    };

    let ollama_provider =
        OllamaProvider::new(config.ollama_url.clone(), config.ollama_model.clone());
    let ollama_status = ollama_provider.status().await;
    let ollama = ProviderStatus {
        id: "ollama",
        label: ollama_provider.label(),
        ready: ollama_status.ready,
        detail: ollama_status.detail,
    };

    ProvidersResponse {
        default: config.default_provider.clone(),
        providers: vec![claude_code, anthropic_api, ollama],
    }
}
