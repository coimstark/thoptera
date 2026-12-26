//! Native Tibero 7 integration suite with writes.
//!
//! Never runs against production data. Requires:
//! - `cargo test -p dbx-driver-tibero --test native_tibero -- --ignored`
//! - `TIBERO_NATIVE_LIB_DIR` with the directory of the Tibero client library
//! - `TIBERO_INTEGRATION_ALLOW_DDL=1`
//! - `TIBERO_INTEGRATION_TABLE=TRS_IT_<16 uppercase hex>`
//! - `TIBERO_DSN_ALIAS`, `TIBERO_USERNAME`, `TIBERO_PASSWORD`, `TB_DSN_FILE`

use dbx_driver_tibero::{
    begin_transaction, close, connect, execute_query, execute_query_with_options, get_columns, list_tables,
    test_connection, TiberoParam,
};
use dbx_types::models::connection::ConnectionConfig;
use std::time::Duration;

fn require_authorized_table() -> String {
    assert_eq!(
        std::env::var("TIBERO_INTEGRATION_ALLOW_DDL").as_deref(),
        Ok("1"),
        "Set TIBERO_INTEGRATION_ALLOW_DDL=1 only against an explicitly authorized disposable Tibero test instance"
    );
    let table = std::env::var("TIBERO_INTEGRATION_TABLE").expect("TIBERO_INTEGRATION_TABLE must be set");
    assert!(
        table.starts_with("TRS_IT_")
            && table.len() == 23
            && table[7..].bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F')),
        "TIBERO_INTEGRATION_TABLE must match TRS_IT_<16 uppercase hex>"
    );
    table
}

fn integration_config() -> ConnectionConfig {
    let alias = std::env::var("TIBERO_DSN_ALIAS").expect("TIBERO_DSN_ALIAS must be set");
    let username = std::env::var("TIBERO_USERNAME").expect("TIBERO_USERNAME must be set");
    let password = std::env::var("TIBERO_PASSWORD").expect("TIBERO_PASSWORD must be set");
    let dsn_file = std::env::var("TB_DSN_FILE").ok();
    let native_lib_dir = std::env::var("TIBERO_NATIVE_LIB_DIR").ok();

    let mut cfg: ConnectionConfig = serde_json::from_value(serde_json::json!({
        "id": "tibero-it",
        "name": "tibero-it",
        "db_type": "tibero",
        "host": "127.0.0.1",
        "port": 8629,
        "username": username,
        "password": password,
        "database": alias
    }))
    .expect("constructs integration ConnectionConfig");
    cfg.set_tibero_settings(&dbx_types::models::connection::TiberoConnectionSettings {
        dsn_alias: Some(alias),
        dsn_file,
        native_lib_dir,
        driver_host: None,
    });
    cfg
}

#[tokio::test]
#[ignore = "Requires authorized disposable Tibero 7 instance and vendor libtbcli.so on Linux x86_64"]
async fn native_tibero_crud_params_transactions_and_metadata() {
    let table = require_authorized_table();
    let cfg = integration_config();
    let client = connect(&cfg, "127.0.0.1", 8629).await.expect("connects to Tibero");
    test_connection(&client).await.expect("health passes");

    let existing = list_tables(&client, &client.default_schema, Some(&table)).await.expect("lists tables");
    assert!(
        existing.iter().all(|t| t.name != table),
        "{table} already exists; this test never drops an object it did not create"
    );
    execute_query(
        &client,
        &format!(
            "CREATE TABLE {table} (ID NUMBER(18) PRIMARY KEY, NAME VARCHAR2(128), AMOUNT NUMBER(18,2), PAYLOAD CLOB)"
        ),
    )
    .await
    .expect("creates disposable test table");

    execute_query_with_options(
        &client,
        &format!("INSERT INTO {table} (ID, NAME, AMOUNT, PAYLOAD) VALUES (?, ?, ?, ?)"),
        &[
            TiberoParam::Integer(1),
            TiberoParam::Text("Thoptera Native".to_string()),
            TiberoParam::Decimal("12345.67".to_string()),
            TiberoParam::Clob("Unicode CLOB payload".to_string()),
        ],
        Some(10),
        Some(Duration::from_secs(5)),
        None,
    )
    .await
    .expect("inserts parameterized row");

    let mut tx = begin_transaction(&client).await.expect("begins transaction");
    tx.execute(&format!("UPDATE {table} SET NAME = 'Rolled Back' WHERE ID = 1"), 10).await.expect("updates inside tx");
    let name = |rows: dbx_driver_tibero::types::QueryResult| rows.rows[0][0].as_str().map(str::to_string);
    let read = format!("SELECT NAME FROM {table} WHERE ID = 1");
    assert_eq!(name(tx.execute(&read, 1).await.expect("reads own change")).as_deref(), Some("Rolled Back"));
    let outside = execute_query(&client, &read).await.expect("reads from another connection");
    assert_eq!(name(outside).as_deref(), Some("Thoptera Native"), "uncommitted changes stay in the transaction");
    tx.rollback().await.expect("rolls back tx");
    assert!(tx.execute(&read, 1).await.is_err(), "an ended transaction refuses statements");

    let mut tx = begin_transaction(&client).await.expect("begins second tx");
    tx.execute(&format!("INSERT INTO {table} (ID, NAME, AMOUNT, PAYLOAD) VALUES (2, 'Committed', 99.50, 'ok')"), 10)
        .await
        .expect("inserts in second tx");
    tx.commit().await.expect("commits tx");

    let rows = execute_query(&client, &format!("SELECT ID, NAME, AMOUNT FROM {table} ORDER BY ID"))
        .await
        .expect("queries rows");
    assert_eq!(rows.rows.len(), 2);

    let tables = list_tables(&client, &client.default_schema, Some(&table)).await.expect("lists table");
    assert!(tables.iter().any(|t| t.name.eq_ignore_ascii_case(&table)));

    let cols = get_columns(&client, &client.default_schema, &table).await.expect("lists columns");
    assert_eq!(cols.len(), 4);

    execute_query(&client, &format!("DROP TABLE {table}")).await.expect("cleans up disposable test table");
    close(&client).await.expect("closes pool");
}
