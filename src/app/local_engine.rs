//! DuckDB as a helper on this computer: it writes and reads Parquet files, and joins what comes from
//! different places. It runs in a process of its own, which DBX publishes as its DuckDB driver. It is
//! fetched once, when somebody first needs it and agrees.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dbx_core::agent_service::{cancel_agent_driver_install, install_agent_driver_claimed, install_cancellation_key};
use dbx_core::connection::AppState;
use dbx_core::db::QueryResult;
use dbx_drivers::db::duckdb_worker_process::{DUCKDB_DRIVER_PATH_ENV, DuckDbWorkerClient};
use dbx_drivers::db::duckdb_worker_protocol::{DuckDbWorkerConnectParams, DuckDbWorkerPath};
use tokio_util::sync::CancellationToken;

const DRIVER: &str = "duckdb";
/// What is said before it is fetched.
pub const ABOUT: &str = "Parquet files and queries over several sources need DuckDB, which runs on this computer. \
     It is fetched once (about 7 MB) from the releases of DBX on GitHub, and its checksum is verified.";

fn configured() -> Option<PathBuf> {
    std::env::var_os(DUCKDB_DRIVER_PATH_ENV).filter(|path| !path.is_empty()).map(PathBuf::from)
}

pub fn is_installed(state: &AppState) -> bool {
    configured().is_some_and(|path| path.is_file()) || state.agent_manager.driver_native_path(DRIVER).is_file()
}

/// Fetches it. `progress` gets the bytes so far, and how many there are.
pub async fn install(
    state: Arc<AppState>,
    progress: impl Fn(u64, Option<u64>),
    cancel: CancellationToken,
) -> Result<(), String> {
    let id = uuid::Uuid::new_v4().to_string();
    let key = install_cancellation_key(&id);
    let claimed = state.agent_manager.begin_install_cancellation(&key).await;
    let report = |event: dbx_core::agent_service::AgentProgressEvent| {
        if let Some(bytes) = event.downloaded {
            progress(bytes, event.total);
        }
    };
    let install = install_agent_driver_claimed(&state.agent_manager, DRIVER, report, &claimed);
    tokio::pin!(install);
    let result = tokio::select! {
        result = &mut install => result,
        _ = cancel.cancelled() => {
            let _ = cancel_agent_driver_install(&state.agent_manager, DRIVER, Some(&id)).await;
            install.await
        }
    };
    state.agent_manager.finish_install_cancellation(&key, &claimed).await;
    result.map_err(|error| format!("DuckDB could not be fetched: {error}"))
}

/// A folder only this user can read, which goes away with the value.
#[derive(Debug)]
pub struct Workplace(PathBuf);

impl Workplace {
    pub fn new() -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!("thoptera-{}", uuid::Uuid::new_v4()));
        #[cfg(unix)]
        let builder = {
            let mut builder = std::fs::DirBuilder::new();
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder
        };
        #[cfg(not(unix))]
        let builder = std::fs::DirBuilder::new();
        builder.create(&path).map_err(|error| format!("No working folder: {error}"))?;
        // Without the links in the path, which DuckDB compares after it resolved them.
        Ok(Self(path.canonicalize().unwrap_or(path)))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Workplace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn text(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

pub fn name(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

/// A path as DuckDB takes it on every system.
pub fn file(path: &Path) -> String {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf()).to_string_lossy().replace('\\', "/");
    // Windows writes a long form that starts like this.
    text(path.strip_prefix("//?/").unwrap_or(&path))
}

pub struct LocalEngine {
    client: DuckDbWorkerClient,
    /// The only folder it may write to. Declared after the process, so that it is removed after it.
    folder: Workplace,
}

impl LocalEngine {
    /// Starts it with an empty database in memory. It can read `files` and its own folder, and nothing
    /// else: no network, no extension, no other file.
    pub async fn start(state: &AppState, files: &[PathBuf]) -> Result<Self, String> {
        if !is_installed(state) {
            return Err("DuckDB is not installed.".into());
        }
        let folder = Workplace::new()?;
        let paths = files.iter().map(|path| file(path)).collect::<Vec<_>>().join(", ");
        let own = file(folder.path());
        let settings = [
            "SET autoinstall_known_extensions = false".to_string(),
            "SET autoload_known_extensions = false".into(),
            "SET memory_limit = '1GB'".into(),
            "SET threads = 4".into(),
            "SET preserve_insertion_order = true".into(),
            format!("SET temp_directory = {own}"),
            "SET max_temp_directory_size = '4GB'".into(),
            format!("SET allowed_directories = [{own}]"),
            format!("SET allowed_paths = [{paths}]"),
            "SET enable_external_access = false".into(),
            "SET lock_configuration = true".into(),
        ];
        let params = DuckDbWorkerConnectParams {
            path: DuckDbWorkerPath::ReadWrite(":memory:".into()),
            attached_databases: Vec::new(),
            init_script: Some(settings.join(";\n")),
        };
        let installed = state.agent_manager.driver_native_path(DRIVER);
        let program = (configured().is_none() && installed.is_file()).then_some(installed);
        let client = DuckDbWorkerClient::open_with_params(program, params, 4).await?;
        Ok(Self { client, folder })
    }

    pub fn folder(&self) -> &Path {
        self.folder.path()
    }

    pub async fn run(&self, sql: &str, rows: Option<usize>, cancel: &CancellationToken) -> Result<QueryResult, String> {
        self.client.execute(None, sql.to_string(), rows, Some(cancel.clone()), None).await
    }

    pub async fn stop(self) {
        self.client.shutdown().await;
    }
}
