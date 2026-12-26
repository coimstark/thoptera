use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tibero::Pool;
use tokio_util::sync::CancellationToken;

use crate::dsn::{inherited_dsn_file, resolve_tibero_dsn, DEFAULT_TIBERO_PORT};
use crate::execution::{resolve_query_timeout, MAX_ROWS, QUERY_CANCELED};
use crate::external::{self, ExternalDriver};
use crate::models::connection::ConnectionConfig;
use crate::native::{self, map_tibero_error};
use crate::sql_catalog::{
    explain_plan_sql, fetch_explain_plan_sql, format_plan_rows, get_columns_sql, list_constraints_sql,
    list_databases_sql, list_foreign_keys_sql, list_indexes_sql, list_objects_sql, list_tables_sql, list_triggers_sql,
    object_source_sql,
};
use crate::types::{
    ColumnInfo, ConstraintInfo, DatabaseInfo, ForeignKeyInfo, IndexInfo, ObjectInfo, QueryResult, TableInfo,
    TriggerInfo,
};
use crate::{TiberoParam, TiberoStreamItem};
use dbx_sql_core::query_execution_sql::check_read_only;
use dbx_types::models::connection::DatabaseType;

/// Everything that is needed to connect, wherever the vendor client runs.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Target {
    pub definition: String,
    pub dsn_alias: String,
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub native_lib_dir: Option<String>,
    pub connect_timeout_secs: u64,
    #[serde(default)]
    pub query_timeout_secs: Option<u64>,
    #[serde(default)]
    pub read_only: bool,
}

pub(crate) struct Statement<'a> {
    pub sql: &'a str,
    pub params: &'a [TiberoParam],
    pub max_rows: usize,
    pub timeout: Option<Duration>,
}

/// Where the vendor client runs.
enum Backend {
    /// In this process.
    Native(Pool),
    /// In a driver process, usually on another computer.
    External(Arc<ExternalDriver>),
}

struct TiberoClientInner {
    backend: Backend,
    query_timeout: Option<Duration>,
}

/// Asynchronous Tibero client. Every function below behaves the same with both backends.
#[derive(Clone)]
pub struct TiberoClient {
    inner: Arc<TiberoClientInner>,
    pub default_schema: String,
    pub dsn_alias: String,
    pub read_only: bool,
}

/// Callers check too, but the driver is the last point that every path goes through.
fn refuse_write_when_read_only(client: &TiberoClient, sql: &str) -> Result<(), String> {
    if client.read_only {
        return check_read_only(sql, &client.dsn_alias, DatabaseType::Tibero);
    }
    Ok(())
}

pub async fn connect(config: &ConnectionConfig, host: &str, port: u16) -> Result<TiberoClient, String> {
    // The SDK points `TB_DSN_FILE` at its own file once it connects.
    inherited_dsn_file();
    let settings = config.tibero_settings();
    let username = config.username.trim();
    if username.is_empty() {
        return Err("Tibero username is required".to_string());
    }
    let password = config.password.as_str();
    if password.is_empty() {
        return Err("Tibero password is required".to_string());
    }
    let database = config.database.as_deref().unwrap_or("tibero");
    let effective_port = if port == 0 {
        if config.port == 0 {
            DEFAULT_TIBERO_PORT
        } else {
            config.port
        }
    } else {
        port
    };

    let resolved_dsn = resolve_tibero_dsn(
        host,
        effective_port,
        database,
        settings.dsn_alias.as_deref(),
        settings.dsn_file.as_deref(),
    )?;

    let target = Target {
        definition: resolved_dsn.definition,
        dsn_alias: resolved_dsn.dsn_alias,
        username: username.to_string(),
        password: password.to_string(),
        native_lib_dir: settings.native_lib_dir,
        connect_timeout_secs: config.effective_connect_timeout_secs().clamp(1, 30),
        query_timeout_secs: resolve_query_timeout(Some(config.effective_query_timeout_secs()))
            .map(|timeout| timeout.as_secs()),
        read_only: config.read_only,
    };
    match external::launch(settings.driver_host.as_deref())? {
        Some(launch) => {
            if host != config.host.trim() {
                return Err("The external Tibero driver connects from its own computer, so this connection cannot \
                            also use an SSH tunnel or a proxy. Remove one of the two."
                    .to_string());
            }
            Ok(TiberoClient::new(Backend::External(ExternalDriver::connect(launch, &target).await?), &target))
        }
        None => open_native(target).await,
    }
}

pub(crate) async fn open_native(target: Target) -> Result<TiberoClient, String> {
    let pool = native::open(target.clone()).await?;
    Ok(TiberoClient::new(Backend::Native(pool), &target))
}

