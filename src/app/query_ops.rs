use std::sync::Arc;

use dbx_core::connection::AppState;
use dbx_core::db;
use dbx_core::history::HistoryEntry;
use dbx_core::models::connection::DatabaseType;
use dbx_core::query::plugin_plan::{
    PLUGIN_PLAN_MODE_ESTIMATED, PluginPlanRequest, PluginPlanResult, explain_estimated_plan,
};
use dbx_core::query::{
    ExecuteMultiResult, ManualTransactionExecutionOptions, QueryExecutionError, QueryExecutionOptions,
};
use dbx_core::saved_sql::{SavedSqlFile, SavedSqlLibrary};
use dbx_drivers::bound::BoundValue;
use dbx_sql::data_grid_sql::{DataGridCountSqlOptions, DataGridSavePreparation, build_data_grid_count_sql};
use dbx_sql::sql_dialect::{TableDataSelectSqlOptions, build_table_data_select_sql, quote_table_identifier};
use tokio_util::sync::CancellationToken;

/// DBX ends the errors of statements with advice about a setting that only its own app has.
pub(super) fn without_dbx_advice(error: String) -> String {
    let advice =
        "SQL text omitted from user-facing error; enable debug SQL diagnostics to inspect the original statement.";
    error.replace(advice, "").trim_end().to_owned()
}

pub async fn execute_sql(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: Option<String>,
    sql: String,
    max_rows: Option<usize>,
    cancel: CancellationToken,
) -> Result<db::QueryResult, String> {
    let options = QueryExecutionOptions { max_rows, ..Default::default() };
    dbx_core::query::execute_sql_statement_with_options(
        &state,
        &connection_id,
        &database,
        &sql,
        schema.as_deref(),
        Some(cancel),
        options,
    )
    .await
    .map_err(without_dbx_advice)
}

/// Runs one statement whose values its driver binds. They stand beside the text and never in it.
pub async fn execute_bound_sql(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: Option<String>,
    (sql, values): (String, Vec<BoundValue>),
    max_rows: Option<usize>,
    cancel: CancellationToken,
) -> Result<Vec<ExecuteMultiResult>, String> {
    let options = QueryExecutionOptions { max_rows, ..Default::default() };
    let schema = schema.as_deref();
    let run = dbx_core::query::execute_sql_statement_with_bound_values(
        &state,
        &connection_id,
        &database,
        &sql,
        values,
        schema,
        Some(cancel),
        options,
    );
    Ok(vec![Box::pin(run).await.map_err(without_dbx_advice)?])
}

pub async fn execute_multi_sql(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: Option<String>,
    sql: String,
    max_rows: Option<usize>,
    cancel: CancellationToken,
) -> Result<Vec<ExecuteMultiResult>, String> {
    let options = QueryExecutionOptions { max_rows, ..Default::default() };
    Box::pin(dbx_core::query::execute_multi_core_with_options_for_client_and_progress_typed(
        &state,
        &connection_id,
        &database,
        &sql,
        schema.as_deref(),
        Some(cancel),
        options,
        None,
    ))
    .await
    .map_err(|error| without_dbx_advice(QueryExecutionError::into_legacy_string(error)))
}

/// The first statement of a batch that failed: its position and the server's message.
///
/// DBX returns such a failure among the results, so `Ok` alone does not mean that every
/// statement ran.
pub fn failed_statement(results: &[ExecuteMultiResult]) -> Option<(usize, String)> {
    let at = results.iter().position(|r| r.execution_error)?;
    let message = results[at].result.rows.first().and_then(|row| row.first()).and_then(|v| v.as_str());
    Some((at, without_dbx_advice(message.unwrap_or("The statement failed.").to_string())))
}

/// What DBX did to a transaction the script left open. Those changes are lost, so it must be said.
pub fn rolled_back_notice(results: &[ExecuteMultiResult]) -> Option<&'static str> {
    if results.iter().any(|r| r.auto_commit_explicit_transaction_rolled_back) {
        return Some("The transaction this script opened was not committed, so it was rolled back.");
    }
    results
        .iter()
        .any(|r| r.auto_commit_session_autocommit_rolled_back)
        .then_some("This session has autocommit off, and the uncommitted changes were rolled back.")
}

