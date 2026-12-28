use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use dbx_core::connection::AppState;
use dbx_core::csv_export::{CsvQuoteMode, TableCsvExportOptions, export_table_data_csv_core};
use dbx_core::db::ColumnInfo;
use dbx_core::driver_runtime::{
    DriverRuntimeSummary, collect_driver_runtime_summary, restart_driver_runtime, stop_driver_runtime,
};
use dbx_core::models::connection::DatabaseType;
use dbx_core::scheduled_backup::{
    BackupCommand, BackupConfig, BackupSchedule, BackupService, BackupSnapshot, BackupStore, RunRequest,
};
use dbx_core::sql::{SqlFileEncoding, SqlFileRequest, SqlFileStatus};
use dbx_core::sql_file_import::execute_sql_file_path;
use dbx_core::sqlite_backup::{SqliteBackupOptions, backup_sqlite_database, restore_sqlite_database};
use dbx_core::table_import::{
    ParsedImportFile, TableImportColumnMapping, TableImportMode, TableImportParseOptions, TableImportRequest,
    TableImportSummary, build_import_create_table_plan, import_table_file_core, parse_import_file_with_options,
};
use dbx_core::transfer::{
    TransferColumnNameCase, TransferContent, TransferMode, TransferOwnershipPolicy, TransferProgress, TransferRequest,
    TransferStatus, TransferTableNameCase,
};
use dbx_core::transfer_runner::run_transfer;
use tokio_util::sync::CancellationToken;

use super::{get_columns, list_tables};

pub async fn collect_driver_runtimes(state: Arc<AppState>) -> DriverRuntimeSummary {
    collect_driver_runtime_summary(&state).await
}

pub async fn stop_runtime(state: Arc<AppState>, id: String) -> Result<(), String> {
    stop_driver_runtime(&state, &id).await
}

pub async fn restart_runtime(state: Arc<AppState>, id: String) -> Result<(), String> {
    restart_driver_runtime(&state, &id).await
}

pub async fn export_table_csv(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: Option<String>,
    table_name: String,
    file_path: PathBuf,
) -> Result<u64, String> {
    let opts = TableCsvExportOptions {
        file_path: file_path.to_string_lossy().to_string(),
        connection_id,
        database,
        schema,
        table_name,
        columns: Vec::new(),
        page_size: None,
        timeout_secs: None,
        csv_quote_mode: CsvQuoteMode::default(),
        csv_without_bom: false,
        null_literal: "\\N".into(),
    };
    Box::pin(export_table_data_csv_core(&state, opts)).await
}

pub async fn preview_import_file(path: PathBuf, preview_limit: usize) -> Result<ParsedImportFile, String> {
    let path_str = path.to_string_lossy().to_string();
    Box::pin(parse_import_file_with_options(&path_str, None, &TableImportParseOptions::default(), preview_limit)).await
}

/// How one column of an imported file reaches the target table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportColumn {
    pub source: String,
    /// Empty when the column is left out.
    pub target: String,
    pub data_type: String,
}

/// A reviewed import: nothing is written until it is passed to [`run_import`].
#[derive(Clone, Debug)]
pub struct ImportPlan {
    pub path: PathBuf,
    pub target: TransferEndpoint,
    pub db_type: DatabaseType,
    pub table: String,
    /// The table is already there, so its own column types apply.
    pub table_exists: bool,
    pub columns: Vec<ImportColumn>,
}

/// Enough rows that a stray value deep in a column still widens its type.
const IMPORT_SAMPLE_ROWS: usize = 5_000;

impl ImportPlan {
    fn mappings(&self) -> Vec<TableImportColumnMapping> {
        let used = self.columns.iter().filter(|c| !c.target.trim().is_empty());
        used.map(|column| TableImportColumnMapping {
            source_column: column.source.clone(),
            target_column: column.target.trim().to_string(),
            target_data_type: Some(column.data_type.trim().to_string()).filter(|t| !self.table_exists && !t.is_empty()),
            generator: None,
        })
        .collect()
    }

