//! Runs statements through a driver process that has the vendor client library.
//!
//! The process is `thoptera-tibero-driver` (see [`crate::driver`]): the same Rust SDK behind
//! DBX's external-driver protocol. It is started over SSH on a computer for which the vendor
//! has a client, and it lives as long as the connection.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dbx_driver_agent::agent_driver::{
    AgentCallError, AgentLaunchSpec, AgentMethod, AgentRuntimeClient, AgentSessionDisposition,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::client::{Statement, Target};
use crate::execution::QUERY_CANCELED;
use crate::sql_catalog::{is_query_returning_rows, MUTATION_OUTCOME_UNKNOWN};
use crate::types::QueryResult;
use crate::TiberoStreamItem;

/// Program and arguments, separated by spaces, that start the driver when a connection names
/// no driver host. For drivers that run in a container or are started in another way.
pub const DRIVER_COMMAND_ENV: &str = "THOPTERA_TIBERO_DRIVER";
pub const DRIVER_PROGRAM: &str = "thoptera-tibero-driver";

/// Starting a process on another computer takes longer than connecting.
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// The driver ends a statement itself when its time is over. This is for a driver that hangs.
const ANSWER_GRACE: Duration = Duration::from_secs(15);
const MAX_SESSIONS: usize = 4;
const PAGE_ROWS: usize = 2_000;

/// How to start the driver for a connection, or `None` to use the client in this process.
pub(crate) fn launch(driver_host: Option<&str>) -> Result<Option<AgentLaunchSpec>, String> {
    if let Some(host) = driver_host.map(str::trim).filter(|host| !host.is_empty()) {
        // The host comes from a saved connection: it must never be read as an option of ssh.
        if host.starts_with('-') || host.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
            return Err("The Tibero driver host is not valid. Use a host, user@host or ssh://user@host:port.".into());
        }
        let options = ["-T", "-o", "BatchMode=yes", "-o", "ServerAliveInterval=15", "--", host, DRIVER_PROGRAM];
        return Ok(Some(AgentLaunchSpec::new("ssh").with_args(options)));
    }
    let command = std::env::var(DRIVER_COMMAND_ENV).unwrap_or_default();
    let mut words = command.split_whitespace().map(str::to_string);
    Ok(words.next().map(|program| AgentLaunchSpec::new(program).with_args(words)))
}

pub(crate) struct ExternalDriver {
    launch: AgentLaunchSpec,
    target: Value,
    answer_timeout: Duration,
    runtime: tokio::sync::Mutex<Option<Arc<AgentRuntimeClient>>>,
    idle: Mutex<Vec<(Arc<AgentRuntimeClient>, String)>>,
    sessions: Arc<Semaphore>,
}

impl Drop for ExternalDriver {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.get_mut() {
            runtime.kill();
        }
    }
}

impl ExternalDriver {
    pub(crate) async fn connect(launch: AgentLaunchSpec, target: &Target) -> Result<Arc<Self>, String> {
        let driver = Arc::new(Self {
            launch,
            target: serde_json::to_value(target).map_err(|error| error.to_string())?,
            answer_timeout: Duration::from_secs(target.connect_timeout_secs) + ANSWER_GRACE,
            runtime: tokio::sync::Mutex::new(None),
            idle: Mutex::new(Vec::new()),
            sessions: Arc::new(Semaphore::new(MAX_SESSIONS)),
        });
        // Wrong settings are reported now, not with the first statement.
        drop(driver.session().await?);
        Ok(driver)
    }

    /// The running driver process, or a new one when it was lost. Nothing is sent again.
    async fn runtime(&self) -> Result<Arc<AgentRuntimeClient>, String> {
        let mut current = self.runtime.lock().await;
        if let Some(runtime) = current.as_ref().filter(|runtime| !runtime.is_failed()) {
            return Ok(runtime.clone());
        }
        let deadline = Instant::now() + START_TIMEOUT;
        let runtime = AgentRuntimeClient::spawn_before(self.launch.clone(), env!("CARGO_PKG_VERSION"), deadline)
            .await
            .map_err(|error| format!("The external Tibero driver could not be started: {error}"))?;
        Ok(current.insert(runtime).clone())
    }

