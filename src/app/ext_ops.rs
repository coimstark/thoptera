use std::path::PathBuf;
use std::sync::Arc;

use dbx_ai_provider::agent_events::AgentEvent;
use dbx_ai_provider::ai::{AiConfig, AiMessage, AiProvider};
use dbx_core::agent_loop::{AgentLoopContext, DEFAULT_MAX_AGENT_TURNS, run_agent_loop};
use dbx_core::agent_tools::AgentSqlPermissions;
use dbx_core::connection::AppState;
use dbx_core::storage::{McpGlobalPolicy, McpGlobalPolicyState};
use dbx_core::tool_approval::resolve_tool_approval;
use dbx_plugin_runtime::plugins::{
    ActivePluginSession, InstalledPlugin, PluginMarketplace, PluginRepositoryCatalogResult,
};
use dbx_types::models::connection::DatabaseType;
use tokio::sync::Notify;

pub fn default_ai_config(provider: AiProvider) -> AiConfig {
    let model = match provider {
        AiProvider::Openai => "gpt-4o-mini",
        AiProvider::Claude => "claude-3-5-sonnet-latest",
        AiProvider::Gemini => "gemini-2.5-flash",
        AiProvider::Deepseek => "deepseek-chat",
        AiProvider::Ollama => "qwen2.5-coder:7b",
        _ => "",
    };
    let endpoint = match provider {
        AiProvider::Ollama => "http://127.0.0.1:11434",
        _ => "",
    };
    serde_json::from_value(serde_json::json!({
        "provider": provider,
        "model": model,
        "endpoint": endpoint,
    }))
    .expect("valid default AiConfig")
}

pub async fn load_ai_config(state: Arc<AppState>) -> Result<Option<AiConfig>, String> {
    state.storage.load_ai_config().await
}

pub async fn save_ai_config(state: Arc<AppState>, config: AiConfig) -> Result<(), String> {
    state.storage.save_ai_config(&config).await
}

#[allow(clippy::too_many_arguments)]
pub async fn run_assistant_turn<F>(
    state: Arc<AppState>,
    config: AiConfig,
    connection_id: String,
    database: String,
    schema: Option<String>,
    db_type: DatabaseType,
    messages: Vec<AiMessage>,
    session_id: String,
    on_event: F,
    cancelled: Arc<Notify>,
) -> Result<String, String>
where
    F: Fn(AgentEvent) + Send + Sync + Clone + 'static,
{
    let system_prompt = format!(
        "You are Thoptera SQL & Database Assistant running inside DBX Engine.\n\
         Active dialect: {} | Database: {}.\n\
         Requirements:\n\
         1. Inspect schemas, tables, and columns using tools before drafting SQL.\n\
         2. Preserve EVERY filter, predicate, and constraint from the user's request verbatim—including status conditions, date/time ranges (such as 'last 30 days'), groupings, ordering, and limits. Never drop a requested filter condition.\n\
         3. Present the final executable query inside a single ```sql fenced code block, and do not repeat the raw SQL text outside that block.",
        db_type.as_str(),
        database
    );
    let agent_ctx = AgentLoopContext {
        state,
        connection_id,
        selected_databases: vec![database.clone()],
        database,
        plugin_connection_ids: Vec::new(),
        schema,
        db_type,
        cli_mcp_server_command: None,
        sql_permissions: AgentSqlPermissions { allow_writes: false, allow_dangerous: false, confirmed_write_sql: None },
        max_agent_turns: DEFAULT_MAX_AGENT_TURNS,
        prompt_cache_key: None,
        session_id: Some(session_id),
        host_runtime: Some(tokio::runtime::Handle::current()),
        allow_skills: false,
        web_search: None,
    };
    Box::pin(run_agent_loop(
        &config,
        &system_prompt,
        &messages,
        &agent_ctx,
        on_event,
        &cancelled,
        Some(4096),
        None,
        true,
    ))
    .await
}

pub fn resolve_assistant_tool_approval(session_id: &str, approval_id: &str, approved: bool) -> bool {
    resolve_tool_approval(session_id, approval_id, approved)
}

pub fn list_installed_plugins(state: &AppState) -> Result<Vec<InstalledPlugin>, String> {
    state.plugins.list_installed()
}

pub async fn list_active_plugin_sessions(state: Arc<AppState>) -> Vec<ActivePluginSession> {
    state.plugin_host.list_active().await
}

pub async fn activate_plugin(state: Arc<AppState>, plugin_id: String) -> Result<(), String> {
    state.plugin_host.activate(&plugin_id).await.map(|_| ())
}

pub async fn stop_plugin(state: Arc<AppState>, plugin_id: String) -> Result<(), String> {
    state.plugin_host.stop(&plugin_id).await
}

pub async fn uninstall_plugin(state: Arc<AppState>, plugin_id: String) -> Result<(), String> {
    state.plugin_host.uninstall_plugin(&plugin_id).await
}

pub async fn fetch_plugin_marketplace(data_dir: PathBuf) -> Result<Vec<PluginRepositoryCatalogResult>, String> {
    let client = PluginMarketplace::new(data_dir.join("plugins"), env!("CARGO_PKG_VERSION"))?;
    Ok(client.fetch_catalogs().await)
}

pub async fn load_mcp_policy(state: Arc<AppState>) -> Result<McpGlobalPolicyState, String> {
    state.storage.load_mcp_global_policy().await
}

pub async fn save_mcp_policy(state: Arc<AppState>, policy: McpGlobalPolicy) -> Result<(), String> {
    state.storage.save_mcp_global_policy(&policy).await
}