    /// The `CREATE TABLE` this import would run, or `None` when the table exists.
    pub fn create_table_sql(&self) -> Result<Option<String>, String> {
        if self.table_exists {
            return Ok(None);
        }
        let columns = self.columns.iter().map(|c| c.source.clone()).collect();
        let source = ParsedImportFile { columns, rows: Vec::new(), total_rows: 0, effective_encoding: None };
        build_import_create_table_plan(&source, &self.mappings(), &self.table, &self.target.schema, &self.db_type)
            .map(|plan| Some(plan.sql))
    }
}

/// Reads the file and the target table, and proposes a mapping.
pub async fn plan_import(
    state: Arc<AppState>,
    target: TransferEndpoint,
    table: String,
    path: PathBuf,
) -> Result<ImportPlan, String> {
    let db_type = {
        let configs = state.configs.read().await;
        configs.get(&target.connection_id).map(|c| c.db_type).ok_or("Target connection not found")?
    };
    let mut parsed = preview_import_file(path.clone(), IMPORT_SAMPLE_ROWS).await?;
    // An empty cell says nothing about the type of its column.
    for cell in parsed.rows.iter_mut().flatten() {
        if cell.as_str().is_some_and(|text| text.trim().is_empty()) {
            *cell = serde_json::Value::Null;
        }
    }
    let existing = super::get_columns(
        state,
        target.connection_id.clone(),
        target.database.clone(),
        target.schema.clone(),
        table.clone(),
    )
    .await
    .unwrap_or_default();
    let columns = if existing.is_empty() {
        let mappings: Vec<_> = parsed
            .columns
            .iter()
            .map(|name| TableImportColumnMapping {
                source_column: name.clone(),
                target_column: name.clone(),
                target_data_type: None,
                generator: None,
            })
            .collect();
        build_import_create_table_plan(&parsed, &mappings, &table, &target.schema, &db_type)?
            .columns
            .into_iter()
            .map(|column| ImportColumn {
                source: column.name.clone(),
                target: column.name,
                data_type: exact_numeric_type(&column.data_type, db_type),
            })
            .collect()
    } else {
        let key = |name: &str| name.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
        parsed
            .columns
            .iter()
            .map(|name| {
                let found = existing
                    .iter()
                    .find(|c| &c.name == name)
                    .or_else(|| existing.iter().find(|c| !key(name).is_empty() && key(&c.name) == key(name)));
                ImportColumn {
                    source: name.clone(),
                    target: found.map(|c| c.name.clone()).unwrap_or_default(),
                    data_type: found.map(|c| c.data_type.clone()).unwrap_or_default(),
                }
            })
            .collect()
    };
    Ok(ImportPlan { path, target, db_type, table, table_exists: !existing.is_empty(), columns })
}

/// DBX proposes floating point for decimals. That changes values such as amounts, so an
/// exact type is offered instead where the engine has one without a fixed scale, or a wide
/// one otherwise. The user can still pick another type.
fn exact_numeric_type(data_type: &str, db_type: DatabaseType) -> String {
    match (data_type, db_type) {
        ("DOUBLE PRECISION", _) => "NUMERIC".into(),
        ("BINARY_DOUBLE", _) => "NUMBER".into(),
        ("DOUBLE", DatabaseType::Mysql) | ("FLOAT", DatabaseType::SqlServer) => "DECIMAL(38,10)".into(),
        _ => data_type.to_string(),
    }
}

pub async fn run_import(state: Arc<AppState>, plan: ImportPlan) -> Result<TableImportSummary, String> {
    let mappings = plan.mappings();
    if mappings.is_empty() {
        return Err("Map at least one column.".into());
    }
    let pool_key = state.get_or_create_pool(&plan.target.connection_id, Some(&plan.target.database)).await?;
    let req = TableImportRequest {
        import_id: uuid::Uuid::new_v4().to_string(),
        connection_id: plan.target.connection_id,
        database: plan.target.database,
        schema: plan.target.schema,
        table: plan.table,
        file_path: plan.path.to_string_lossy().to_string(),
        source_ref: None,
        source_format: None,
        parse_options: TableImportParseOptions::default(),
        mappings,
        mode: TableImportMode::Append,
        create_table: !plan.table_exists,
        batch_size: 500,
        date_time_format: None,
        prepared_source: None,
        retain_source: false,
        conflict_policy: None,
        skip_duplicate_rows: false,
        continue_on_error: false,
    };
    Box::pin(import_table_file_core(&state, &req, &plan.db_type, &pool_key, |_| Box::pin(async { false }), |_| {}))
        .await
}

