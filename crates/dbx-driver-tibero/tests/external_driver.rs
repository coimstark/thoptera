//! The external driver as a process, on every platform. The server is not needed here;
//! `native_tibero_read_only` runs all its checks through the driver when
//! `THOPTERA_TIBERO_DRIVER` names one.

use dbx_driver_tibero::{connect, DRIVER_COMMAND_ENV};
use dbx_types::models::connection::{ConnectionConfig, TiberoConnectionSettings};

#[tokio::test]
async fn the_driver_starts_and_reports_a_missing_client() {
    // The only test in this process, so nothing else reads the environment meanwhile.
    std::env::set_var(DRIVER_COMMAND_ENV, env!("CARGO_BIN_EXE_thoptera-tibero-driver"));
    let mut config: ConnectionConfig = serde_json::from_value(serde_json::json!({
        "id": "test", "name": "test", "db_type": "tibero",
        "host": "127.0.0.1", "port": 1, "username": "nobody", "password": "none", "database": "none",
    }))
    .unwrap();
    let folder = tempfile::tempdir().unwrap();
    config.set_tibero_settings(&TiberoConnectionSettings {
        native_lib_dir: Some(folder.path().display().to_string()),
        ..Default::default()
    });
    let error = connect(&config, "127.0.0.1", 1).await.err().expect("there is no client in an empty folder");
    assert!(error.to_lowercase().contains("client"), "{error}");
    assert!(!error.contains("could not be started"), "{error}");

    let tunnel = connect(&config, "localhost", 2).await.err().unwrap();
    assert!(tunnel.contains("SSH tunnel"), "{tunnel}");
}