impl TiberoClient {
    fn new(backend: Backend, target: &Target) -> Self {
        let query_timeout = target.query_timeout_secs.map(Duration::from_secs);
        Self {
            inner: Arc::new(TiberoClientInner { backend, query_timeout }),
            default_schema: target.username.to_ascii_uppercase(),
            dsn_alias: target.dsn_alias.clone(),
            read_only: target.read_only,
        }
    }

    /// Whether statements run in a driver process instead of this one.
    pub fn is_external(&self) -> bool {
        matches!(self.inner.backend, Backend::External(_))
    }

    /// The pool in this process, which the driver process reads its cursors from.
    pub(crate) fn pool(&self) -> Option<&Pool> {
        match &self.inner.backend {
            Backend::Native(pool) => Some(pool),
            Backend::External(_) => None,
        }
    }
}

pub async fn test_connection(client: &TiberoClient) -> Result<(), String> {
    match &client.inner.backend {
        Backend::Native(pool) => pool.health().await.map_err(map_tibero_error),
        Backend::External(driver) => driver.validate().await,
    }
}

pub async fn close(client: &TiberoClient) -> Result<(), String> {
    match &client.inner.backend {
        Backend::Native(pool) => pool.close(Duration::from_secs(5)).await.map_err(map_tibero_error),
        Backend::External(driver) => {
            driver.shut_down().await;
            Ok(())
        }
    }
}

pub async fn execute_query(client: &TiberoClient, sql: &str) -> Result<QueryResult, String> {
    execute_query_with_options(client, sql, &[], Some(MAX_ROWS), client.inner.query_timeout, None).await
}

pub async fn execute_query_with_options(
    client: &TiberoClient,
    sql: &str,
    params: &[TiberoParam],
    max_rows: Option<usize>,
    timeout: Option<Duration>,
    cancel: Option<CancellationToken>,
) -> Result<QueryResult, String> {
    if cancel.as_ref().is_some_and(CancellationToken::is_cancelled) {
        return Err(QUERY_CANCELED.to_string());
    }
    refuse_write_when_read_only(client, sql)?;
    let timeout = timeout.or(client.inner.query_timeout);
    let statement = Statement { sql, params, max_rows: max_rows.unwrap_or(MAX_ROWS), timeout };
    match &client.inner.backend {
        Backend::Native(pool) => native::run(pool, &statement, cancel.as_ref()).await,
        Backend::External(driver) => driver.run(&statement, cancel).await,
    }
}

/// Exports use this: without a limit every row arrives, whatever the size of the result.
pub async fn stream_first_result_set<F>(
    client: &TiberoClient,
    sql: &str,
    max_rows: Option<usize>,
    cancel: Option<CancellationToken>,
    mut on_item: F,
) -> Result<(), String>
where
    F: FnMut(TiberoStreamItem) -> Result<(), String>,
{
    refuse_write_when_read_only(client, sql)?;
    let cancel = cancel.unwrap_or_default();
    let mut left = max_rows.unwrap_or(usize::MAX);
    let on_item = |item| {
        left -= usize::from(matches!(item, TiberoStreamItem::Row(_)));
        on_item(item).map(|()| left > 0)
    };
    match &client.inner.backend {
        Backend::Native(pool) => {
            let stream = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(QUERY_CANCELED.to_string()),
                stream = native::start(pool.clone(), sql, client.inner.query_timeout) => stream?,
            };
            native::read_stream(stream, &cancel, on_item).await
        }
        Backend::External(driver) => driver.stream(sql, client.inner.query_timeout, cancel, on_item).await,
    }
}

/// A transaction the user controls. It owns one physical connection, so statements from
/// other tabs, which go through the pool, can never join it.
///
/// Dropping it rolls back and withholds the connection until that finished.
pub struct TiberoTransaction {
    client: TiberoClient,
    tx: Option<OpenTransaction>,
}

enum OpenTransaction {
    Native(tibero::Transaction),
    External(external::Session),
}

const TRANSACTION_ENDED: &str = "The Tibero transaction has already ended";

pub async fn begin_transaction(client: &TiberoClient) -> Result<TiberoTransaction, String> {
    let tx = match &client.inner.backend {
        Backend::Native(pool) => OpenTransaction::Native(pool.begin().await.map_err(map_tibero_error)?),
        Backend::External(driver) => OpenTransaction::External(driver.begin().await?),
    };
    Ok(TiberoTransaction { client: client.clone(), tx: Some(tx) })
}