/// Runs every statement of a SQL file and says how many ran. It stops at the first error.
pub async fn import_sql_file(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: Option<String>,
    file_path: PathBuf,
    cancel: CancellationToken,
) -> Result<String, String> {
    let req = SqlFileRequest {
        execution_id: uuid::Uuid::new_v4().to_string(),
        connection_id,
        database,
        schema,
        file_path: file_path.to_string_lossy().to_string(),
        continue_on_error: false,
        txn_session_id: None,
        mysql_disable_autocommit: false,
        selected_tables: None,
        part_cooldown_ms: 0,
        skip_relational_constraints: false,
        failure_log_enabled: false,
        encoding: SqlFileEncoding::default(),
        resolve_includes: false,
    };
    let (mut ran, mut cancelled) = (0, false);
    let result = Box::pin(execute_sql_file_path(&state, &req, &file_path, cancel, Instant::now(), |progress| {
        ran = progress.success_count.max(ran);
        cancelled |= progress.status == SqlFileStatus::Cancelled;
    }))
    .await;
    let earlier = format!("Statements that ran before: {ran}. What they changed may already be saved.");
    match result {
        // DBX reports a cancelled file as a success.
        Ok(()) if cancelled => Err(format!("Stopped. {earlier}")),
        Ok(()) => Ok(format!("Statements executed: {ran}.")),
        Err(error) => Err(format!("{}\n{earlier}", super::query_ops::without_dbx_advice(error))),
    }
}

/// One side of a transfer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferEndpoint {
    pub connection_id: String,
    pub database: String,
    pub schema: String,
}

/// Target column names per table and source column. An empty name leaves the column out.
pub type ColumnMapping = HashMap<String, HashMap<String, String>>;

/// Columns of a table to copy, and of the table that would receive them if it exists.
#[derive(Clone, Debug)]
pub struct TransferColumns {
    pub table: String,
    pub source: Vec<ColumnInfo>,
    pub target: Option<Vec<ColumnInfo>>,
}

pub async fn load_transfer_columns(
    state: Arc<AppState>,
    source: TransferEndpoint,
    target: Option<TransferEndpoint>,
    tables: Vec<String>,
) -> Result<Vec<TransferColumns>, String> {
    let columns = |at: &TransferEndpoint, table: String| {
        get_columns(state.clone(), at.connection_id.clone(), at.database.clone(), at.schema.clone(), table)
    };
    let existing = match target.clone() {
        Some(at) => list_tables(state.clone(), at.connection_id, at.database, at.schema).await?,
        None => Vec::new(),
    };
    let mut loaded = Vec::new();
    for table in tables {
        let from = columns(&source, table.clone()).await?;
        if from.is_empty() {
            return Err(format!("Table {table} was not found in the source."));
        }
        let found = existing
            .iter()
            .find(|t| t.name == table)
            .or_else(|| existing.iter().find(|t| t.name.eq_ignore_ascii_case(&table)));
        let into = match (&target, found) {
            (Some(at), Some(found)) => Some(columns(at, found.name.clone()).await?),
            _ => None,
        };
        loaded.push(TransferColumns { table, source: from, target: into });
    }
    Ok(loaded)
}

