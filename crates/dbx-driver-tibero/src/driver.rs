//! The driver process: the native client behind DBX's external-driver protocol, version 2.
//!
//! Requests and answers are JSON-RPC, one per line, on standard input and output. It serves
//! the methods that [`crate::external`] uses; catalog queries are ordinary statements.
//! It ends when its input ends, so it never outlives the application or the SSH connection.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use tibero::RowStream;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::client::{
    begin_transaction, execute_query_with_options, open_native, test_connection, Target, TiberoClient,
    TiberoTransaction,
};
use crate::execution::QUERY_CANCELED;
use crate::native::{self, header, json_row, map_tibero_error};
use crate::sql_catalog::MUTATION_OUTCOME_UNKNOWN;
use crate::types::QueryResult;
use crate::TiberoParam;

/// A page ends at this size too, so that rows with large values do not add up.
const PAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_SESSIONS: usize = 256;

#[derive(Deserialize)]
struct Request {
    #[serde(default)]
    id: Value,
    method: String,
    #[serde(default)]
    params: Value,
}

struct Failure {
    category: &'static str,
    disposition: &'static str,
    stage: &'static str,
    message: String,
}

impl Failure {
    fn request(message: impl Into<String>) -> Self {
        Self { category: "protocol", disposition: "keep", stage: "request", message: message.into() }
    }

    fn connect(message: String) -> Self {
        Self { category: "connection", disposition: "quarantine", stage: "connect", message }
    }

    fn statement(stage: &'static str) -> impl Fn(String) -> Self {
        move |message| {
            let canceled = message == QUERY_CANCELED || message == MUTATION_OUTCOME_UNKNOWN;
            let (category, disposition) = if canceled { ("canceled", "quarantine") } else { ("sql", "keep") };
            Self { category, disposition, stage, message }
        }
    }

    fn into_json(self, session: Option<&str>) -> Value {
        let started = matches!(self.stage, "execute" | "fetch" | "close");
        let mut data = json!({
            "contractVersion": 1,
            "category": self.category,
            "retryable": false,
            "sessionDisposition": self.disposition,
            "stage": self.stage,
            "operationOutcome": if started { "unknown" } else { "not_started" },
        });
        if let Some(session) = session {
            data["agentSessionId"] = json!(session);
        }
        json!({ "code": -32000, "message": self.message, "data": data })
    }
}

type Answer = Result<Value, Failure>;

struct Session {
    client: Arc<TiberoClient>,
    cancel: Mutex<CancellationToken>,
    state: tokio::sync::Mutex<SessionState>,
}

#[derive(Default)]
struct SessionState {
    transaction: Option<TiberoTransaction>,
    cursors: HashMap<String, Cursor>,
}

struct Cursor {
    stream: RowStream<'static>,
    columns: Vec<String>,
    column_types: Vec<String>,
    rows_left: usize,
}

impl Session {
    /// Stops what runs now, but nothing that is asked for later.
    fn cancel(&self) {
        let mut cancel = self.cancel.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *cancel).cancel();
    }

    fn token(&self) -> CancellationToken {
        self.cancel.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }
}

/// Sessions with the same settings share one pool, which closes with the last of them.
type Pools = tokio::sync::Mutex<HashMap<String, Weak<TiberoClient>>>;