impl TiberoTransaction {
    pub async fn execute(&mut self, sql: &str, max_rows: usize) -> Result<QueryResult, String> {
        refuse_write_when_read_only(&self.client, sql)?;
        self.run(sql, max_rows, self.client.inner.query_timeout, None).await
    }

    pub(crate) async fn run(
        &mut self,
        sql: &str,
        max_rows: usize,
        timeout: Option<Duration>,
        cancel: Option<CancellationToken>,
    ) -> Result<QueryResult, String> {
        let statement = Statement { sql, params: &[], max_rows, timeout };
        match self.tx.as_mut().ok_or(TRANSACTION_ENDED)? {
            OpenTransaction::Native(tx) => native::run(tx, &statement, cancel.as_ref()).await,
            OpenTransaction::External(session) => session.run(&statement, cancel).await,
        }
    }

    /// An error here can mean that the outcome is unknown; the message then says so.
    pub async fn commit(&mut self) -> Result<(), String> {
        match self.tx.take().ok_or(TRANSACTION_ENDED)? {
            OpenTransaction::Native(tx) => tx.commit().await.map_err(map_tibero_error),
            OpenTransaction::External(session) => session.commit().await,
        }
    }

    pub async fn rollback(&mut self) -> Result<(), String> {
        match self.tx.take() {
            Some(OpenTransaction::Native(tx)) => tx.rollback().await.map_err(map_tibero_error),
            Some(OpenTransaction::External(session)) => session.rollback().await,
            None => Ok(()),
        }
    }
}

fn cell_str(row: &[serde_json::Value], idx: usize) -> Option<String> {
    match row.get(idx)? {
        serde_json::Value::Null => None,
        serde_json::Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

fn cell_i32(row: &[serde_json::Value], idx: usize) -> Option<i32> {
    cell_str(row, idx).and_then(|s| s.trim().parse::<i32>().ok())
}

pub async fn list_databases(client: &TiberoClient) -> Result<Vec<DatabaseInfo>, String> {
    let res = execute_query(client, list_databases_sql()).await?;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|row| cell_str(&row, 0).map(|name| DatabaseInfo { name, ..Default::default() }))
        .collect())
}

pub async fn list_schemas(client: &TiberoClient) -> Result<Vec<String>, String> {
    let res = execute_query(client, list_databases_sql()).await?;
    Ok(res.rows.into_iter().filter_map(|row| cell_str(&row, 0)).collect())
}

pub async fn list_tables(client: &TiberoClient, schema: &str, filter: Option<&str>) -> Result<Vec<TableInfo>, String> {
    let target_schema = if schema.trim().is_empty() { &client.default_schema } else { schema };
    let res = execute_query(client, &list_tables_sql(target_schema, filter)).await?;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|row| {
            let name = cell_str(&row, 0)?;
            let table_type = cell_str(&row, 1).unwrap_or_else(|| "TABLE".to_string());
            let valid = cell_str(&row, 2).map(|s| s.eq_ignore_ascii_case("VALID"));
            let comment = cell_str(&row, 3);
            Some(TableInfo { name, table_type, valid, comment, parent_schema: None, parent_name: None })
        })
        .collect())
}

pub async fn list_objects(client: &TiberoClient, schema: &str) -> Result<Vec<ObjectInfo>, String> {
    let target_schema = if schema.trim().is_empty() { &client.default_schema } else { schema };
    let res = execute_query(client, &list_objects_sql(target_schema)).await?;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|row| {
            let name = cell_str(&row, 0)?;
            let object_type = cell_str(&row, 1)?;
            let schema_val = cell_str(&row, 2);
            let valid = cell_str(&row, 3).map(|s| s.eq_ignore_ascii_case("VALID"));
            let comment = cell_str(&row, 4);
            let created_at = cell_str(&row, 5);
            let updated_at = cell_str(&row, 6);
            let parent_schema = cell_str(&row, 7);
            let parent_name = cell_str(&row, 8);
            Some(ObjectInfo {
                name,
                object_type,
                schema: schema_val,
                valid,
                signature: None,
                custom_type_kind: None,
                has_members: None,
                comment,
                created_at,
                updated_at,
                parent_schema,
                parent_name,
                trigger: None,
                xugu_type_members_expandable: None,
            })
        })
        .collect())
}

