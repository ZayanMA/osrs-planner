//! Port of the `/api/providers` shape from `backend/src/providers/*.ts`, through the real
//! providers from `planner-agent`. `AnthropicProvider::status()` is just a config/settings lookup
//! like the TS code's; `OllamaProvider::status()` pings Ollama; and `ClaudeCodeProvider::status()`
//! (#90) checks the user's `claude` is installed and new enough, where the TS code, with Claude
//! Code bundled in the Agent SDK, always said ready.

use crate::AppState;
use planner_agent::providers::Provider;
use planner_agent::providers::anthropic::AnthropicProvider;
use planner_agent::providers::claude_code::ClaudeCodeProvider;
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
    // The providers read the current settings themselves now (`claude-code`'s model was the
    // last thing that used this); kept so the route's settings read stays where it was.
    _settings: &planner_core::settings::Settings,
) -> ProvidersResponse {
    let config = &state.config;

    let claude_code_provider = ClaudeCodeProvider::new(config, state.settings.clone());
    let claude_code_status = claude_code_provider.status().await;
    let claude_code = ProviderStatus {
        id: "claude-code",
        label: claude_code_provider.label(),
        ready: claude_code_status.ready,
        detail: claude_code_status.detail,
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