    /// A logical session. It runs one statement at a time; the driver shares its connections.
    async fn session(self: &Arc<Self>) -> Result<Session, String> {
        let permit = tokio::time::timeout(self.answer_timeout, self.sessions.clone().acquire_owned())
            .await
            .map_err(|_| "All connections of this Tibero connection are busy")?
            .map_err(|_| "The Tibero connection is closed")?;
        let idle = {
            let mut idle = self.idle.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            idle.retain(|(runtime, _)| !runtime.is_failed());
            idle.pop()
        };
        if let Some((runtime, id)) = idle {
            return Ok(Session { driver: self.clone(), runtime, id, reusable: true, _permit: permit });
        }
        let runtime = self.runtime().await?;
        let id = uuid::Uuid::new_v4().to_string();
        let mut session = Session { driver: self.clone(), runtime, id, reusable: false, _permit: permit };
        session
            .call::<Value>(AgentMethod::OpenSession, self.target.clone(), Some(self.answer_timeout), None, false)
            .await?;
        Ok(session)
    }

    pub(crate) async fn validate(self: &Arc<Self>) -> Result<(), String> {
        let mut session = self.session().await?;
        let timeout = Some(self.answer_timeout);
        session.call::<Value>(AgentMethod::ValidateSession, json!({}), timeout, None, false).await.map(drop)
    }

    pub(crate) async fn run(
        self: &Arc<Self>,
        statement: &Statement<'_>,
        cancel: Option<CancellationToken>,
    ) -> Result<QueryResult, String> {
        self.session().await?.run(statement, cancel).await
    }

    pub(crate) async fn stream(
        self: &Arc<Self>,
        sql: &str,
        timeout: Option<Duration>,
        cancel: CancellationToken,
        mut on_item: impl FnMut(TiberoStreamItem) -> Result<bool, String>,
    ) -> Result<(), String> {
        let mut session = self.session().await?;
        let answer_timeout = timeout.map(|timeout| timeout + ANSWER_GRACE);
        let params = json!({ "sql": sql, "pageSize": PAGE_ROWS, "timeoutSecs": seconds(timeout) });
        let mut method = AgentMethod::ExecuteQueryPage;
        let mut params = params;
        let mut header_sent = false;
        loop {
            let page: QueryResult = session.call(method, params, answer_timeout, Some(cancel.clone()), false).await?;
            if !header_sent {
                header_sent = true;
                let header = TiberoStreamItem::Columns { columns: page.columns, column_types: page.column_types };
                if !on_item(header)? {
                    session.reusable = !page.has_more;
                    return Ok(());
                }
            }
            for row in page.rows {
                if !on_item(TiberoStreamItem::Row(row))? {
                    session.reusable = !page.has_more;
                    return Ok(());
                }
            }
            match page.session_id.filter(|_| page.has_more) {
                Some(cursor) => {
                    method = AgentMethod::FetchQueryPage;
                    params = json!({ "sessionId": cursor, "pageSize": PAGE_ROWS });
                }
                None => return Ok(()),
            }
        }
    }

    pub(crate) async fn begin(self: &Arc<Self>) -> Result<Session, String> {
        let mut session = self.session().await?;
        let timeout = Some(self.answer_timeout);
        session.call::<Value>(AgentMethod::BeginManualTransaction, json!({}), timeout, None, false).await?;
        session.reusable = false;
        Ok(session)
    }

    pub(crate) async fn shut_down(&self) {
        self.sessions.close();
        if let Some(runtime) = self.runtime.lock().await.take() {
            let timeout = Some(Duration::from_secs(3));
            let _ = runtime.call_typed::<Value>(AgentMethod::Shutdown.as_str(), json!({}), timeout, None).await;
            runtime.kill_and_wait().await;
        }
    }
}

fn seconds(timeout: Option<Duration>) -> Option<u64> {
    timeout.map(|timeout| timeout.as_secs() + u64::from(timeout.subsec_nanos() > 0))
}

/// A logical session of the driver. It goes back to the idle ones when it is certain that
/// nothing runs in it any more; otherwise the driver is told to end it.
pub(crate) struct Session {
    driver: Arc<ExternalDriver>,
    runtime: Arc<AgentRuntimeClient>,
    id: String,
    reusable: bool,
    _permit: OwnedSemaphorePermit,
}