pub async fn get_columns(client: &TiberoClient, schema: &str, table: &str) -> Result<Vec<ColumnInfo>, String> {
    let target_schema = if schema.trim().is_empty() { &client.default_schema } else { schema };
    let res = execute_query(client, &get_columns_sql(target_schema, table)).await?;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|row| {
            let name = cell_str(&row, 0)?;
            let data_type = cell_str(&row, 1).unwrap_or_else(|| "UNKNOWN".to_string());
            let is_nullable = cell_str(&row, 2).is_none_or(|s| s.eq_ignore_ascii_case("Y"));
            let column_default = cell_str(&row, 3).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            let is_primary_key = cell_i32(&row, 4).unwrap_or(0) == 1;
            let is_unique = cell_i32(&row, 5).unwrap_or(0) == 1;
            let numeric_precision = cell_i32(&row, 6);
            let numeric_scale = cell_i32(&row, 7);
            let character_maximum_length = cell_i32(&row, 8);
            let comment = cell_str(&row, 9);
            Some(ColumnInfo {
                name,
                data_type,
                resolved_schema: Some(target_schema.to_ascii_uppercase()),
                resolved_table: Some(table.to_ascii_uppercase()),
                resolved_object_type: Some("TABLE".to_string()),
                is_nullable,
                column_default,
                is_primary_key,
                is_unique,
                extra: None,
                comment,
                numeric_precision,
                numeric_scale,
                character_maximum_length,
                ..Default::default()
            })
        })
        .collect())
}

pub async fn list_indexes(client: &TiberoClient, schema: &str, table: &str) -> Result<Vec<IndexInfo>, String> {
    let target_schema = if schema.trim().is_empty() { &client.default_schema } else { schema };
    let res = execute_query(client, &list_indexes_sql(target_schema, table)).await?;
    let mut grouped: Vec<IndexInfo> = Vec::new();
    for row in res.rows {
        let Some(name) = cell_str(&row, 1) else { continue };
        let owner = cell_str(&row, 0);
        let is_unique = cell_str(&row, 2).is_some_and(|s| s.eq_ignore_ascii_case("UNIQUE"));
        let index_type = cell_str(&row, 3);
        let col = cell_str(&row, 4).unwrap_or_default();
        let direction = cell_str(&row, 6).unwrap_or_else(|| "ASC".to_string());
        let is_primary = cell_i32(&row, 7).unwrap_or(0) == 1;
        let constraint_backed = cell_i32(&row, 8).unwrap_or(0) == 1;

        if let Some(existing) = grouped.iter_mut().find(|idx| idx.name == name) {
            existing.columns.push(col);
            existing.key_directions.push(direction);
        } else {
            grouped.push(IndexInfo {
                owner,
                name,
                columns: vec![col],
                is_unique: is_unique || is_primary,
                is_primary,
                filter: None,
                index_type,
                included_columns: None,
                comment: None,
                key_is_expression: Vec::new(),
                key_directions: vec![direction],
                visibility: None,
                key_metadata_complete: false,
                column_opclasses: Vec::new(),
                key_options: Vec::new(),
                constraint_backed,
            });
        }
    }
    Ok(grouped)
}

pub async fn list_foreign_keys(
    client: &TiberoClient,
    schema: &str,
    table: &str,
) -> Result<Vec<ForeignKeyInfo>, String> {
    let target_schema = if schema.trim().is_empty() { &client.default_schema } else { schema };
    let res = execute_query(client, &list_foreign_keys_sql(target_schema, table)).await?;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|row| {
            let name = cell_str(&row, 0)?;
            let column = cell_str(&row, 1)?;
            let ref_schema = cell_str(&row, 2);
            let ref_table = cell_str(&row, 3)?;
            let ref_column = cell_str(&row, 4)?;
            let on_delete = cell_str(&row, 5);
            Some(ForeignKeyInfo { name, column, ref_schema, ref_table, ref_column, on_update: None, on_delete })
        })
        .collect())
}