/// Copies tables between databases. With `replace_existing`, rows already in the target
/// tables are deleted first; otherwise rows are appended.
///
/// `Ok` means every table was copied. A partial result is an error, because its tables
/// may already have been changed.
pub async fn run_database_transfer(
    state: Arc<AppState>,
    source: TransferEndpoint,
    target: TransferEndpoint,
    tables: Vec<String>,
    replace_existing: bool,
    columns: ColumnMapping,
) -> Result<TransferProgress, String> {
    if tables.is_empty() {
        return Err("Enter at least one table to transfer.".into());
    }
    let (src_type, tgt_type) = {
        let cfgs = state.configs.read().await;
        let s = cfgs.get(&source.connection_id).ok_or("Source connection not found")?;
        let t = cfgs.get(&target.connection_id).ok_or("Target connection not found")?;
        if t.read_only {
            return Err("The target connection is read-only.".into());
        }
        // Replacing a table with itself would delete the rows before they are read.
        let same_server = s.id == t.id
            || (s.db_type == t.db_type
                && s.host.eq_ignore_ascii_case(&t.host)
                && s.port == t.port
                && s.transport_layers.is_empty()
                && t.transport_layers.is_empty());
        if same_server
            && source.database.eq_ignore_ascii_case(&target.database)
            && source.schema.eq_ignore_ascii_case(&target.schema)
        {
            return Err("Source and target are the same database and schema.".into());
        }
        (s.db_type, t.db_type)
    };
    let total = tables.len();
    let TransferEndpoint { connection_id: source_connection_id, database: source_database, schema: source_schema } =
        source;
    let TransferEndpoint { connection_id: target_connection_id, database: target_database, schema: target_schema } =
        target;
    let source_pool_key = state.get_or_create_pool(&source_connection_id, Some(&source_database)).await?;
    let target_pool_key = state.get_or_create_pool(&target_connection_id, Some(&target_database)).await?;
    let req = TransferRequest {
        transfer_id: uuid::Uuid::new_v4().to_string(),
        source_connection_id,
        source_database,
        source_schema,
        source_catalog: None,
        target_connection_id,
        target_database,
        target_schema,
        target_catalog: None,
        tables,
        create_table: true,
        content: TransferContent::StructureAndData,
        objects: None,
        mode: if replace_existing { TransferMode::Overwrite } else { TransferMode::Append },
        target_table_name_case: TransferTableNameCase::Preserve,
        target_table_names: Default::default(),
        target_column_names: columns,
        target_column_name_case: TransferColumnNameCase::Preserve,
        quote_target_column_names: true,
        strip_not_null: false,
        transaction_per_table: false,
        ownership_policy: TransferOwnershipPolicy::Skip,
        batch_size: 1000,
        table_filters: Default::default(),
        drop_target_before_create: false,
        drop_target_confirmed: false,
        oracle_packages: None,
    };
    // The last report only counts the tables that failed. The reason comes with the table's own report.
    let reasons = Arc::new(std::sync::Mutex::new(Vec::new()));
    let collected = reasons.clone();
    // Every report counts the rows of its own table only, the last one too. Grants and the like are
    // reported after the tables and are not rows.
    let rows = Arc::new(std::sync::Mutex::new(HashMap::new()));
    let counted = rows.clone();
    let on_progress = move |progress: TransferProgress| {
        if progress.table_index < total {
            counted.lock().unwrap().insert(progress.table_index, progress.rows_transferred);
        }
        if let (TransferStatus::Error, false, Some(reason)) = (&progress.status, progress.terminal, &progress.error) {
            collected.lock().unwrap().push(format!("{}: {reason}", progress.table));
        }
    };
    let mut prog = Box::pin(run_transfer(
        state,
        req,
        src_type,
        tgt_type,
        source_pool_key,
        target_pool_key,
        None,
        None,
        on_progress,
    ))
    .await;
    prog.rows_transferred = rows.lock().unwrap().values().sum();
    match (&prog.status, &prog.error) {
        (TransferStatus::Done, None) => Ok(prog),
        (TransferStatus::Cancelled, _) => Err(format!("Cancelled after {} rows.", prog.rows_transferred)),
        (_, reason) => Err(format!(
            "Stopped at table {} of {total} after {} rows: {}",
            prog.table_index,
            prog.rows_transferred,
            [reason.clone().unwrap_or("the transfer did not report completion".into())]
                .into_iter()
                .chain(reasons.lock().unwrap().drain(..))
                .collect::<Vec<_>>()
                .join("\n")
        )),
    }
}