impl Drop for Session {
    fn drop(&mut self) {
        let (runtime, id) = (self.runtime.clone(), std::mem::take(&mut self.id));
        if runtime.is_failed() {
            return;
        }
        if self.reusable {
            self.driver.idle.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push((runtime, id));
        } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let params = json!({ "agentSessionId": id });
                let timeout = Some(Duration::from_secs(10));
                let _ = runtime.call_typed::<Value>(AgentMethod::CloseSession.as_str(), params, timeout, None).await;
            });
        }
    }
}

impl Session {
    async fn call<T: DeserializeOwned>(
        &mut self,
        method: AgentMethod,
        mut params: Value,
        timeout: Option<Duration>,
        cancel: Option<CancellationToken>,
        changes_data: bool,
    ) -> Result<T, String> {
        params["agentSessionId"] = json!(self.id);
        // Also when this call is abandoned: the statement may then still be running.
        let was_reusable = std::mem::replace(&mut self.reusable, false);
        let result = self.runtime.call_typed(method.as_str(), params, timeout, cancel).await;
        self.reusable = match &result {
            Ok(_) => true,
            Err(error) => was_reusable && error.session_disposition() == Some(AgentSessionDisposition::Keep),
        };
        result.map_err(|error| error_text(error, changes_data))
    }

    pub(crate) async fn run(
        &mut self,
        statement: &Statement<'_>,
        cancel: Option<CancellationToken>,
    ) -> Result<QueryResult, String> {
        let in_transaction = !self.reusable;
        let params = json!({
            "sql": statement.sql,
            "parameters": statement.params,
            "maxRows": statement.max_rows,
            "timeoutSecs": seconds(statement.timeout),
        });
        let timeout = statement.timeout.map(|timeout| timeout + ANSWER_GRACE);
        let changes_data = !is_query_returning_rows(statement.sql);
        let result = self.call(AgentMethod::ExecuteQuery, params, timeout, cancel, changes_data).await;
        self.reusable &= !in_transaction;
        result
    }

    pub(crate) async fn commit(mut self) -> Result<(), String> {
        let timeout = Some(self.driver.answer_timeout);
        self.call::<Value>(AgentMethod::CommitManualTransaction, json!({}), timeout, None, true).await.map(drop)
    }

    pub(crate) async fn rollback(mut self) -> Result<(), String> {
        let timeout = Some(self.driver.answer_timeout);
        self.call::<Value>(AgentMethod::RollbackManualTransaction, json!({}), timeout, None, false).await.map(drop)
    }
}

/// The driver words its errors like the client in this process does. What happened to a
/// change must be said here when the driver itself could not answer.
fn error_text(error: AgentCallError, changes_data: bool) -> String {
    let failure = match error {
        AgentCallError::Structured { message, .. } | AgentCallError::Legacy { message, .. } => return message,
        AgentCallError::Canceled { .. } if changes_data => return MUTATION_OUTCOME_UNKNOWN.to_string(),
        AgentCallError::Canceled { .. } => return QUERY_CANCELED.to_string(),
        AgentCallError::Timeout { .. } => "The external Tibero driver did not answer in time.".to_string(),
        AgentCallError::Transport { message } => {
            format!("The connection to the external Tibero driver was lost: {message}.")
        }
        AgentCallError::ContractViolation { message, .. } => {
            format!("The external Tibero driver gave an unexpected answer: {message}.")
        }
    };
    if changes_data {
        format!("{failure} The outcome of the statement is unknown; check before you repeat it.")
    } else {
        failure
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_driver_host_is_never_an_option_of_ssh() {
        for bad in ["-oProxyCommand=true", "host -v", "a\nb"] {
            assert!(launch(Some(bad)).is_err(), "{bad}");
        }
        assert!(launch(Some("ssh://me@driver.example:2222")).unwrap().is_some());
    }

    #[test]
    fn a_lost_change_is_reported_as_unknown() {
        let lost = || AgentCallError::Transport { message: "end of stream".to_string() };
        assert!(error_text(lost(), true).contains("outcome of the statement is unknown"));
        assert!(!error_text(lost(), false).contains("unknown"));
    }
}
