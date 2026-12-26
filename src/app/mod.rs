use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use anyhow::Context as _;
use dbx_core::connection::AppState;
use dbx_core::db;
use dbx_core::models::connection::{ConnectionConfig, DatabaseType, TransportLayerConfig};
use dbx_core::persistence::secret_codec::SecretKeyPolicy;
use dbx_core::persistence::storage::Storage;
use dbx_core::runtime_config::TEST_PROBE_ID_PREFIX;
use dbx_core::sql_dialect::dialect_loader::register_core_dialects;
use dbx_types::database_manifest;
use gpui_kit::{App, Global};
use uuid::Uuid;

use crate::persistence::{LEGACY_WORKSPACE_SESSION_KEY, WORKSPACE_SESSION_KEY, WorkspaceSession};
use crate::tasks::{DbRuntime, ensure_runtime};

pub mod admin_ops;
pub mod column_privileges;
pub mod ext_ops;
pub mod multi_model_ops;
pub mod query_ops;
pub mod schema_ops;
pub mod server_admin;

pub use admin_ops::*;
pub use column_privileges::*;
pub use ext_ops::*;
pub use multi_model_ops::*;
pub use query_ops::*;
pub use schema_ops::*;
pub use server_admin::*;

static DIALECTS_INIT: OnceLock<()> = OnceLock::new();

pub fn ensure_dialects_registered() {
    DIALECTS_INIT.get_or_init(register_core_dialects);
}

#[derive(Clone, Debug)]
pub struct ConnectionTestOutcome {
    pub message: String,
    pub elapsed_ms: u128,
}

#[derive(Clone)]
pub struct AppServices {
    pub data_dir: PathBuf,
    pub state: Option<Arc<AppState>>,
    pub is_fixture: bool,
    /// Why the local profile could not be opened. Set only for real sessions, so
    /// that a storage failure is reported and never mistaken for an empty profile.
    pub startup_error: Option<String>,
}

impl Global for AppServices {}

impl AppServices {
    /// Initializes real DBX Storage + AppState on the Tokio runtime.
    pub fn open_real(runtime: &DbRuntime) -> anyhow::Result<Self> {
        ensure_dialects_registered();
        let data_dir = resolve_data_dir()?;
        let db_path = data_dir.join("dbx.db");
        let legacy_db = data_dir.join(LEGACY_DATABASE_FILE);
        if !db_path.exists() && legacy_db.exists() {
            // Continuing would create an empty database next to the user's real one.
            std::fs::rename(&legacy_db, &db_path)
                .with_context(|| format!("could not adopt the earlier database {}", legacy_db.display()))?;
        }
        let state = runtime.block_on(async move {
            let storage = Storage::open_with_secret_key_policy(&db_path, SecretKeyPolicy::PlatformDefault)
                .await
                .map_err(anyhow::Error::msg)?;
            finish_migration(&storage).await;
            let configs = storage.load_connections().await.map_err(anyhow::Error::msg)?;
            let _desktop_settings = storage.load_desktop_settings().await.unwrap_or_default();
            let plugin_dir = data_dir.join("plugins");
            let agent_dir = data_dir.join("agents");
            let state = Arc::new(AppState::new_with_plugin_and_agent_dir_and_app_version(
                storage,
                plugin_dir,
                agent_dir,
                env!("CARGO_PKG_VERSION"),
            ));
            let map: HashMap<String, ConnectionConfig> = configs.into_iter().map(|c| (c.id.clone(), c)).collect();
            *state.configs.write().await = map;
            Ok::<_, anyhow::Error>(state)
        })?;

        Ok(Self { data_dir: resolve_data_dir()?, state: Some(state), is_fixture: false, startup_error: None })
    }

    /// Lightweight offline global for deterministic `prism-visual` captures.
    pub fn fixture() -> Self {
        ensure_dialects_registered();
        Self { data_dir: PathBuf::from("/tmp/thoptera-fixture"), state: None, is_fixture: true, startup_error: None }
    }

    pub fn app_state(&self) -> Result<Arc<AppState>, String> {
        self.state.clone().ok_or_else(|| {
            self.startup_error.clone().unwrap_or_else(|| "Running in offline visual fixture mode".to_string())
        })
    }
}

/// Moves the JSON files of earlier versions into `dbx.db`. DBX copies the profile first and
/// restores it on failure, so a failure leaves everything readable. It does keep backups from
/// running, which the Backup page then says.
async fn finish_migration(storage: &Storage) {
    let pending = storage.inspect_data_migration().await.is_ok_and(|status| status.needs_migration);
    if pending && let Err(error) = storage.start_data_migration().await {
        tracing::warn!("the profile was not migrated: {error}");
    }
}

/// Why DBX will not run backups for this profile, if that is so.
pub async fn backups_blocked(storage: &Storage) -> Option<String> {
    match storage.inspect_data_migration().await {
        Ok(status) if status.is_ready() => None,
        Ok(status) => Some(status.error_message.unwrap_or_else(|| "The profile still has to be migrated.".into())),
        Err(error) => Some(error),
    }
}

pub fn ensure_real_services(cx: &mut App) {
    ensure_runtime(cx);
    if !cx.has_global::<AppServices>() {
        let rt = cx.global::<DbRuntime>();
        let services = AppServices::open_real(rt).unwrap_or_else(|err| {
            tracing::error!("failed to open the local profile: {err:#}");
            AppServices {
                data_dir: resolve_data_dir().unwrap_or_default(),
                state: None,
                is_fixture: false,
                startup_error: Some(format!("The local profile could not be opened: {err:#}")),
            }
        });
        cx.set_global(services);
    }
}