/// Acquires an *estimated* plan through DBX's dialect-aware plan service.
///
/// The statement itself is never executed. Dialects DBX has no plan strategy for
/// report that explicitly instead of receiving a guessed `EXPLAIN` statement.
pub async fn explain_sql(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: Option<String>,
    sql: String,
    cancel: CancellationToken,
) -> Result<db::QueryResult, String> {
    let started = std::time::Instant::now();
    // The plan service requires an open pool; an idle-disconnected tab reopens it here.
    state.get_or_create_pool(&connection_id, Some(&database).filter(|d| !d.is_empty()).map(String::as_str)).await?;
    let request = PluginPlanRequest {
        connection_id,
        database: Some(database).filter(|d| !d.is_empty()),
        schema,
        sql: sql.trim().trim_end_matches(';').to_string(),
        mode: PLUGIN_PLAN_MODE_ESTIMATED.to_string(),
        timeout_ms: None,
    };
    let plan = tokio::select! {
        _ = cancel.cancelled() => return Err("Operation cancelled".to_string()),
        plan = explain_estimated_plan(&state, request) => plan?,
    };
    Ok(plan_to_query_result(plan, started.elapsed().as_millis()))
}

/// The statement that runs `sql` and returns its plan with what was measured. Only for what reads.
pub fn measuring_sql(sql: &str, db_type: DatabaseType, mariadb: bool) -> Result<String, String> {
    use dbx_core::query_execution_sql::{ExplainSqlOptions, build_explain_sql};
    let options =
        ExplainSqlOptions { database_type: Some(db_type), format: None, analyze: Some(true), sql: sql.to_string() };
    let built = build_explain_sql(options);
    match (db_type, built.sql) {
        (DatabaseType::Postgres, Some(sql)) => Ok(sql),
        // The engine knows what is safe here, and builds only the estimate.
        (DatabaseType::Mysql, Some(_)) => {
            let sql = sql.trim().trim_end_matches(';').trim_end();
            Ok(if mariadb { format!("ANALYZE FORMAT=JSON {sql}") } else { format!("EXPLAIN ANALYZE {sql}") })
        }
        (DatabaseType::Postgres | DatabaseType::Mysql, None) => {
            Err("Only one statement that reads can be measured: it runs.".into())
        }
        _ => Err("Measured plans are available for PostgreSQL, MySQL and MariaDB.".into()),
    }
}

/// Presents a DBX plan as a result table: structured rows keep their columns,
/// documents and text plans become one line per row.
fn plan_to_query_result(plan: PluginPlanResult, execution_time_ms: u128) -> db::QueryResult {
    use serde_json::Value;
    let mut result = db::QueryResult { execution_time_ms, truncated: plan.truncated, ..empty_query_result() };
    let structured = plan
        .raw_plan
        .as_array()
        .filter(|rows| {
            !rows.is_empty()
                && rows.iter().all(|row| {
                    row.as_object()
                        .is_some_and(|o| !o.is_empty() && o.values().all(|v| !v.is_object() && !v.is_array()))
                })
        })
        .cloned();
    if let Some(rows) = structured {
        for row in rows.iter().filter_map(Value::as_object) {
            for key in row.keys() {
                if !result.columns.contains(key) {
                    result.columns.push(key.clone());
                }
            }
        }
        result.rows = rows
            .iter()
            .filter_map(Value::as_object)
            .map(|row| result.columns.iter().map(|c| row.get(c).cloned().unwrap_or(Value::Null)).collect())
            .collect();
    } else {
        let text = match plan.raw_plan {
            Value::String(text) => text,
            other => serde_json::to_string_pretty(&other).unwrap_or_else(|_| other.to_string()),
        };
        result.columns = vec!["QUERY PLAN".to_string()];
        result.rows = text.lines().map(|line| vec![Value::String(line.to_string())]).collect();
    }
    result
}

pub fn empty_query_result() -> db::QueryResult {
    db::QueryResult {
        deferred_large_value_cells: Vec::new(),
        columns: Vec::new(),
        column_types: Vec::new(),
        column_sortables: Vec::new(),
        spatial_columns: Vec::new(),
        spatial_values: Vec::new(),
        rows: Vec::new(),
        raw_key_cells: Vec::new(),
        raw_blob_cells: None,
        affected_rows: 0,
        execution_time_ms: 0,
        server_execute_time_us: None,
        query_timings_ms: None,
        truncated: false,
        session_id: None,
        has_more: false,
        elasticsearch_raw_body: None,
        messages: Vec::new(),
    }
}

pub async fn close_session(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    session_id: String,
) -> Result<bool, String> {
    dbx_core::query::close_query_session(&state, &connection_id, &database, &session_id, None, None).await
}

