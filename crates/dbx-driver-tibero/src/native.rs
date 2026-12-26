//! Runs statements with the vendor client library in this process.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tibero::{
    query, Blob, Clob, Column, ConnectOptions, Decimal, Error as TiberoError, Executor, Limits, Pool, PoolOptions,
    Query, Row, RowStream, Value as TiberoValue,
};
use tokio_util::sync::CancellationToken;

use crate::client::{Statement, Target};
use crate::execution::QUERY_CANCELED;
use crate::runtime::EXTERNAL_DRIVER_GUIDANCE;
use crate::sql_catalog::{format_outcome_safe_error, is_query_returning_rows, MUTATION_OUTCOME_UNKNOWN};
use crate::types::{QueryMessage, QueryResult};
use crate::{TiberoParam, TiberoStreamItem};

/// Most memory that a result shown in a grid may take. More than that ends in an error,
/// never in a result that looks complete. Exports read row by row and have no limit.
const MAX_GRID_BYTES: usize = 256 * 1024 * 1024;

fn grid_limits() -> Limits {
    Limits { bytes: MAX_GRID_BYTES, large_bytes: MAX_GRID_BYTES, ..Limits::unlimited() }
}

/// The SDK gives numbers and dates as exact text, which is how grids and exports want them.
pub(crate) fn json_row(row: Row) -> Result<Vec<serde_json::Value>, String> {
    row.into_values()
        .into_iter()
        .map(|value| match value {
            TiberoValue::Null(_) => Ok(serde_json::Value::Null),
            TiberoValue::Text(text) => Ok(serde_json::Value::String(text)),
            TiberoValue::Binary(bytes) => Ok(serde_json::Value::String(format!("0x{}", hex::encode(bytes)))),
            other => Err(format!("Tibero returned an unexpected kind of value: {other:?}")),
        })
        .collect()
}

pub(crate) fn header(columns: &[Column]) -> (Vec<String>, Vec<String>) {
    columns.iter().map(|column| (column.name.clone(), column.type_name.clone().unwrap_or_default())).unzip()
}

pub(crate) fn map_tibero_error(err: TiberoError) -> String {
    let mut text = format_outcome_safe_error(err.to_string());
    if let Some(message) = err.message().map(str::trim).filter(|message| !message.is_empty()) {
        text = format!("{text}: {message}");
    }
    if matches!(err, TiberoError::Client(_)) {
        text = format!("{text}. {EXTERNAL_DRIVER_GUIDANCE}");
    }
    text
}

fn bind_param(q: Query, param: &TiberoParam) -> Result<Query, String> {
    match param {
        TiberoParam::Null => Ok(q.bind(None::<String>)),
        TiberoParam::Text(s) => Ok(q.bind(s.as_str())),
        TiberoParam::Clob(s) => Ok(q.bind(Clob(s.clone()))),
        TiberoParam::Integer(v) => Ok(q.bind(*v)),
        TiberoParam::Float(v) => Ok(q.bind(*v)),
        TiberoParam::Decimal(s) => {
            let dec = Decimal::parse(s).map_err(map_tibero_error)?;
            Ok(q.bind(dec))
        }
        TiberoParam::Binary(bytes) => Ok(q.bind(Blob(bytes.clone()))),
    }
}

fn build_query(sql: &str, params: &[TiberoParam], timeout: Option<Duration>, limits: Limits) -> Result<Query, String> {
    let q = params.iter().try_fold(query(sql).limits(limits), bind_param)?;
    Ok(match timeout {
        Some(timeout) => q.timeout(timeout),
        None => q.no_timeout(),
    })
}

pub(crate) async fn open(target: Target) -> Result<Pool, String> {
    let mut options =
        ConnectOptions::definition(target.definition, target.username, target.password).map_err(map_tibero_error)?;
    if let Some(directory) = target.native_lib_dir {
        options = options.client_directory(PathBuf::from(directory));
    }
    let connect_timeout = Duration::from_secs(target.connect_timeout_secs);
    let pool_options = PoolOptions {
        max_connections: 4,
        queue_capacity: 64,
        acquire_timeout: connect_timeout,
        connect_timeout,
        operation_timeout: connect_timeout.max(Duration::from_secs(8)),
        ..PoolOptions::default()
    };
    Pool::connect(options, pool_options).await.map_err(map_tibero_error)
}

