#![recursion_limit = "256"]

pub use dbx_platform::path_utils;
pub use dbx_types::{models, types};

pub mod db;
pub mod ddl_scan;
pub mod dns_cache;
pub mod document_result;
pub mod elasticsearch_sql;
pub mod execution;
pub mod file_validator;
pub mod http_tunnel;
pub mod navicat_mysql_tunnel;
pub mod query_messages;
pub mod runtime_config;
pub mod sqlyog_mysql_tunnel;
pub mod ssh_config;
pub mod ssh_host_key;
pub mod wkb;

/// A free port for a local tunnel. `portpicker` only accepts ports that are also free on
/// IPv6, so it finds none on a computer without IPv6; the system then picks an IPv4 port.
pub fn pick_local_port() -> Option<u16> {
    portpicker::pick_unused_port().or_else(|| {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).ok()?;
        listener.local_addr().ok().map(|address| address.port())
    })
}