pub async fn begin_manual_tx(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: Option<String>,
) -> Result<String, String> {
    dbx_core::query::begin_manual_transaction(&state, &connection_id, &database, schema.as_deref(), None).await
}

pub async fn execute_in_manual_tx(
    state: Arc<AppState>,
    txn_session_id: String,
    database: String,
    schema: Option<String>,
    sql: String,
) -> Result<Vec<ExecuteMultiResult>, String> {
    Box::pin(dbx_core::query::execute_in_manual_transaction_with_options(
        &state,
        &txn_session_id,
        &sql,
        &database,
        schema.as_deref(),
        ManualTransactionExecutionOptions::default(),
    ))
    .await
    .map_err(without_dbx_advice)
}

pub async fn commit_manual_tx(state: Arc<AppState>, txn_session_id: String) -> Result<db::QueryResult, String> {
    dbx_core::query::commit_manual_transaction(&state, &txn_session_id).await
}

pub async fn rollback_manual_tx(state: Arc<AppState>, txn_session_id: String) -> Result<db::QueryResult, String> {
    dbx_core::query::rollback_manual_transaction(&state, &txn_session_id).await
}

pub async fn keep_manual_tx_alive(state: Arc<AppState>, txn_session_id: String) -> Result<(), String> {
    dbx_core::query::keep_manual_transaction_alive(&state, &txn_session_id).await.map(|_| ())
}

pub async fn unlock_connection_writes(
    state: Arc<AppState>,
    connection_id: String,
    duration_secs: u64,
) -> Result<serde_json::Value, String> {
    dbx_core::query::unlock_connection_writes_core(&state, &connection_id, duration_secs)
        .await
        .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string()))
}

/// One bounded page of a table, addressed the way DBX addresses it.
#[derive(Clone, Debug, Default)]
pub struct TablePageQuery {
    pub db_type: Option<DatabaseType>,
    pub driver_profile: Option<String>,
    pub database: String,
    pub schema: String,
    pub table: String,
    pub where_clause: Option<String>,
    pub order_by: Option<(String, bool)>,
    /// Used as the ordering when the user chose none, so that consecutive pages
    /// neither repeat nor skip rows.
    pub primary_keys: Vec<String>,
    pub limit: usize,
    pub offset: usize,
}

pub async fn fetch_table_page(
    state: Arc<AppState>,
    connection_id: String,
    page: TablePageQuery,
    cancel: CancellationToken,
) -> Result<db::QueryResult, String> {
    let sql = build_table_page_sql(&page);
    let schema = Some(page.schema).filter(|s| !s.trim().is_empty());
    execute_sql(state, connection_id, page.database, schema, sql, Some(page.limit), cancel).await
}

pub async fn count_table_rows(
    state: Arc<AppState>,
    connection_id: String,
    query: TablePageQuery,
    cancel: CancellationToken,
) -> Result<u64, String> {
    let schema = Some(query.schema).filter(|s| !s.trim().is_empty());
    let sql = build_data_grid_count_sql(DataGridCountSqlOptions {
        database_type: query.db_type,
        identifier_quote: None,
        catalog: None,
        database: None,
        schema: schema.clone(),
        table_name: query.table,
        where_input: query.where_clause,
        count_hint: None,
    });
    let counted = execute_sql(state, connection_id, query.database, schema, sql, None, cancel).await?;
    let cell = counted.rows.first().and_then(|row| row.first());
    cell.and_then(count_value).ok_or_else(|| "The database did not return a row count.".into())
}

/// Delegates to DBX's dialect-aware builder, which owns identifier quoting and
/// pagination syntax for every provider (ROWNUM, TOP, FETCH FIRST, SKIP/FIRST, ...).
pub fn build_table_page_sql(page: &TablePageQuery) -> String {
    let order_by = match &page.order_by {
        Some((column, ascending)) => {
            let mut terms =
                vec![format!("{} {}", quote_ident_opt(page.db_type, column), if *ascending { "ASC" } else { "DESC" })];
            // A non-unique sort column alone does not define page boundaries.
            terms.extend(page.primary_keys.iter().filter(|k| *k != column).map(|k| quote_ident_opt(page.db_type, k)));
            Some(terms.join(", "))
        }
        None if !page.primary_keys.is_empty() => {
            Some(page.primary_keys.iter().map(|k| quote_ident_opt(page.db_type, k)).collect::<Vec<_>>().join(", "))
        }
        None => None,
    };
    build_table_data_select_sql(TableDataSelectSqlOptions {
        database_type: page.db_type,
        driver_profile: page.driver_profile.clone(),
        schema: Some(page.schema.clone()).filter(|s| !s.trim().is_empty()),
        database: Some(page.database.clone()).filter(|s| !s.trim().is_empty()),
        table_name: page.table.clone(),
        primary_keys: page.primary_keys.clone(),
        order_by,
        limit: Some(page.limit),
        offset: Some(page.offset),
        where_input: page.where_clause.clone().filter(|s| !s.trim().is_empty()),
        ..Default::default()
    })
}