#[derive(Default)]
struct Driver {
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    pools: Pools,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueryParams {
    sql: String,
    #[serde(default)]
    parameters: Vec<TiberoParam>,
    max_rows: Option<usize>,
    timeout_secs: Option<u64>,
    page_size: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CursorParams {
    session_id: String,
    page_size: Option<usize>,
}

fn parse<T: DeserializeOwned>(params: Value) -> Result<T, Failure> {
    serde_json::from_value(params).map_err(|error| Failure::request(format!("Invalid parameters: {error}")))
}

fn to_json(result: QueryResult) -> Answer {
    serde_json::to_value(result).map_err(|error| Failure::request(error.to_string()))
}

impl Driver {
    fn sessions(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Session>>> {
        self.sessions.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    async fn open(&self, id: String, params: Value) -> Answer {
        if self.sessions().len() >= MAX_SESSIONS {
            return Err(Failure::connect("The Tibero driver has too many sessions".to_string()));
        }
        let key = {
            let mut settings = params.clone();
            settings.as_object_mut().map(|settings| settings.remove("agentSessionId"));
            settings.to_string()
        };
        let target: Target = parse(params)?;
        let client = {
            let mut pools = self.pools.lock().await;
            pools.retain(|_, pool| pool.strong_count() > 0);
            match pools.get(&key).and_then(Weak::upgrade) {
                Some(client) => client,
                None => {
                    let client = Arc::new(open_native(target).await.map_err(Failure::connect)?);
                    pools.insert(key, Arc::downgrade(&client));
                    client
                }
            }
        };
        let session = Session { client, cancel: Mutex::default(), state: tokio::sync::Mutex::default() };
        self.sessions().insert(id, Arc::new(session));
        Ok(json!({ "connected": true }))
    }

    async fn close(&self, id: &str) -> Answer {
        let session = self.sessions().remove(id);
        if let Some(session) = session {
            session.cancel();
            // The transaction and the cursors end here, before the answer.
            let state = std::mem::take(&mut *session.state.lock().await);
            drop(state.cursors);
            if let Some(mut transaction) = state.transaction {
                transaction.rollback().await.map_err(Failure::statement("close"))?;
            }
        }
        Ok(json!({ "closed": true }))
    }
}

async fn in_session(session: &Session, method: &str, params: Value, cancel: CancellationToken) -> Answer {
    // Statements of one session never overlap; those of different sessions may.
    let mut state = session.state.lock().await;
    match method {
        "validate_session" => {
            test_connection(&session.client)
                .await
                .map_err(|message| Failure { stage: "validate", ..Failure::connect(message) })?;
            Ok(json!({ "valid": true }))
        }
        "execute_query" => {
            let query: QueryParams = parse(params)?;
            let timeout = query.timeout_secs.map(Duration::from_secs);
            let result = match state.transaction.as_mut() {
                Some(_) if !query.parameters.is_empty() => {
                    return Err(Failure::request("Parameters are not supported in a manual transaction"));
                }
                Some(transaction) => {
                    transaction.run(&query.sql, query.max_rows.unwrap_or(usize::MAX), timeout, Some(cancel)).await
                }
                None => {
                    let (sql, parameters) = (&query.sql, &query.parameters);
                    let rows = query.max_rows;
                    execute_query_with_options(&session.client, sql, parameters, rows, timeout, Some(cancel)).await
                }
            };
            to_json(result.map_err(Failure::statement("execute"))?)
        }
        "execute_query_page" => {
            let query: QueryParams = parse(params)?;
            let pool = session.client.pool().ok_or_else(|| Failure::request("The driver has no client"))?;
            let start = native::start(pool.clone(), &query.sql, query.timeout_secs.map(Duration::from_secs));
            let opened = async {
                let mut stream = start.await?;
                let columns = stream.columns().await.map_err(map_tibero_error)?;
                let (columns, column_types) = header(&columns);
                Ok(Cursor { stream, columns, column_types, rows_left: query.max_rows.unwrap_or(usize::MAX) })
            };
            let cursor = tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(QUERY_CANCELED.to_string()),
                cursor = opened => cursor,
            };
            let cursor = cursor.map_err(Failure::statement("execute"))?;
            let id = uuid::Uuid::new_v4().to_string();
            next_page(&mut state, id, cursor, query.page_size, &cancel).await.map_err(Failure::statement("execute"))
        }
        "fetch_query_page" => {
            let page: CursorParams = parse(params)?;
            let cursor =
                state.cursors.remove(&page.session_id).ok_or_else(|| Failure::request("The result is closed"))?;
            let stage = Failure::statement("fetch");
            next_page(&mut state, page.session_id, cursor, page.page_size, &cancel).await.map_err(stage)
        }
        "close_query_session" => {
            let page: CursorParams = parse(params)?;
            Ok(json!({ "closed": state.cursors.remove(&page.session_id).is_some() }))
        }
        "begin_manual_transaction" => {
            if state.transaction.is_some() {
                return Err(Failure::request("A transaction is already open"));
            }
            state.transaction = Some(begin_transaction(&session.client).await.map_err(Failure::statement("execute"))?);
            Ok(json!({ "active": true }))
        }
        "commit_manual_transaction" | "rollback_manual_transaction" => {
            let mut transaction = state.transaction.take().ok_or_else(|| Failure::request("No transaction is open"))?;
            let ended =
                if method.starts_with("commit") { transaction.commit().await } else { transaction.rollback().await };
            ended.map_err(Failure::statement("execute"))?;
            Ok(json!({ "active": false }))
        }
        _ => Err(Failure::request(format!("Unknown method: {method}"))),
    }
}

/// Reads the next rows and keeps the cursor when there may be more.
async fn next_page(
    state: &mut SessionState,
    id: String,
    mut cursor: Cursor,
    page_size: Option<usize>,
    cancel: &CancellationToken,
) -> Result<Value, String> {
    let page_size = page_size.unwrap_or(1_000).max(1);
    let (mut rows, mut bytes, mut ended) = (Vec::new(), 0, cursor.rows_left == 0);
    while !ended && rows.len() < page_size && bytes < PAGE_BYTES {
        let row = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(QUERY_CANCELED.to_string()),
            row = cursor.stream.next() => row,
        };
        let Some(row) = row else {
            ended = true;
            break;
        };
        let row = json_row(row.map_err(map_tibero_error)?)?;
        bytes += row.iter().filter_map(Value::as_str).map(str::len).sum::<usize>();
        rows.push(row);
        cursor.rows_left -= 1;
        ended = cursor.rows_left == 0;
    }
    let mut result = native::affected_result(0, std::time::Instant::now());
    result.columns = cursor.columns.clone();
    result.column_types = cursor.column_types.clone();
    result.rows = rows;
    result.has_more = !ended;
    if !ended {
        result.session_id = Some(id.clone());
        state.cursors.insert(id, cursor);
    }
    serde_json::to_value(result).map_err(|error| error.to_string())
}

async fn answer(driver: &Driver, method: &str, params: Value, session: Option<String>, begun: Option<Begun>) -> Answer {
    match (method, session, begun) {
        ("handshake", ..) => Ok(json!({
            "protocolVersion": 2,
            "agentProtocolVersion": 2,
            "capabilities": ["multi_session", "structured_error_v1", "transaction"],
        })),
        ("open_session", Some(id), _) => driver.open(id, params).await,
        ("close_session", Some(id), _) => driver.close(&id).await,
        ("cancel_session", Some(_), begun) => {
            // Done at once in `serve`; here it is only answered.
            Ok(json!({ "canceled": begun.is_some() }))
        }
        (_, Some(_), Some((session, cancel))) => in_session(&session, method, params, cancel).await,
        (_, Some(_), None) => Err(Failure::request(format!("Unknown session for {method}"))),
        _ => Err(Failure::request(format!("Unknown method: {method}"))),
    }
}

/// The session of a request and the token that was valid when the request arrived.
type Begun = (Arc<Session>, CancellationToken);

/// Serves requests until the input ends or `shutdown` is asked for.
pub async fn serve(input: impl AsyncBufRead + Unpin, mut output: impl AsyncWrite + Unpin + Send + 'static) {
    let (answers, mut outgoing) = mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        while let Some(message) = outgoing.recv().await {
            let line = format!("{message}\n");
            if output.write_all(line.as_bytes()).await.is_err() || output.flush().await.is_err() {
                return;
            }
        }
    });
    let _ = answers.send(json!({ "ready": true }));
    let driver = Arc::new(Driver::default());
    let mut lines = input.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        let request: Request = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(_) => {
                let error = Failure::request("The request is not valid JSON-RPC").into_json(None);
                let _ = answers.send(json!({ "jsonrpc": "2.0", "id": null, "error": error }));
                continue;
            }
        };
        let Request { id, method, params } = request;
        if method == "shutdown" {
            let _ = answers.send(json!({ "jsonrpc": "2.0", "id": id, "result": { "shutdown": true } }));
            break;
        }
        let session_id = params.get("agentSessionId").and_then(Value::as_str).map(str::to_string);
        let session = session_id.as_ref().and_then(|id| driver.sessions().get(id).cloned());
        let begun = session.map(|session| {
            let token = session.token();
            (session, token)
        });
        // In the order of arrival, so that a cancellation never meets a later statement.
        if let (Some((session, _)), "cancel_session") = (&begun, method.as_str()) {
            session.cancel();
        }
        let (driver, answers) = (driver.clone(), answers.clone());
        tokio::spawn(async move {
            let result = answer(&driver, &method, params, session_id.clone(), begun).await;
            let _ = answers.send(match result {
                Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                Err(failure) => {
                    json!({ "jsonrpc": "2.0", "id": id, "error": failure.into_json(session_id.as_deref()) })
                }
            });
        });
    }
    // Open transactions are rolled back and running statements stopped before the process ends.
    let ids: Vec<_> = driver.sessions().keys().cloned().collect();
    let closing = futures_util::future::join_all(ids.iter().map(|id| driver.close(id)));
    let _ = tokio::time::timeout(Duration::from_secs(5), closing).await;
    drop(answers);
    let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    async fn talk(lines: &[Value]) -> Vec<Value> {
        let input = lines.iter().map(|line| format!("{line}\n")).collect::<String>();
        let (output, reader) = tokio::io::duplex(1 << 20);
        serve(BufReader::new(std::io::Cursor::new(input)), output).await;
        let mut reader = BufReader::new(reader).lines();
        let mut answers = Vec::new();
        while let Some(line) = reader.next_line().await.unwrap() {
            answers.push(serde_json::from_str(&line).unwrap());
        }
        answers
    }

    #[tokio::test]
    async fn greets_and_answers_every_request() {
        let answers = talk(&[
            json!({ "id": 1, "method": "handshake", "params": {} }),
            json!({ "id": 2, "method": "execute_query", "params": { "agentSessionId": "s", "sql": "SELECT 1" } }),
            json!({ "id": 3, "method": "open_session", "params": { "agentSessionId": "s" } }),
            json!({ "id": 4, "method": "close_session", "params": { "agentSessionId": "s" } }),
            json!({ "id": 5, "method": "nonsense" }),
            json!("not a request"),
            json!({ "id": 6, "method": "shutdown" }),
        ])
        .await;
        assert_eq!(answers[0], json!({ "ready": true }));
        assert_eq!(answers.len(), 8);
        let by_id = |id: u64| answers.iter().find(|answer| answer["id"] == id).unwrap();
        assert_eq!(by_id(1)["result"]["protocolVersion"], 2);
        for id in [2, 3] {
            assert_eq!(by_id(id)["error"]["data"]["agentSessionId"], "s", "{id}");
            assert_eq!(by_id(id)["error"]["data"]["operationOutcome"], "not_started", "{id}");
        }
        assert_eq!(by_id(4)["result"]["closed"], true);
        assert!(by_id(5)["error"]["message"].as_str().unwrap().starts_with("Unknown method"));
        assert_eq!(by_id(6)["result"]["shutdown"], true);
    }
}
