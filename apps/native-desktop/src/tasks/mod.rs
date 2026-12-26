use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{App, Global};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

/// How long a cancelled operation may take to stop the server-side work itself.
const CANCEL_GRACE: Duration = Duration::from_secs(5);
/// Shown when that grace period expires. A write may have been applied, so this
/// deliberately does not claim that the operation was rolled back.
pub const CANCEL_UNCONFIRMED: &str =
    "Cancelled, but the server did not confirm it. If this was a write, check its outcome before running it again.";

/// Owns the multi-threaded Tokio runtime and concurrency budgets for all DBX operations.
///
/// GPUI's background executor does not run a Tokio reactor, so every `dbx-core` async call
/// executes inside `DbRuntime` and returns results back onto GPUI's foreground executor.
pub struct DbRuntime {
    runtime: tokio::runtime::Runtime,
    db_concurrency: Arc<Semaphore>,
}

impl Global for DbRuntime {}

impl DbRuntime {
    pub fn new() -> anyhow::Result<Self> {
        // The engine's crates enable two TLS providers, so rustls cannot choose one by itself and
        // panics on the first TLS connection. An error only means that one is already installed.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_stack_size(dbx_core::scheduled_backup::WORKER_STACK_SIZE)
            .thread_name("thoptera-db")
            .enable_all()
            .build()?;
        Ok(Self { runtime, db_concurrency: Arc::new(Semaphore::new(16)) })
    }

    pub fn handle(&self) -> tokio::runtime::Handle {
        self.runtime.handle().clone()
    }

    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        self.runtime.block_on(future)
    }

    /// Runs an async DBX operation on the Tokio runtime with bounded concurrency
    /// and a `CancellationToken`, returning a GPUI-awaitable future.
    pub fn run<T, E, F, Fut>(
        &self,
        cancel: CancellationToken,
        build: F,
    ) -> impl Future<Output = Result<T, E>> + use<T, E, F, Fut>
    where
        T: Send + 'static,
        E: From<String> + Send + 'static,
        F: FnOnce(CancellationToken) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, E>> + Send + 'static,
    {
        let handle = self.runtime.handle().clone();
        let semaphore = self.db_concurrency.clone();
        let (tx, rx) = futures::channel::oneshot::channel();

        handle.spawn(async move {
            let permit = match tokio::select! {
                _ = cancel.cancelled() => None,
                acquired = semaphore.acquire_owned() => acquired.ok(),
            } {
                Some(p) => p,
                None => {
                    let _ = tx.send(Err(E::from("Operation cancelled".to_string())));
                    return;
                }
            };

            // DBX operations cancel cooperatively: they observe the token and then
            // interrupt the statement on the server. Dropping the future immediately
            // would skip that and leave the query running, so it gets a bounded
            // grace period to finish its own cancellation first.
            let operation = build(cancel.clone());
            tokio::pin!(operation);
            let result = tokio::select! {
                biased;
                res = &mut operation => res,
                _ = cancel.cancelled() => {
                    match tokio::time::timeout(CANCEL_GRACE, &mut operation).await {
                        Ok(res) => res,
                        Err(_) => Err(E::from(CANCEL_UNCONFIRMED.to_string())),
                    }
                }
            };
            drop(permit);
            let _ = tx.send(result);
        });

        async move { rx.await.unwrap_or_else(|_| Err(E::from("Background task dropped before completion".to_string()))) }
    }
}

pub fn ensure_runtime(cx: &mut App) {
    if !cx.has_global::<DbRuntime>()
        && let Ok(rt) = DbRuntime::new()
    {
        cx.set_global(rt);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskKind {
    Connect,
    Query,
    Metadata,
    Transfer,
    Export,
    Backup,
    Driver,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskStatus {
    Running,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug)]
pub struct BackgroundTask {
    pub id: String,
    pub title: String,
    pub kind: TaskKind,
    pub connection_id: Option<String>,
    pub status: TaskStatus,
    pub progress: Option<f32>,
    pub detail: Option<String>,
    pub started_at: Instant,
    pub duration: Option<Duration>,
    pub cancel_token: CancellationToken,
}

/// Tracks active and recent background operations across the workspace.
#[derive(Default)]
pub struct TaskTracker {
    tasks: Vec<BackgroundTask>,
}

impl TaskTracker {
    pub fn start(
        &mut self,
        id: impl Into<String>,
        title: impl Into<String>,
        kind: TaskKind,
        connection_id: Option<String>,
    ) -> CancellationToken {
        let cancel_token = CancellationToken::new();
        self.tasks.insert(
            0,
            BackgroundTask {
                id: id.into(),
                title: title.into(),
                kind,
                connection_id,
                status: TaskStatus::Running,
                progress: None,
                detail: None,
                started_at: Instant::now(),
                duration: None,
                cancel_token: cancel_token.clone(),
            },
        );
        if self.tasks.len() > 100 {
            self.tasks.truncate(100);
        }
        cancel_token
    }

    pub fn finish(&mut self, id: &str, status: TaskStatus, detail: Option<String>) {
        if let Some(task) = self.tasks.iter_mut().find(|t| t.id == id) {
            // What the user cancelled stays cancelled, whatever the operation reports when it stops.
            if task.status != TaskStatus::Cancelled {
                task.status = status;
            }
            task.detail = detail;
            task.duration = Some(task.started_at.elapsed());
        }
    }

    pub fn cancel(&mut self, id: &str) {
        if let Some(task) = self.tasks.iter_mut().find(|t| t.id == id && t.status == TaskStatus::Running) {
            task.cancel_token.cancel();
            task.status = TaskStatus::Cancelled;
            task.duration = Some(task.started_at.elapsed());
        }
    }

    pub fn running_count(&self) -> usize {
        self.tasks.iter().filter(|t| t.status == TaskStatus::Running).count()
    }

    pub fn tasks(&self) -> &[BackgroundTask] {
        &self.tasks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn cancellation_lets_the_operation_stop_its_server_side_work() {
        let rt = DbRuntime::new().expect("runtime");
        let cleaned = Arc::new(AtomicBool::new(false));
        let cancel = CancellationToken::new();
        let flag = cleaned.clone();
        let fut = rt.run::<(), String, _, _>(cancel.clone(), move |token| async move {
            token.cancelled().await;
            tokio::time::sleep(Duration::from_millis(50)).await;
            flag.store(true, Ordering::SeqCst);
            Err("Query canceled".to_string())
        });
        rt.block_on(async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            cancel.cancel();
            assert_eq!(fut.await, Err("Query canceled".to_string()));
        });
        assert!(cleaned.load(Ordering::SeqCst), "the cancelled operation must run its own cleanup");
    }
}