fn quote_ident_opt(db_type: Option<DatabaseType>, ident: &str) -> String {
    quote_table_identifier(db_type, ident)
}

pub fn quote_ident(db_type: DatabaseType, ident: &str) -> String {
    quote_table_identifier(Some(db_type), ident)
}

/// Runs a prepared data-grid save: DBX's validation result, then its row-count
/// guards, then every statement inside one transaction.
///
/// Returns the number of affected rows reported by the driver.
pub async fn apply_grid_save(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    save: DataGridSavePreparation,
) -> Result<u64, String> {
    if let Some(error) = save.validation_error {
        return Err(error);
    }
    if save.statements.is_empty() {
        return Ok(0);
    }
    if !save.bound_statements.is_empty() {
        return Err("This change writes binary LOB values that need bound parameters, which the data grid does not \
                    support yet. Nothing was changed."
            .to_string());
    }
    let schema = save.execution_schema.clone();
    for guard in &save.keyless_guards {
        let counted = execute_sql(
            state.clone(),
            connection_id.clone(),
            database.clone(),
            schema.clone(),
            guard.sql.clone(),
            Some(1),
            CancellationToken::new(),
        )
        .await?;
        let matched = counted.rows.first().and_then(|row| row.first()).and_then(count_value).ok_or_else(|| {
            "Could not verify that the change addresses exactly one row, so nothing was changed.".to_string()
        })?;
        if matched > u64::from(guard.max_matched_rows) {
            return Err(guard.message.clone());
        }
        if matched < u64::from(guard.min_matched_rows) {
            return Err(guard.min_message.clone().unwrap_or_else(|| guard.message.clone()));
        }
    }
    dbx_core::query::execute_statements_in_transaction(
        &state,
        &connection_id,
        &database,
        &save.statements,
        schema.as_deref(),
        None,
    )
    .await
    .map(|result| result.affected_rows)
    .map_err(without_dbx_advice)
}

fn count_value(value: &serde_json::Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
}

pub async fn apply_dml_statements(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    statements: Vec<String>,
) -> Result<Vec<db::QueryResult>, String> {
    if statements.is_empty() {
        return Ok(Vec::new());
    }
    let pool_key = state.get_or_create_pool(&connection_id, Some(&database)).await?;
    for stmt in &statements {
        dbx_core::query::check_read_only_for_connection(&state, &pool_key, stmt).await?;
    }
    let res =
        dbx_core::query::execute_statements_in_transaction(&state, &connection_id, &database, &statements, None, None)
            .await
            .map_err(without_dbx_advice)?;
    Ok(vec![res])
}

// History lives in `dbx.db`. A `query_history.json` in the profile would count as data that
// was never migrated, and DBX runs no backup while a migration is pending.

pub async fn load_query_history(state: Arc<AppState>, limit: usize) -> Result<Vec<HistoryEntry>, String> {
    state.storage.load_history_entries(limit, 0, None).await
}

pub async fn append_query_history(state: &AppState, entry: HistoryEntry) -> Result<(), String> {
    state.storage.save_history_entry(&entry).await
}

pub async fn delete_query_history(state: Arc<AppState>, id: String) -> Result<(), String> {
    state.storage.delete_history_entry(&id).await
}

/// Clears the queries typed here; what AI tools ran stays on record.
pub async fn clear_query_history(state: Arc<AppState>) -> Result<(), String> {
    state.storage.clear_history_by_source("sql").await
}

pub async fn load_saved_sql(state: Arc<AppState>) -> Result<SavedSqlLibrary, String> {
    state.storage.load_saved_sql_library().await
}

pub async fn save_saved_sql(state: Arc<AppState>, file: SavedSqlFile) -> Result<(), String> {
    state.storage.save_saved_sql_file(&file).await
}

pub async fn delete_saved_sql(state: Arc<AppState>, id: String) -> Result<(), String> {
    state.storage.delete_saved_sql_file(&id).await
}
