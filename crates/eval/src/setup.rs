//! Builds the providers, tool registry and system prompt the eval drives — the same pieces
//! `crates/server/src/chat.rs`'s `ChatHooks::standard` wires up for a real chat turn, assembled
//! here instead since this crate can't depend on `crates/server` (that crate will depend on
//! this one, to add the `wiki eval` subcommand next to `wiki sync`).

use std::path::PathBuf;
use std::sync::Arc;

use planner_agent::prompt::{self, PromptContext};
use planner_agent::providers::Provider;
use planner_agent::providers::anthropic::AnthropicProvider;
use planner_agent::providers::claude_code::ClaudeCodeProvider;
use planner_agent::providers::ollama::OllamaProvider;
use planner_agent::tool_api::ToolRunner;
use planner_agent::tools::{ToolContext, ToolRegistry};
use planner_core::config::Config;
use planner_core::settings::SettingsStore;
use planner_osrs::OsrsContext;
use planner_state::StateContext;
use planner_wiki::LocalWiki;

use crate::run::ToolsFor;

pub type SystemPromptFor = Arc<dyn Fn(&ToolContext) -> String + Send + Sync>;

pub struct Setup {
    pub providers: Vec<Arc<dyn Provider>>,
    pub tools_for: ToolsFor,
    pub system_prompt_for: SystemPromptFor,
}

impl Setup {
    pub fn provider(&self, id: &str) -> Option<&Arc<dyn Provider>> {
        self.providers.iter().find(|p| p.id() == id)
    }
}

/// Builds the real providers (Claude Code, Anthropic API, Ollama, in `providers/index.ts`'s
/// order), a fresh [`ToolRegistry`] per question (bound to that question's account and
/// free-to-play flag), and `prompt::system_prompt` with the real `mirror_available()` — mirrors
/// `ChatHooks::standard`.
pub fn standard(
    config: &Config,
    settings: Arc<SettingsStore>,
    osrs: Arc<OsrsContext>,
    state: Arc<StateContext>,
) -> Setup {
    let providers: Vec<Arc<dyn Provider>> = vec![
        Arc::new(ClaudeCodeProvider::new(config, settings.clone())),
        Arc::new(AnthropicProvider::new(config, settings)),
        Arc::new(OllamaProvider::new(
            config.ollama_url.clone(),
            config.ollama_model.clone(),
        )),
    ];

    let wiki_dir = config.data_dir.join("wiki");
    let wiki_db_path: PathBuf = planner_wiki::db_path(&wiki_dir);
    let local_wiki = Arc::new(LocalWiki::new(wiki_dir, wiki_db_path.clone()));
    let hiscores_base_url = config.external_apis.hiscores_base_url.clone();
    let wiki_base_url = config.external_apis.wiki_base_url.clone();
    let local_wiki_for_prompt = local_wiki.clone();
    let tools_for: ToolsFor = Arc::new(move |ctx: &ToolContext| {
        Arc::new(
            ToolRegistry::new(
                osrs.clone(),
                local_wiki.clone(),
                wiki_db_path.clone(),
                hiscores_base_url.clone(),
                wiki_base_url.clone(),
                state.clone(),
                ctx.clone(),
            )
            .expect("every tool's description is under the Claude Code cutoff"),
        ) as Arc<dyn ToolRunner>
    });
    let system_prompt_for: SystemPromptFor = Arc::new(move |ctx: &ToolContext| {
        prompt::system_prompt(
            &PromptContext {
                username: ctx.username.clone(),
                free_to_play: ctx.free_to_play,
            },
            local_wiki_for_prompt.mirror_available(),
        )
    });
    Setup {
        providers,
        tools_for,
        system_prompt_for,
    }
}