/// Runs one statement and reads at most its row limit.
pub(crate) async fn run<'a>(
    executor: impl Executor<'a>,
    statement: &Statement<'_>,
    cancel: Option<&CancellationToken>,
) -> Result<QueryResult, String> {
    let start = Instant::now();
    let never = CancellationToken::new();
    let cancel = cancel.unwrap_or(&never);
    let query = build_query(statement.sql, statement.params, statement.timeout, grid_limits())?;
    if is_query_returning_rows(statement.sql) {
        let stream = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(QUERY_CANCELED.to_string()),
            stream = query.fetch(executor) => stream.map_err(map_tibero_error)?,
        };
        collect_rows(stream, statement.max_rows.max(1), cancel, start).await
    } else {
        let execution = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(MUTATION_OUTCOME_UNKNOWN.to_string()),
            execution = query.execute(executor) => execution.map_err(map_tibero_error)?,
        };
        Ok(execution_result(execution, start))
    }
}

/// Starts a query whose rows are read later, without any limit on their number.
pub(crate) async fn start(pool: Pool, sql: &str, timeout: Option<Duration>) -> Result<RowStream<'static>, String> {
    build_query(sql, &[], timeout, Limits::unlimited())?.fetch(pool).await.map_err(map_tibero_error)
}

/// Passes on the columns, also of an empty result, and then the rows until `on_item` wants no more.
pub(crate) async fn read_stream(
    mut stream: RowStream<'_>,
    cancel: &CancellationToken,
    mut on_item: impl FnMut(TiberoStreamItem) -> Result<bool, String>,
) -> Result<(), String> {
    // Dropping the stream stops the statement on the server.
    let columns = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(QUERY_CANCELED.to_string()),
        columns = stream.columns() => columns.map_err(map_tibero_error)?,
    };
    if !on_item({
        let (columns, column_types) = header(&columns);
        TiberoStreamItem::Columns { columns, column_types }
    })? {
        return Ok(());
    }
    loop {
        let batch = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(QUERY_CANCELED.to_string()),
            batch = stream.next_batch() => batch.map_err(map_tibero_error)?,
        };
        let Some(batch) = batch else { return Ok(()) };
        for row in batch {
            if !on_item(TiberoStreamItem::Row(json_row(row)?))? {
                return Ok(());
            }
        }
    }
}

/// Reads at most `limit` rows and marks the result when there were more.
async fn collect_rows(
    stream: RowStream<'_>,
    limit: usize,
    cancel: &CancellationToken,
    start: Instant,
) -> Result<QueryResult, String> {
    let mut result = affected_result(0, start);
    read_stream(stream, cancel, |item| {
        match item {
            TiberoStreamItem::Columns { columns, column_types } => {
                (result.columns, result.column_types) = (columns, column_types);
            }
            TiberoStreamItem::Row(_) if result.rows.len() >= limit => {
                (result.truncated, result.has_more) = (true, true);
                return Ok(false);
            }
            TiberoStreamItem::Row(row) => result.rows.push(row),
        }
        Ok(true)
    })
    .await?;
    result.execution_time_ms = start.elapsed().as_millis();
    Ok(result)
}

fn execution_result(execution: tibero::Execution, start: Instant) -> QueryResult {
    let mut result = affected_result(execution.rows_affected.unwrap_or(0), start);
    result.messages.extend(execution.warning.map(|warning| QueryMessage {
        severity: "WARNING".to_string(),
        message: warning.message().map_or_else(|| warning.to_string(), str::to_string),
        code: warning.native_code().map(|code| code.to_string()),
        detail: None,
        hint: None,
    }));
    result
}

pub(crate) fn affected_result(affected_rows: u64, start: Instant) -> QueryResult {
    QueryResult {
        deferred_large_value_cells: Vec::new(),
        columns: Vec::new(),
        column_types: Vec::new(),
        column_sortables: Vec::new(),
        spatial_columns: Vec::new(),
        spatial_values: Vec::new(),
        rows: Vec::new(),
        raw_key_cells: Vec::new(),
        affected_rows,
        execution_time_ms: start.elapsed().as_millis(),
        server_execute_time_us: None,
        query_timings_ms: None,
        truncated: false,
        session_id: None,
        has_more: false,
        elasticsearch_raw_body: None,
        messages: Vec::new(),
    }
}
