//! The connection to a real Tibero server. It is read in the test process only.
use dbx_core::models::connection::{ConnectionConfig, DatabaseType};
use thoptera_desktop::app::default_connection_config;

/// The connection of the file that `DBX_TIBERO_ENV_FILE` names.
pub fn tibero_config(name: &str) -> ConnectionConfig {
    let path = std::env::var_os("DBX_TIBERO_ENV_FILE").unwrap_or_else(|| panic!("set DBX_TIBERO_ENV_FILE"));
    let text = std::fs::read_to_string(path).unwrap_or_else(|_| panic!("connection file"));
    let value = |name: &str| {
        let line = text.lines().find_map(|line| line.trim().strip_prefix(name)?.strip_prefix('='));
        line.unwrap_or_else(|| panic!("{name} is missing")).trim().trim_matches(['"', '\'']).to_string()
    };
    let mut cfg = default_connection_config(DatabaseType::Tibero, name);
    cfg.host = value("TIBERO_HOST");
    cfg.port = value("TIBERO_PORT").parse().unwrap_or_else(|_| panic!("port"));
    cfg.username = value("TIBERO_USER");
    cfg.password = value("TIBERO_PASSWORD");
    cfg.database = Some(value("TIBERO_DATABASE"));
    cfg
}