pub async fn list_constraints(client: &TiberoClient, schema: &str, table: &str) -> Result<Vec<ConstraintInfo>, String> {
    let target_schema = if schema.trim().is_empty() { &client.default_schema } else { schema };
    let res = execute_query(client, &list_constraints_sql(target_schema, table)).await?;
    let mut out: Vec<ConstraintInfo> = Vec::new();
    for row in res.rows {
        let Some(name) = cell_str(&row, 0) else { continue };
        let ctype = cell_str(&row, 1).unwrap_or_default();
        let mapped_type = match ctype.as_str() {
            "P" => "PRIMARY KEY",
            "U" => "UNIQUE",
            "R" => "FOREIGN KEY",
            "C" => "CHECK",
            other => other,
        }
        .to_string();
        let search_condition = cell_str(&row, 2).unwrap_or_default();
        let enabled = cell_str(&row, 3).map(|s| s.eq_ignore_ascii_case("ENABLED"));
        let valid = cell_str(&row, 4).map(|s| s.eq_ignore_ascii_case("VALIDATED"));
        let deferrable = cell_str(&row, 5).map(|s| s.eq_ignore_ascii_case("DEFERRABLE"));
        let initially_deferred = cell_str(&row, 6).map(|s| s.eq_ignore_ascii_case("DEFERRED"));
        let on_delete = cell_str(&row, 7);
        let col = cell_str(&row, 8);
        let ref_schema = cell_str(&row, 9);
        let ref_table = cell_str(&row, 10);
        let ref_col = cell_str(&row, 11);

        if let Some(existing) = out.iter_mut().find(|c| c.name == name) {
            if let Some(c) = col {
                existing.columns.push(c);
            }
            if let Some(rc) = ref_col {
                existing.ref_columns.push(rc);
            }
        } else {
            out.push(ConstraintInfo {
                name,
                constraint_type: mapped_type,
                definition: search_condition,
                columns: col.into_iter().collect(),
                ref_schema,
                ref_table,
                ref_columns: ref_col.into_iter().collect(),
                match_type: None,
                on_update: None,
                on_delete,
                deferrable,
                initially_deferred,
                enabled,
                valid,
                oracle_metadata: None,
            });
        }
    }
    Ok(out)
}

pub async fn list_triggers(client: &TiberoClient, schema: &str, table: &str) -> Result<Vec<TriggerInfo>, String> {
    let target_schema = if schema.trim().is_empty() { &client.default_schema } else { schema };
    let res = execute_query(client, &list_triggers_sql(target_schema, table)).await?;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|row| {
            let name = cell_str(&row, 0)?;
            let event = cell_str(&row, 1).unwrap_or_default();
            let timing = cell_str(&row, 2).unwrap_or_default();
            let enabled = cell_str(&row, 3).map(|s| s.eq_ignore_ascii_case("ENABLED"));
            let condition = cell_str(&row, 4);
            let statement = cell_str(&row, 5);
            Some(TriggerInfo {
                name,
                event,
                timing,
                level: None,
                condition,
                language: Some("PL/SQL".to_string()),
                enabled,
                valid: None,
                comment: None,
                created_at: None,
                statement,
                oracle_metadata: None,
            })
        })
        .collect())
}

pub async fn get_object_source(
    client: &TiberoClient,
    schema: &str,
    name: &str,
    object_type: &str,
) -> Result<String, String> {
    let target_schema = if schema.trim().is_empty() { &client.default_schema } else { schema };
    let res = execute_query(client, &object_source_sql(target_schema, name, object_type)).await?;
    let mut parts = Vec::new();
    for row in res.rows {
        if let Some(chunk) = cell_str(&row, 0) {
            parts.push(chunk);
        }
    }
    Ok(parts.join(""))
}

/// Runs every statement in one transaction on one physical connection and commits
/// only when all of them succeeded. Returns the total number of affected rows.
pub async fn execute_transaction(
    client: &TiberoClient,
    statements: &[String],
    timeout: Option<Duration>,
) -> Result<u64, String> {
    for statement in statements {
        refuse_write_when_read_only(client, statement)?;
    }
    let timeout = timeout.or(client.inner.query_timeout);
    let mut tx = begin_transaction(client).await?;
    let mut affected = 0u64;
    for (index, statement) in statements.iter().enumerate() {
        match tx.run(statement.trim().trim_end_matches(';'), 1, timeout, None).await {
            Ok(result) => affected += result.affected_rows,
            Err(error) => {
                let failure = format!("Statement {} failed: {error}", index + 1);
                return Err(match tx.rollback().await {
                    Ok(()) => format!("{failure}. The transaction was rolled back."),
                    Err(rollback) => format!("{failure}. Rollback was not confirmed: {rollback}"),
                });
            }
        }
    }
    tx.commit().await?;
    Ok(affected)
}

/// Estimated plan as text. `PLAN_TABLE` rows belong to the session that ran
/// `EXPLAIN PLAN`, so both steps share one transaction, which is then rolled back.
pub async fn explain_query(client: &TiberoClient, sql: &str, timeout: Option<Duration>) -> Result<String, String> {
    let statement_id = format!("THOPTERA_{}", uuid::Uuid::new_v4().simple());
    let statement_id = &statement_id[..28];
    let timeout = timeout.or(client.inner.query_timeout);
    let mut tx = begin_transaction(client).await?;
    tx.run(&explain_plan_sql(statement_id, sql.trim().trim_end_matches(';')), 1, timeout, None).await?;
    let plan = tx.run(&fetch_explain_plan_sql(statement_id), 10_000, timeout, None).await?;
    tx.rollback().await?;
    Ok(format_plan_rows(&plan.rows))
}