pub async fn backup_sqlite_connection(
    state: Arc<AppState>,
    connection_id: String,
    source_path: String,
    destination_path: String,
) -> Result<(), String> {
    let pool_key = state.get_or_create_pool(&connection_id, Some("main")).await?;
    let handle = state.pool_handle(&pool_key).await.ok_or("Pool not found")?;
    let sqlite_pool = match handle {
        dbx_core::connection::PoolKind::Sqlite(p) => p,
        _ => return Err("Backup helper is for SQLite connections".into()),
    };
    backup_sqlite_database(sqlite_pool, SqliteBackupOptions { source_path, destination_path }).await
}

pub async fn restore_sqlite_connection(
    state: Arc<AppState>,
    connection_id: String,
    source_path: String,
) -> Result<(), String> {
    let pool_key = state.get_or_create_pool(&connection_id, Some("main")).await?;
    let handle = state.pool_handle(&pool_key).await.ok_or("Pool not found")?;
    let sqlite_pool = match handle {
        dbx_core::connection::PoolKind::Sqlite(p) => p,
        _ => return Err("Restore helper is for SQLite connections".into()),
    };
    restore_sqlite_database(sqlite_pool, &source_path).await
}

pub async fn load_backup_snapshot(data_dir: PathBuf) -> Result<BackupSnapshot, String> {
    BackupStore::new(&data_dir).snapshot().await
}

/// Runs due and queued backups until `stop` is cancelled. DBX elects one worker per
/// profile, so a second window or `dbx-web` on the same data does not run them twice.
pub fn start_backup_worker(state: Arc<AppState>, data_dir: &Path, stop: CancellationToken) {
    BackupService::new(state, data_dir, None).start(stop);
}

/// Everything in `database`, or in every database when it is empty.
pub fn full_backup_config(connection_id: String, database: String, destination: String) -> BackupConfig {
    BackupConfig {
        connection_id,
        databases: Some(database).filter(|d| !d.is_empty()).into_iter().collect(),
        table_filter_mode: "all".into(),
        table_patterns: Vec::new(),
        selected_tables: Vec::new(),
        destination_directory: destination,
        include_structure: true,
        include_data: true,
        include_objects: true,
        drop_table_if_exists: false,
        output_compression: "none".into(),
        file_name_pattern: None,
    }
}

pub async fn save_backup_schedule(
    state: Arc<AppState>,
    data_dir: PathBuf,
    schedule: BackupSchedule,
) -> Result<(), String> {
    std::fs::create_dir_all(&schedule.config.destination_directory)
        .map_err(|e| format!("The backup directory cannot be created: {e}"))?;
    BackupService::new(state, &data_dir, None).command(BackupCommand::Save { schedule }).await.map(drop)
}

/// Queues a backup and waits for the worker to finish it. Returns the files written.
pub async fn run_backup_now(
    state: Arc<AppState>,
    data_dir: PathBuf,
    config: BackupConfig,
    cancel: CancellationToken,
) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(&config.destination_directory)
        .map_err(|e| format!("The backup directory cannot be created: {e}"))?;
    let service = BackupService::new(state, &data_dir, None);
    let request =
        RunRequest { schedule_id: None, config: Some(config), display_name: None, time_zone: Some(local_time_zone()) };
    let queued = service.command(BackupCommand::Run { request }).await?;
    let id = queued.get("id").and_then(|id| id.as_str()).ok_or("The backup was not queued")?.to_string();
    let store = BackupStore::new(&data_dir);
    let mut stopping = false;
    loop {
        if cancel.is_cancelled() && !stopping {
            stopping = true;
            service.command(BackupCommand::Cancel { id: id.clone() }).await?;
        }
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        let run = store.snapshot().await?.runs.into_iter().find(|run| run.id == id);
        let run = run.ok_or("The backup disappeared from the queue")?;
        match run.status.as_str() {
            "success" => return Ok(run.files.into_iter().map(|file| file.file_path).collect()),
            "failed" | "cancelled" => {
                return Err(run.error.unwrap_or_else(|| format!("The backup was {}.", run.status)));
            }
            _ => {}
        }
    }
}

pub fn local_time_zone() -> String {
    iana_time_zone::get_timezone().unwrap_or_else(|_| "UTC".into())
}

pub async fn delete_backup_schedule(data_dir: PathBuf, id: String) -> Result<(), String> {
    BackupStore::new(&data_dir).delete_schedule(id).await
}