pub fn ensure_fixture_services(cx: &mut App) {
    ensure_runtime(cx);
    if !cx.has_global::<AppServices>() {
        cx.set_global(AppServices::fixture());
    }
}

pub fn resolve_data_dir() -> anyhow::Result<PathBuf> {
    // `COIMMAND_DATA_DIR` predates the rename and keeps existing launchers working.
    let dir = ["THOPTERA_DATA_DIR", "COIMMAND_DATA_DIR", "DBX_DATA_DIR"]
        .iter()
        .find_map(|name| std::env::var_os(name).filter(|value| !value.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_else(|| default_data_dir(&dirs::data_dir().unwrap_or_else(|| PathBuf::from("."))));
    std::fs::create_dir_all(&dir)?;
    Ok(std::fs::canonicalize(&dir).unwrap_or(dir))
}

const DATA_DIR_NAME: &str = "thoptera";
const LEGACY_DATA_DIR_NAME: &str = "coimmand";
const LEGACY_DATABASE_FILE: &str = "coimmand.db";

/// Chooses the per-user profile, adopting one created before the product rename.
///
/// The old directory is renamed as a whole, which is atomic on one volume and keeps
/// SQLite's journal files, plugins, drivers and history together. When it cannot be
/// moved it is used where it is: starting an empty profile would look like data loss.
/// Stored passwords are unaffected because DBX keeps their key outside this directory.
fn default_data_dir(base: &Path) -> PathBuf {
    let has_profile = |dir: &Path| dir.join("dbx.db").exists() || dir.join(LEGACY_DATABASE_FILE).exists();
    let current = base.join(DATA_DIR_NAME);
    let legacy = base.join(LEGACY_DATA_DIR_NAME);
    if has_profile(&current) || !has_profile(&legacy) {
        return current;
    }
    // Only succeeds for an empty placeholder; anything else is left untouched.
    let _ = std::fs::remove_dir(&current);
    match std::fs::rename(&legacy, &current) {
        Ok(()) => {
            tracing::info!("adopted the existing profile from {}", legacy.display());
            current
        }
        Err(err) => {
            tracing::warn!("using the existing profile at {} because it could not be moved: {err}", legacy.display());
            legacy
        }
    }
}

pub fn default_connection_config(db_type: DatabaseType, name: impl Into<String>) -> ConnectionConfig {
    let default_port = database_manifest::default_port(&db_type).unwrap_or(0);
    let host = if database_manifest::entry(&db_type).is_some_and(|e| e.local_file) {
        String::new()
    } else {
        "127.0.0.1".to_string()
    };
    ConnectionConfig {
        mysql_connection_limit: 0,
        id: Uuid::new_v4().to_string(),
        name: name.into(),
        note: String::new(),
        db_type,
        driver_profile: None,
        driver_label: None,
        url_params: None,
        agent_java_options: Vec::new(),
        host,
        port: default_port,
        username: String::new(),
        password: String::new(),
        database: None,
        default_schema: None,
        visible_databases: None,
        visible_database_patterns: None,
        visible_schemas: None,
        show_system_schemas: false,
        sidebar_auto_load_all_tables: false,
        show_database_links: None,
        show_native_jobs: None,
        show_user_admin: None,
        attached_databases: Vec::new(),
        init_script: None,
        color: None,
        docs_notes_path: None,
        transport_layers: Vec::new(),
        connect_timeout_secs: 10,
        query_timeout_secs: 30,
        write_timeout_secs: 0,
        idle_timeout_secs: 60,
        manual_transaction_timeout_secs: 300,
        idle_disconnect_secs: 0,
        keepalive_interval_secs: 0,
        ssl: false,
        ca_cert_path: String::new(),
        client_cert_path: String::new(),
        client_key_path: String::new(),
        sysdba: false,
        oracle_connection_type: None,
        oracle_oci_nls_lang: None,
        oracle_oci_tns_admin: None,
        connection_string: None,
        redis_connection_mode: None,
        redis_sentinel_master: String::new(),
        redis_sentinel_nodes: String::new(),
        redis_sentinel_username: String::new(),
        redis_sentinel_password: String::new(),
        redis_sentinel_tls: false,
        redis_cluster_nodes: String::new(),
        redis_key_separator: ":".to_string(),
        redis_scan_page_size: None,
        redis_database_aliases: HashMap::new(),
        redis_key_templates: Vec::new(),
        redis_key_filter: None,
        redis_key_grouping: None,
        etcd_endpoints: String::new(),
        gbase_server: String::new(),
        informix_server: String::new(),
        external_config: None,
        plugin_id: None,
        plugin_connection_provider: None,
        plugin_connection_type: None,
        connection_secrets: HashMap::new(),
        jdbc_driver_class: None,
        jdbc_driver_paths: Vec::new(),
        one_time: false,
        save_password: true,
        read_only: false,
        is_production: false,
        production_databases: Vec::new(),
        production_badge_scope: None,
        watermark: None,
        database_info: None,
    }
}

pub async fn load_connections(state: Arc<AppState>) -> Result<Vec<ConnectionConfig>, String> {
    let list = state.storage.load_connections().await?;
    let map: HashMap<String, ConnectionConfig> = list.iter().map(|c| (c.id.clone(), c.clone())).collect();
    *state.configs.write().await = map;
    Ok(list)
}

pub async fn save_connection(state: Arc<AppState>, config: ConnectionConfig) -> Result<Vec<ConnectionConfig>, String> {
    let stored = storable_connection(&config);
    let mut existing = state.storage.load_connections().await?;
    let replaced = existing.iter().any(|c| c.id == config.id);
    if let Some(slot) = existing.iter_mut().find(|c| c.id == config.id) {
        *slot = stored;
    } else {
        existing.push(stored);
    }
    state.storage.save_connections(&existing).await?;
    let id = config.id.clone();
    state.configs.write().await.insert(id.clone(), config);
    if replaced {
        // Open pools still point at the previous host, database and credentials.
        // The next operation must reconnect with the settings that were just saved.
        state.remove_connection_pools_checked(&id).await?;
    }
    state.storage.load_connections().await
}

/// What may be written to disk. Turning "Save password" off covers the secrets
/// of tunnels and proxies too: a stored one would defeat the choice.
pub fn storable_connection(config: &ConnectionConfig) -> ConnectionConfig {
    let mut stored = config.clone();
    if !stored.save_password {
        stored.password.clear();
        for layer in &mut stored.transport_layers {
            match layer {
                TransportLayerConfig::Ssh(ssh) => {
                    ssh.password.clear();
                    ssh.key_passphrase.clear();
                }
                TransportLayerConfig::Proxy(proxy) => proxy.password.clear(),
                TransportLayerConfig::HttpTunnel(tunnel) => tunnel.token.clear(),
            }
        }
    }
    stored
}

/// Whether the user must type the password before this connection can be opened.
pub fn needs_password(config: &ConnectionConfig) -> bool {
    let local_file = database_manifest::entry(&config.db_type).is_some_and(|e| e.local_file);
    !config.save_password && !local_file && config.password.is_empty() && !config.username.trim().is_empty()
}

/// Puts back the secrets the user typed earlier in this session.
pub async fn with_session_secrets(state: &AppState, mut config: ConnectionConfig) -> ConnectionConfig {
    if !config.save_password
        && let Some(live) = state.configs.read().await.get(&config.id)
    {
        if config.password.is_empty() {
            config.password = live.password.clone();
        }
        if config.transport_layers.len() == live.transport_layers.len() {
            for (layer, known) in config.transport_layers.iter_mut().zip(&live.transport_layers) {
                use TransportLayerConfig::{HttpTunnel, Proxy, Ssh};
                match (layer, known) {
                    (Ssh(ssh), Ssh(known))
                        if ssh.host == known.host && ssh.password.is_empty() && ssh.key_passphrase.is_empty() =>
                    {
                        ssh.password = known.password.clone();
                        ssh.key_passphrase = known.key_passphrase.clone();
                    }
                    (Proxy(proxy), Proxy(known)) if proxy.host == known.host && proxy.password.is_empty() => {
                        proxy.password = known.password.clone();
                    }
                    (HttpTunnel(tunnel), HttpTunnel(known)) if tunnel.url == known.url && tunnel.token.is_empty() => {
                        tunnel.token = known.token.clone();
                    }
                    _ => {}
                }
            }
        }
    }
    config
}

pub async fn delete_connection(state: Arc<AppState>, id: String) -> Result<Vec<ConnectionConfig>, String> {
    let _ = state.remove_connection_pools_checked(&id).await;
    state.storage.delete_connections(std::slice::from_ref(&id)).await?;
    state.configs.write().await.remove(&id);
    state.storage.load_connections().await
}

pub async fn test_connection(
    state: Arc<AppState>,
    mut config: ConnectionConfig,
) -> Result<ConnectionTestOutcome, String> {
    let started = std::time::Instant::now();
    let probe_id = format!("{TEST_PROBE_ID_PREFIX}{}", Uuid::new_v4());
    config.id = probe_id.clone();
    state.configs.write().await.insert(probe_id.clone(), config.clone());
    let db_name = config.database.clone();
    let res = state.get_or_create_pool(&probe_id, db_name.as_deref()).await;
    let _ = state.remove_connection_pools_checked(&probe_id).await;
    state.configs.write().await.remove(&probe_id);
    res?;
    Ok(ConnectionTestOutcome {
        message: "Connection successful".to_string(),
        elapsed_ms: started.elapsed().as_millis(),
    })
}

pub async fn connect_connection(
    state: Arc<AppState>,
    config: ConnectionConfig,
) -> Result<Vec<db::DatabaseInfo>, String> {
    state.configs.write().await.insert(config.id.clone(), config.clone());
    let db_name = config.database.clone();
    if let Err(error) = state.get_or_create_pool(&config.id, db_name.as_deref()).await {
        if !config.save_password {
            // The typed password may be wrong; forget it so that the next attempt asks again.
            state.configs.write().await.insert(config.id.clone(), storable_connection(&config));
        }
        return Err(error);
    }
    if database_manifest::supports_capability(&config.db_type, database_manifest::DatabaseCapability::MetadataBrowse) {
        match dbx_core::schema::list_databases_core(&state, &config.id).await {
            Ok(dbs) if !dbs.is_empty() => Ok(dbs),
            _ => Ok(vec![fallback_database_info(&config)]),
        }
    } else {
        Ok(vec![fallback_database_info(&config)])
    }
}

fn fallback_database_info(config: &ConnectionConfig) -> db::DatabaseInfo {
    let name = config.database.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| {
        if database_manifest::entry(&config.db_type).is_some_and(|e| e.local_file) {
            Path::new(&config.host).file_name().and_then(|n| n.to_str()).unwrap_or("main").to_string()
        } else {
            "default".to_string()
        }
    });
    db::DatabaseInfo {
        name,
        size_bytes: None,
        created_at: None,
        updated_at: None,
        comment: None,
        default_charset: None,
        default_collation: None,
        compatibility_mode: None,
    }
}

pub async fn disconnect_connection(state: Arc<AppState>, connection_id: String) -> Result<(), String> {
    state.remove_connection_pools_checked(&connection_id).await
}

pub async fn load_session(state: Arc<AppState>) -> WorkspaceSession {
    for key in [WORKSPACE_SESSION_KEY, LEGACY_WORKSPACE_SESSION_KEY] {
        match state.storage.load_open_tabs_state_with_key(key).await {
            Ok(Some(value)) => match serde_json::from_value(value.clone()) {
                Ok(session) => return session,
                Err(err) => {
                    // The next save replaces the entry, so what the user had is kept beside it.
                    tracing::warn!("an unreadable workspace session ({key}) was set aside: {err}");
                    let kept = state.storage.save_open_tabs_state_with_key(&format!("{key}_unreadable"), &value).await;
                    if let Err(err) = kept {
                        tracing::warn!("the unreadable workspace session could not be kept: {err}");
                    }
                }
            },
            Ok(None) => {}
            Err(err) => tracing::warn!("could not read the workspace session ({key}): {err}"),
        }
    }
    WorkspaceSession::default()
}

pub async fn save_session(state: Arc<AppState>, session: &WorkspaceSession) -> Result<(), String> {
    let value = serde_json::to_value(session).map_err(|e| e.to_string())?;
    state.storage.save_open_tabs_state_with_key(WORKSPACE_SESSION_KEY, &value).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_profile_from_before_the_rename_is_adopted_and_never_replaced() {
        let base = tempfile::TempDir::new().expect("temp dir");
        let (current, legacy) = (base.path().join("thoptera"), base.path().join("coimmand"));
        assert_eq!(default_data_dir(base.path()), current, "a new user gets the new name");

        std::fs::create_dir_all(legacy.join("plugins")).unwrap();
        std::fs::write(legacy.join("dbx.db"), b"connections").unwrap();
        std::fs::write(legacy.join("dbx.db-wal"), b"journal").unwrap();
        std::fs::create_dir(&current).unwrap();
        assert_eq!(default_data_dir(base.path()), current);
        assert_eq!(std::fs::read(current.join("dbx.db")).unwrap(), b"connections");
        assert_eq!(std::fs::read(current.join("dbx.db-wal")).unwrap(), b"journal");
        assert!(!legacy.exists());

        // A profile already in use under the new name always wins.
        std::fs::create_dir(&legacy).unwrap();
        std::fs::write(legacy.join("dbx.db"), b"older").unwrap();
        assert_eq!(default_data_dir(base.path()), current);
        assert_eq!(std::fs::read(current.join("dbx.db")).unwrap(), b"connections");
    }

    #[test]
    fn an_unmovable_profile_is_used_in_place() {
        let base = tempfile::TempDir::new().expect("temp dir");
        let (current, legacy) = (base.path().join("thoptera"), base.path().join("coimmand"));
        std::fs::create_dir(&legacy).unwrap();
        std::fs::write(legacy.join("dbx.db"), b"connections").unwrap();
        std::fs::create_dir(&current).unwrap();
        std::fs::write(current.join("unrelated"), b"x").unwrap();
        assert_eq!(default_data_dir(base.path()), legacy);
    }
    use tempfile::TempDir;
    use tokio_util::sync::CancellationToken;

    #[test]
    fn real_sqlite_end_to_end_and_readonly_safety() {
        ensure_dialects_registered();
        let rt = DbRuntime::new().expect("tokio runtime");
        let tmp = TempDir::new().expect("temp dir");
        let storage_db = tmp.path().join("thoptera.db");
        let target_sqlite = tmp.path().join("sample.sqlite");
        std::fs::File::create(&target_sqlite).expect("create sample sqlite file");

        let handle = rt.handle();
        rt.block_on(async move {
            handle
                .spawn(async move {
            let storage = Storage::open_with_secret_key_policy(&storage_db, SecretKeyPolicy::ManagedDataDir)
                .await
                .expect("open storage");
            let state = Arc::new(AppState::new_with_plugin_and_agent_dir_and_app_version(
                storage,
                tmp.path().join("plugins"),
                tmp.path().join("agents"),
                "0.1.0",
            ));

            let mut cfg = default_connection_config(DatabaseType::Sqlite, "Sample SQLite");
            cfg.host = target_sqlite.to_string_lossy().to_string();

            let outcome = test_connection(state.clone(), cfg.clone())
                .await
                .expect("test sqlite connection");
            assert_eq!(outcome.message, "Connection successful");

            let saved = save_connection(state.clone(), cfg.clone())
                .await
                .expect("save connection");
            assert_eq!(saved.len(), 1);

            let dbs = connect_connection(state.clone(), cfg.clone())
                .await
                .expect("connect sqlite");
            assert!(!dbs.is_empty());

            execute_sql(
                state.clone(),
                cfg.id.clone(),
                "main".into(),
                None,
                "CREATE TABLE invoices (id INTEGER PRIMARY KEY, customer TEXT NOT NULL, amount INTEGER NOT NULL);".into(),
                None,
                CancellationToken::new(),
            )
            .await
            .expect("create table");

            let multi = execute_multi_sql(
                state.clone(),
                cfg.id.clone(),
                "main".into(),
                None,
                "INSERT INTO invoices (id, customer, amount) VALUES (1, 'Acme', 250), (2, 'Globex', 400); SELECT COUNT(*) AS cnt FROM invoices;".into(),
                None,
                CancellationToken::new(),
            )
            .await
            .expect("execute multi sql");
            assert_eq!(multi.len(), 2);
            assert_eq!(multi[1].result.rows[0][0], serde_json::json!(2));

            let plan = explain_sql(
                state.clone(),
                cfg.id.clone(),
                "main".into(),
                None,
                "SELECT * FROM invoices WHERE id = 1;".into(),
                CancellationToken::new(),
            )
            .await
            .expect("explain sql");
            assert!(!plan.rows.is_empty());

            let tables = list_tables(state.clone(), cfg.id.clone(), "main".into(), String::new())
                .await
                .expect("list tables");
            assert!(tables.iter().any(|t| t.name == "invoices"));

            let cols = get_columns(
                state.clone(),
                cfg.id.clone(),
                "main".into(),
                String::new(),
                "invoices".into(),
            )
            .await
            .expect("get columns");
            assert_eq!(cols.len(), 3);

            let page = fetch_table_page(
                state.clone(),
                cfg.id.clone(),
                TablePageQuery {
                    db_type: Some(DatabaseType::Sqlite),
                    database: "main".into(),
                    table: "invoices".into(),
                    order_by: Some(("id".into(), true)),
                    limit: 50,
                    ..Default::default()
                },
                CancellationToken::new(),
            )
            .await
            .expect("fetch table page");
            assert_eq!(page.rows.len(), 2);

            apply_dml_statements(
                state.clone(),
                cfg.id.clone(),
                "main".into(),
                vec!["UPDATE invoices SET amount = 300 WHERE id = 1;".into()],
            )
            .await
            .expect("apply transactional update");

            let verify = execute_sql(
                state.clone(),
                cfg.id.clone(),
                "main".into(),
                None,
                "SELECT amount FROM invoices WHERE id = 1;".into(),
                None,
                CancellationToken::new(),
            )
            .await
            .expect("verify update");
            assert_eq!(verify.rows[0][0], serde_json::json!(300));

            // Docs export (DBML + Markdown)
            let dbml_path = tmp.path().join("schema.dbml");
            let count = export_database_docs(
                state.clone(),
                cfg.id.clone(),
                "main".into(),
                None,
                dbml_path.clone(),
                DocsExportFormat::Dbml,
            )
            .await
            .expect("export dbml");
            assert_eq!(count, 1);
            assert!(std::fs::read_to_string(&dbml_path).unwrap().contains("invoices"));

            disconnect_connection(state.clone(), cfg.id.clone())
                .await
                .expect("disconnect");

            // Read-only enforcement at execution boundary
            let mut ro_cfg = cfg.clone();
            ro_cfg.read_only = true;
            save_connection(state.clone(), ro_cfg.clone())
                .await
                .expect("save read-only config");
            connect_connection(state.clone(), ro_cfg.clone())
                .await
                .expect("connect read-only");
            let ro_err = apply_dml_statements(
                state.clone(),
                ro_cfg.id.clone(),
                "main".into(),
                vec!["DELETE FROM invoices WHERE id = 1;".into()],
            )
            .await;
            assert!(ro_err.is_err(), "read-only connection must reject DML");

            let remaining = delete_connection(state.clone(), ro_cfg.id.clone())
                .await
                .expect("delete connection");
            assert!(remaining.is_empty());
                })
                .await
                .expect("tokio task");
        });
    }

    #[test]
    fn phase3_structure_diff_compare_history_and_completion() {
        use crate::features::query::completion::{CompletionCatalog, SqlCompletionProvider};
        use dbx_core::data_compare::DataComparePreparationOptions;
        use dbx_core::history::HistoryEntry;
        use dbx_core::saved_sql::SavedSqlFile;
        use dbx_sql::schema_diff::{SchemaDiffPreparationOptions, prepare_schema_diff};
        use dbx_sql::table_structure_sql::{
            EditableStructureColumn, TableStructureSqlOptions, build_table_structure_change_sql_plan,
        };
        use std::sync::{Arc, RwLock};

        ensure_dialects_registered();

        // 1. Table Structure Designer DDL generation
        let plan = build_table_structure_change_sql_plan(
            TableStructureSqlOptions {
                database_type: Some(DatabaseType::Postgres),
                driver_profile: None,
                schema: Some("public".into()),
                table_name: "invoices".into(),
                table_type: Some("TABLE".into()),
                columns: vec![EditableStructureColumn {
                    id: "c1".into(),
                    name: "currency".into(),
                    data_type: "VARCHAR(8)".into(),
                    is_nullable: false,
                    default_value: "'USD'".into(),
                    comment: String::new(),
                    is_primary_key: false,
                    extra: None,
                    original: None,
                    original_position: None,
                    marked_for_drop: false,
                    character_set: String::new(),
                    collation: String::new(),
                }],
                indexes: Vec::new(),
                foreign_keys: Vec::new(),
                triggers: Vec::new(),
                table_comment: None,
                original_table_comment: None,
                mysql_engine: None,
                mysql_auto_increment_value: None,
                transwarp_create: None,
                table_collation: None,
                partitioned: false,
                foreign_table: false,
                is_gaussdb_m_mode: false,
                identifier_quote: None,
                primary_key_name: None,
                primary_key_change: None,
                oracle_foreign_key_changes: None,
                oracle_constraint_changes: None,
            },
            None,
        );
        assert!(
            plan.sql.statements.iter().any(|s| s.contains("ADD COLUMN") && s.contains("currency")),
            "expected ADD COLUMN DDL, got {:?}",
            plan.sql.statements
        );

        // 2. Schema Diff
        let diff = prepare_schema_diff(SchemaDiffPreparationOptions {
            source_tables: vec![db::TableInfo {
                name: "audit_log".into(),
                table_type: "TABLE".into(),
                valid: None,
                comment: None,
                parent_schema: None,
                parent_name: None,
            }],
            target_tables: Vec::new(),
            database_type: DatabaseType::Postgres,
            target_schema: Some("public".into()),
            ..SchemaDiffPreparationOptions::default()
        });
        assert_eq!(diff.diffs.len(), 1);
        assert_eq!(diff.diffs[0].diff_type, "added");

        // 3. Data Compare
        let dc = compare_data_in_memory(DataComparePreparationOptions {
            table_name: "invoices".into(),
            schema: None,
            columns: vec!["id".into(), "amount".into()],
            key_columns: vec!["id".into()],
            ignored_columns: Vec::new(),
            column_info: Vec::new(),
            source_rows: vec![
                vec![serde_json::json!(1), serde_json::json!(100)],
                vec![serde_json::json!(2), serde_json::json!(250)],
            ],
            target_rows: vec![vec![serde_json::json!(1), serde_json::json!(100)]],
            database_type: Some(DatabaseType::Sqlite),
        })
        .expect("data compare");
        assert_eq!(dc.result.added.len(), 1);
        assert!(dc.sync_sql.contains("INSERT INTO"));

        // 4. SQL Completion Provider
        let mut cols = HashMap::new();
        cols.insert("invoices".into(), vec![("id".into(), "INTEGER".into()), ("amount_usd".into(), "DECIMAL".into())]);
        let catalog = Arc::new(RwLock::new(CompletionCatalog {
            tables: vec![("invoices".into(), "TABLE".into())],
            columns_by_table: cols,
        }));
        let provider = SqlCompletionProvider::new(DatabaseType::Postgres, catalog);
        let scoped = provider.suggest_from_str("SELECT invoices.am", "SELECT invoices.am".len());
        assert!(scoped.iter().any(|i| i.label == "amount_usd"));

        // 5. History. Earlier versions wrote a JSON file, which kept every backup from running.
        let entry = HistoryEntry {
            id: "h1".into(),
            connection_id: "c1".into(),
            connection_name: "Local".into(),
            database: "main".into(),
            sql: "SELECT 1;".into(),
            executed_at: "2026-12-15T00:00:00Z".into(),
            execution_time_ms: 4,
            success: true,
            error: None,
            activity_kind: "query".into(),
            operation: "execute".into(),
            target: String::new(),
            affected_rows: None,
            rollback_sql: None,
            details_json: None,
            source: "sql".into(),
            mcp_tool_name: None,
            mcp_request_json: None,
            mcp_response_json: None,
            mcp_session_id: None,
        };
        let tmp = TempDir::new().expect("temp dir");
        std::fs::write(tmp.path().join("query_history.json"), serde_json::to_vec(&vec![&entry]).expect("json"))
            .expect("old history");
        let rt = DbRuntime::new().expect("rt");
        let db_path = tmp.path().join("dbx.db");
        let task = rt.handle().spawn(async move {
            let storage =
                Storage::open_with_secret_key_policy(&db_path, SecretKeyPolicy::ManagedDataDir).await.expect("storage");
            assert!(backups_blocked(&storage).await.is_some(), "an old file blocks backups");
            finish_migration(&storage).await;
            assert_eq!(backups_blocked(&storage).await, None);
            let state = Arc::new(AppState::new(storage));
            assert_eq!(load_query_history(state.clone(), 50).await.expect("load")[0].sql, "SELECT 1;");
            append_query_history(&state, HistoryEntry { id: "h2".into(), ..entry }).await.expect("append");
            assert_eq!(load_query_history(state.clone(), 50).await.expect("load").len(), 2);
            assert_eq!(backups_blocked(&state.storage).await, None, "new history does not block backups");
            delete_query_history(state.clone(), "h2".into()).await.expect("delete");
            clear_query_history(state.clone()).await.expect("clear");
            assert!(load_query_history(state, 50).await.expect("load").is_empty());
        });
        rt.block_on(task).expect("history");

        let rt = DbRuntime::new().expect("rt");
        let handle = rt.handle();
        let storage_path = tmp.path().join("saved.db");
        rt.block_on(async move {
            handle
                .spawn(async move {
                    let storage = Storage::open_with_secret_key_policy(&storage_path, SecretKeyPolicy::ManagedDataDir)
                        .await
                        .expect("storage");
                    let state = Arc::new(AppState::new_with_plugin_and_agent_dir_and_app_version(
                        storage,
                        tmp.path().join("p"),
                        tmp.path().join("a"),
                        "0.1.0",
                    ));
                    save_saved_sql(
                        state.clone(),
                        SavedSqlFile {
                            is_default_query: false,
                            id: "s1".into(),
                            connection_id: "c1".into(),
                            folder_id: None,
                            name: "daily.sql".into(),
                            database: "main".into(),
                            catalog: None,
                            schema: None,
                            sql: "SELECT 42;".into(),
                            sql_loaded: true,
                            order_index: 0,
                            open_count: 0,
                            opened_at: None,
                            created_at: "2026-12-15".into(),
                            updated_at: "2026-12-15".into(),
                        },
                    )
                    .await
                    .expect("save sql");
                    let lib = load_saved_sql(state.clone()).await.expect("load sql");
                    assert_eq!(lib.files.len(), 1);
                    delete_saved_sql(state, "s1".into()).await.expect("delete sql");
                })
                .await
                .unwrap();
        });
    }

    #[test]
    fn phase4_backup_import_export_and_capability_routing() {
        use crate::workspace::routing_multi_model::{CapabilityWorkbench, workbench_kind_for_db};
        use dbx_core::scheduled_backup::{BackupConfig, BackupSchedule};
        use tempfile::TempDir;

        // 1. Capability-driven routing across DB families
        assert_eq!(workbench_kind_for_db(DatabaseType::Postgres), CapabilityWorkbench::Sql);
        assert_eq!(workbench_kind_for_db(DatabaseType::Sqlite), CapabilityWorkbench::Sql);
        assert_eq!(workbench_kind_for_db(DatabaseType::Redis), CapabilityWorkbench::Redis);
        assert_eq!(workbench_kind_for_db(DatabaseType::MongoDb), CapabilityWorkbench::Document);
        assert_eq!(workbench_kind_for_db(DatabaseType::Milvus), CapabilityWorkbench::Vector);
        assert_eq!(workbench_kind_for_db(DatabaseType::Consul), CapabilityWorkbench::KvAdmin);
        assert_eq!(workbench_kind_for_db(DatabaseType::MessageQueue), CapabilityWorkbench::Messaging);

        // 2. BackupStore, SQLite hot backup/restore, CSV export/import, SQL file import
        let tmp = TempDir::new().expect("temp dir");
        let rt = DbRuntime::new().expect("rt");
        let handle = rt.handle();
        let data_dir = tmp.path().to_path_buf();

        rt.block_on(async move {
            handle
                .spawn(async move {
                    let storage_path = data_dir.join("thoptera_p4.db");
                    let storage = Storage::open_with_secret_key_policy(&storage_path, SecretKeyPolicy::ManagedDataDir)
                        .await
                        .expect("storage");
                    let state = Arc::new(AppState::new_with_plugin_and_agent_dir_and_app_version(
                        storage,
                        data_dir.join("p"),
                        data_dir.join("a"),
                        "0.1.0",
                    ));

                    let sqlite_file = data_dir.join("work.sqlite");
                    std::fs::File::create(&sqlite_file).expect("touch sqlite file");
                    let mut cfg = default_connection_config(DatabaseType::Sqlite, "Phase4 SQLite");
                    cfg.host = sqlite_file.to_string_lossy().to_string();
                    save_connection(state.clone(), cfg.clone()).await.expect("save conn");
                    connect_connection(state.clone(), cfg.clone()).await.expect("connect conn");

                    // Create & seed via SQL file import
                    let sql_file = data_dir.join("seed.sql");
                    std::fs::write(
                        &sql_file,
                        "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT, qty INTEGER);\n\
                         INSERT INTO items (id, label, qty) VALUES (1, 'widget', 10), (2, 'bolt', 25);\n",
                    )
                    .expect("write seed sql");
                    import_sql_file(
                        state.clone(),
                        cfg.id.clone(),
                        "main".into(),
                        None,
                        sql_file,
                        CancellationToken::new(),
                    )
                    .await
                    .expect("import sql file");

                    // Export CSV then re-import into a second table
                    let csv_path = data_dir.join("items.csv");
                    let exported = export_table_csv(
                        state.clone(),
                        cfg.id.clone(),
                        "main".into(),
                        None,
                        "items".into(),
                        csv_path.clone(),
                    )
                    .await
                    .expect("export csv");
                    assert_eq!(exported, 2);

                    let target = TransferEndpoint {
                        connection_id: cfg.id.clone(),
                        database: "main".into(),
                        schema: String::new(),
                    };
                    let plan = plan_import(state.clone(), target, "items_copy".into(), csv_path).await.expect("plan");
                    let summary = run_import(state.clone(), plan).await.expect("import csv");
                    assert_eq!(summary.rows_imported, 2);

                    // SQLite online backup + drop + restore
                    let bak_path = data_dir.join("work.bak.sqlite");
                    backup_sqlite_connection(
                        state.clone(),
                        cfg.id.clone(),
                        sqlite_file.to_string_lossy().to_string(),
                        bak_path.to_string_lossy().to_string(),
                    )
                    .await
                    .expect("backup sqlite");

                    execute_multi_sql(
                        state.clone(),
                        cfg.id.clone(),
                        "main".into(),
                        None,
                        "DELETE FROM items;".into(),
                        None,
                        tokio_util::sync::CancellationToken::new(),
                    )
                    .await
                    .expect("delete rows");

                    restore_sqlite_connection(state.clone(), cfg.id.clone(), bak_path.to_string_lossy().to_string())
                        .await
                        .expect("restore sqlite");

                    let after = execute_multi_sql(
                        state.clone(),
                        cfg.id.clone(),
                        "main".into(),
                        None,
                        "SELECT COUNT(*) AS cnt FROM items;".into(),
                        None,
                        tokio_util::sync::CancellationToken::new(),
                    )
                    .await
                    .expect("verify count");
                    assert_eq!(after[0].result.rows[0][0], serde_json::json!(2));

                    // BackupSchedule persistence
                    let sched = BackupSchedule {
                        id: "sched-1".into(),
                        name: "Nightly".into(),
                        enabled: true,
                        config: BackupConfig {
                            connection_id: cfg.id.clone(),
                            databases: vec!["main".into()],
                            table_filter_mode: "all".into(),
                            table_patterns: Vec::new(),
                            selected_tables: Vec::new(),
                            destination_directory: data_dir.join("bk").to_string_lossy().to_string(),
                            include_structure: true,
                            include_data: true,
                            include_objects: true,
                            drop_table_if_exists: false,
                            output_compression: "none".into(),
                            file_name_pattern: None,
                        },
                        frequency: "daily".into(),
                        interval_hours: 24,
                        time_of_day: "02:00".into(),
                        weekday: 1,
                        retention_count: 5,
                        run_directory_pattern: None,
                        time_zone: "UTC".into(),
                        created_at: "2026-12-15T00:00:00Z".into(),
                        updated_at: "2026-12-15T00:00:00Z".into(),
                        next_run_at: String::new(),
                        last_run_at: None,
                        last_run_status: None,
                    };
                    save_backup_schedule(state.clone(), data_dir.clone(), sched).await.expect("save schedule");
                    let snap = load_backup_snapshot(data_dir.clone()).await.expect("load snapshot");
                    assert_eq!(snap.schedules.len(), 1);
                    delete_backup_schedule(data_dir, "sched-1".into()).await.expect("delete schedule");
                })
                .await
                .unwrap();
        });
    }

    #[test]
    fn phase5_ai_mcp_plugin_and_session_roundtrip() {
        use crate::i18n::{Locale, tr};
        use crate::persistence::{SavedTab, WorkspaceSession};
        use dbx_ai_provider::ai::AiProvider;
        use dbx_core::mcp_policy::{policy_allows_connection, policy_allows_tool};
        use dbx_core::storage::McpGlobalPolicy;
        use dbx_core::tool_approval::{ToolApprovalWait, register_tool_approval};
        use tempfile::TempDir;

        // 1. i18n
        assert_eq!(tr(Locale::EnUs, "assistant"), "AI Assistant");
        assert_eq!(tr(Locale::ZhCn, "assistant"), "AI 助手");
        assert_eq!(tr(Locale::JaJp, "plugins"), "プラグイン");

        // 2. Session serialization round-trip
        let sess = WorkspaceSession {
            locale: Locale::ZhCn,
            tabs: vec![SavedTab { kind: "assistant".into(), title: "AI Assistant".into(), ..Default::default() }],
            ..Default::default()
        };
        let raw = serde_json::to_string(&sess).expect("serialize session");
        let parsed: WorkspaceSession = serde_json::from_str(&raw).expect("deserialize session");
        assert_eq!(parsed, sess);

        // 3. AI config, MCP Policy, Plugins, and Tool Approval
        let tmp = TempDir::new().expect("temp dir");
        let rt = DbRuntime::new().expect("rt");
        let handle = rt.handle();
        let data_dir = tmp.path().to_path_buf();

        rt.block_on(async move {
            handle
                .spawn(async move {
                    let storage_path = data_dir.join("thoptera_p5.db");
                    let storage = Storage::open_with_secret_key_policy(&storage_path, SecretKeyPolicy::ManagedDataDir)
                        .await
                        .expect("storage");
                    let state = Arc::new(AppState::new_with_plugin_and_agent_dir_and_app_version(
                        storage,
                        data_dir.join("p"),
                        data_dir.join("a"),
                        "0.1.0",
                    ));

                    // Encrypted AI config round-trip
                    let mut ai_cfg = default_ai_config(AiProvider::Openai);
                    ai_cfg.api_key = "sk-test-thoptera-secret".into();
                    save_ai_config(state.clone(), ai_cfg).await.expect("save ai cfg");
                    let loaded_ai = load_ai_config(state.clone()).await.expect("load ai cfg").expect("present");
                    assert_eq!(loaded_ai.api_key, "sk-test-thoptera-secret");
                    assert_eq!(loaded_ai.model, "gpt-4o-mini");

                    // MCP Global Policy round-trip + evaluation
                    let policy = McpGlobalPolicy {
                        read_only: true,
                        allow_dangerous_sql: false,
                        prompt_high_risk_sql: true,
                        allowed_connection_ids: Some(vec!["conn-1".into()]),
                        allowed_tool_names: Some(vec!["execute_query".into()]),
                        ..Default::default()
                    };
                    assert!(policy_allows_connection(&policy, None, "conn-1"));
                    assert!(!policy_allows_connection(&policy, None, "conn-2"));
                    assert!(policy_allows_tool(&policy, "execute_query"));
                    assert!(!policy_allows_tool(&policy, "drop_database"));
                    save_mcp_policy(state.clone(), policy).await.expect("save mcp policy");
                    let loaded_pol = load_mcp_policy(state.clone()).await.expect("load mcp policy");
                    assert!(loaded_pol.read_only);
                    assert!(loaded_pol.prompt_high_risk_sql);

                    // Installed plugins list
                    let plugins = list_installed_plugins(&state).expect("list plugins");
                    assert!(plugins.is_empty());

                    // Tool approval bridge
                    let notify = tokio::sync::Notify::new();
                    let pending = register_tool_approval("asst-sess-1");
                    let aid = pending.id().to_string();
                    assert!(resolve_assistant_tool_approval("asst-sess-1", &aid, true));
                    assert_eq!(
                        pending.wait(std::time::Duration::from_secs(2), &notify).await,
                        ToolApprovalWait::Approved
                    );
                })
                .await
                .unwrap();
        });
    }
}
