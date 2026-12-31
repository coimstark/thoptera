use std::collections::HashMap;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dbx_core::connection::{AppState, PoolKind};
use dbx_core::db::TableInfo;
use dbx_core::models::connection::{ConnectionConfig, DatabaseType};
use dbx_core::persistence::secret_codec::SecretKeyPolicy;
use dbx_core::persistence::storage::Storage;
use dbx_core::schema::table_triggers::{change_table_trigger_core, list_table_triggers_core};
use dbx_core::types::TableTrigger;
use dbx_drivers::db::mysql_table_triggers::replace_trigger;
use dbx_drivers::db::redis_driver::redis_key_bytes_to_raw;
use dbx_sql::data_grid_sql::{
    DataGridColumnInfo, DataGridSaveStatementOptions, DataGridTableMeta, prepare_data_grid_save,
};
use dbx_sql::schema_diff::{SchemaDiffPreparationOptions, TableSchemaDetail, prepare_schema_diff};
use dbx_sql::table_structure_sql::{
    CheckCondition, CheckConstraintChange, CheckConstraintDraft, TriggerChange, TriggerChangePlan,
    build_check_constraint_change_sql, build_trigger_change, parse_check_condition,
};
use serde_json::json;
use tempfile::TempDir;
use thoptera_desktop::app::export::{ExportOptions, FileFormat, Rows, Statement, export_rows};
use thoptera_desktop::app::parameters::{Parameter, ParameterType, bind, value_of};
use thoptera_desktop::app::{
    Account, AccountChange, AdminTab, ColumnPrivilege, DocumentQuery, ImportSettings, MongoIndexDraft, ObjectStatement,
    SessionAction, TablePageQuery, TransferEndpoint, account_sql, apply_dml_statements, apply_grid_save,
    backup_sqlite_connection, begin_manual_tx, build_table_page_sql, change_objects, column_privileges_sql,
    commit_manual_tx, compare_schemas, completed, connect_connection, default_connection_config, deploy_schema_diff,
    doc_find, doc_insert, duplicate_table, ensure_dialects_registered, execute_bound_sql, execute_in_manual_tx,
    execute_multi_sql, execute_sql, explain_sql, export_table_csv, failed_statement, fetch_table_page,
    full_backup_config, get_all_columns, get_columns, get_table_ddl, granted_cells, grants_sql, has_default_roles,
    home_schema, import_sql_file, list_column_privileges_sql, list_constraints, list_foreign_keys,
    list_foreign_keys_for_database, list_indexes, list_schemas, list_sql, list_tables, load_builder_catalog,
    load_connections, load_table_structure, load_transfer_columns, mongo_aggregate, mongo_create_index, mongo_delete,
    mongo_drop_index, mongo_replace, mongo_stats_and_indexes, plan_import, plan_import_with, read_column_privileges,
    redis_delete_key, redis_exec, redis_get, redis_scan, redis_set_string, redis_slowlog, restore_sqlite_connection,
    rollback_manual_tx, run_backup_now, run_database_transfer, run_import, run_import_watched, save_connection,
    session_result, session_sql, start_backup_worker,
};
use thoptera_desktop::features::connections::{CertificateCheck, with_certificate_files};
use thoptera_desktop::features::objects::{ObjectDetailItem, drop_object_sql};
use thoptera_desktop::features::query::builder::{BuiltQuery, ColumnRef, JoinKind, QueryModel};
use thoptera_desktop::features::schema::{
    IndexDraft, changed_index, checked_foreign_key, column_draft, foreign_key_groups, plan_column_changes,
    plan_table_changes, planned_existing, planned_index,
};
use thoptera_desktop::tasks::DbRuntime;
use tokio_util::sync::CancellationToken;

#[path = "support/suggestions.rs"]
mod suggestions;
mod tibero;

fn reserve_free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().expect("local addr").port()
}

fn wait_for_tcp(port: u16, label: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("{label} failed to listen on 127.0.0.1:{port} within 10s");
}

#[allow(clippy::too_many_arguments)]
fn page_query(
    db_type: DatabaseType,
    database: &str,
    schema: &str,
    table: &str,
    where_clause: Option<String>,
    order_by: Option<(String, bool)>,
    limit: usize,
    offset: usize,
) -> TablePageQuery {
    TablePageQuery {
        db_type: Some(db_type),
        driver_profile: None,
        database: database.into(),
        schema: schema.into(),
        table: table.into(),
        where_clause,
        order_by,
        primary_keys: Vec::new(),
        limit,
        offset,
    }
}

/// Finds PostgreSQL server binaries: an explicit override, the DBngin bundle used
/// on macOS, distribution directories, then `PATH`.
fn find_postgres_bin() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> =
        std::env::var_os("THOPTERA_TEST_PG_BIN").map(PathBuf::from).into_iter().collect();
    for root in ["/Users/Shared/DBngin/postgresql", "/usr/lib/postgresql", "/opt/homebrew/opt"] {
        let Ok(entries) = std::fs::read_dir(root) else { continue };
        let mut found: Vec<PathBuf> = entries.flatten().map(|e| e.path().join("bin")).collect();
        found.sort();
        candidates.extend(found.into_iter().rev());
    }
    candidates.extend(std::env::var_os("PATH").iter().flat_map(std::env::split_paths));
    candidates.into_iter().find(|dir| dir.join("initdb").exists() && dir.join("pg_ctl").exists())
}

fn find_program(name: &str) -> Option<PathBuf> {
    let homebrew = PathBuf::from("/opt/homebrew/bin");
    std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .chain([homebrew])
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

struct PgGuard<'a> {
    pg_ctl: &'a Path,
    data_dir: &'a Path,
}

impl Drop for PgGuard<'_> {
    fn drop(&mut self) {
        let _ = Command::new(self.pg_ctl)
            .arg("-D")
            .arg(self.data_dir)
            .args(["-m", "immediate", "stop"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn sqlite_one_million_rows_and_transactions() {
    ensure_dialects_registered();
    let tmp = TempDir::new().expect("temp dir");
    let storage_db = tmp.path().join("dbx.db");
    let data_sqlite = tmp.path().join("million_rows.sqlite");
    std::fs::File::create(&data_sqlite).expect("touch sqlite");

    let rt = DbRuntime::new().expect("DbRuntime");
    let handle = rt.handle();
    let tmp_path = tmp.path().to_path_buf();

    rt.block_on(async move {
        handle
            .spawn(async move {
                let storage = Storage::open_with_secret_key_policy(&storage_db, SecretKeyPolicy::ManagedDataDir)
                    .await
                    .expect("open storage");
                let state = Arc::new(AppState::new_with_plugin_and_agent_dir_and_app_version(
                    storage,
                    tmp_path.join("plugins"),
                    tmp_path.join("agents"),
                    "0.1.0",
                ));

                let mut cfg = default_connection_config(DatabaseType::Sqlite, "1M Benchmark SQLite");
                cfg.host = data_sqlite.to_string_lossy().to_string();
                save_connection(state.clone(), cfg.clone()).await.expect("save conn");
                connect_connection(state.clone(), cfg.clone()).await.expect("connect sqlite");

                // Seed 1,000,000 deterministic rows using recursive CTE inside a transaction.
                let t_seed = Instant::now();
                let seed_sql = "\
                    PRAGMA journal_mode = WAL;\n\
                    PRAGMA synchronous = NORMAL;\n\
                    CREATE TABLE events (\n\
                        id INTEGER PRIMARY KEY,\n\
                        category TEXT NOT NULL,\n\
                        amount REAL NOT NULL,\n\
                        payload TEXT NOT NULL,\n\
                        created_at TEXT NOT NULL\n\
                    );\n\
                    WITH RECURSIVE seq(x) AS (\n\
                        SELECT 1 UNION ALL SELECT x + 1 FROM seq WHERE x < 1000000\n\
                    )\n\
                    INSERT INTO events (id, category, amount, payload, created_at)\n\
                    SELECT\n\
                        x,\n\
                        CASE x % 4 WHEN 0 THEN 'billing' WHEN 1 THEN 'auth' WHEN 2 THEN 'query' ELSE 'sync' END,\n\
                        (x % 500) * 1.25,\n\
                        'row-' || x,\n\
                        '2026-12-15T00:00:00Z'\n\
                    FROM seq;\n\
                    CREATE INDEX idx_events_category ON events(category);\n\
                    CREATE TABLE sample_export (id INTEGER PRIMARY KEY, label TEXT NOT NULL);\n\
                    INSERT INTO sample_export (id, label) VALUES (1, 'alpha'), (2, 'beta');";
                execute_multi_sql(
                    state.clone(),
                    cfg.id.clone(),
                    "main".into(),
                    None,
                    seed_sql.into(),
                    None,
                    CancellationToken::new(),
                )
                .await
                .expect("seed 1M rows");
                eprintln!("[integration] Seeded 1,000,000 SQLite rows in {:?}", t_seed.elapsed());

                // Verify total row count == 1,000,000
                let cnt = execute_sql(
                    state.clone(),
                    cfg.id.clone(),
                    "main".into(),
                    None,
                    "SELECT COUNT(*) FROM events;".into(),
                    None,
                    CancellationToken::new(),
                )
                .await
                .expect("count");
                assert_eq!(cnt.rows[0][0], serde_json::json!(1_000_000));

                // Bounded pagination: page 0, page 5000 (offset 500,000), page 9999 (offset 999,900)
                let t_p0 = Instant::now();
                let p0 = fetch_table_page(
                    state.clone(),
                    cfg.id.clone(),
                    page_query(DatabaseType::Sqlite, "main", "", "events", None, Some(("id".into(), true)), 100, 0),
                    CancellationToken::new(),
                )
                .await
                .expect("page 0");
                assert_eq!(p0.rows.len(), 100);
                assert_eq!(p0.rows[0][0], serde_json::json!(1));
                eprintln!("[integration] 1M SQLite page 0 (100 rows): {:?}", t_p0.elapsed());

                let t_p5000 = Instant::now();
                let p5000 = fetch_table_page(
                    state.clone(),
                    cfg.id.clone(),
                    page_query(
                        DatabaseType::Sqlite,
                        "main",
                        "",
                        "events",
                        None,
                        Some(("id".into(), true)),
                        100,
                        500_000,
                    ),
                    CancellationToken::new(),
                )
                .await
                .expect("page 5000");
                assert_eq!(p5000.rows.len(), 100);
                assert_eq!(p5000.rows[0][0], serde_json::json!(500_001));
                eprintln!("[integration] 1M SQLite page 5000 (offset 500k): {:?}", t_p5000.elapsed());

                let p_last = fetch_table_page(
                    state.clone(),
                    cfg.id.clone(),
                    page_query(
                        DatabaseType::Sqlite,
                        "main",
                        "",
                        "events",
                        None,
                        Some(("id".into(), true)),
                        100,
                        999_900,
                    ),
                    CancellationToken::new(),
                )
                .await
                .expect("page 9999");
                assert_eq!(p_last.rows.len(), 100);
                assert_eq!(p_last.rows[99][0], serde_json::json!(1_000_000));

                // Filter + Sort + EXPLAIN QUERY PLAN
                let t_filt = Instant::now();
                let filtered = fetch_table_page(
                    state.clone(),
                    cfg.id.clone(),
                    page_query(
                        DatabaseType::Sqlite,
                        "main",
                        "",
                        "events",
                        Some("category = 'billing'".into()),
                        Some(("id".into(), false)),
                        50,
                        0,
                    ),
                    CancellationToken::new(),
                )
                .await
                .expect("filtered desc");
                assert_eq!(filtered.rows.len(), 50);
                assert_eq!(filtered.rows[0][0], serde_json::json!(1_000_000));
                assert_eq!(filtered.rows[0][1], serde_json::json!("billing"));
                eprintln!("[integration] 1M SQLite filtered DESC (50 rows): {:?}", t_filt.elapsed());

                let plan = explain_sql(
                    state.clone(),
                    cfg.id.clone(),
                    "main".into(),
                    None,
                    "SELECT id, category FROM events WHERE category = 'billing' LIMIT 50;".into(),
                    CancellationToken::new(),
                )
                .await
                .expect("explain");
                assert!(!plan.rows.is_empty());

                // SQLite transaction rollback & commit via multi-statement & transactional DML
                execute_multi_sql(
                    state.clone(),
                    cfg.id.clone(),
                    "main".into(),
                    None,
                    "BEGIN; INSERT INTO events VALUES (1000001, 'billing', 9.99, 'tmp', '2026-12-15'); ROLLBACK;"
                        .into(),
                    None,
                    CancellationToken::new(),
                )
                .await
                .expect("tx rollback");
                let after_rb = execute_sql(
                    state.clone(),
                    cfg.id.clone(),
                    "main".into(),
                    None,
                    "SELECT COUNT(*) FROM events;".into(),
                    None,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
                assert_eq!(after_rb.rows[0][0], serde_json::json!(1_000_000));

                apply_dml_statements(
                    state.clone(),
                    cfg.id.clone(),
                    "main".into(),
                    vec!["INSERT INTO events VALUES (1000001, 'billing', 9.99, 'committed', '2026-12-15');".into()],
                )
                .await
                .expect("tx commit dml");
                let after_cm = execute_sql(
                    state.clone(),
                    cfg.id.clone(),
                    "main".into(),
                    None,
                    "SELECT COUNT(*) FROM events;".into(),
                    None,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
                assert_eq!(after_cm.rows[0][0], serde_json::json!(1_000_001));

                // CSV Export/Import + SQLite hot backup/restore
                let csv_file = tmp_path.join("sample_export.csv");
                let exported = export_table_csv(
                    state.clone(),
                    cfg.id.clone(),
                    "main".into(),
                    None,
                    "sample_export".into(),
                    csv_file.clone(),
                )
                .await
                .expect("export csv");
                assert_eq!(exported, 2);

                let target =
                    TransferEndpoint { connection_id: cfg.id.clone(), database: "main".into(), schema: String::new() };
                let plan =
                    plan_import(state.clone(), target, "sample_reimported".into(), csv_file).await.expect("plan");
                let imp = run_import(state.clone(), plan).await.expect("import csv");
                assert_eq!(imp.rows_imported, 2);

                let bak = tmp_path.join("events.bak.sqlite");
                backup_sqlite_connection(
                    state.clone(),
                    cfg.id.clone(),
                    data_sqlite.to_string_lossy().to_string(),
                    bak.to_string_lossy().to_string(),
                )
                .await
                .expect("backup");
                execute_sql(
                    state.clone(),
                    cfg.id.clone(),
                    "main".into(),
                    None,
                    "DELETE FROM sample_export;".into(),
                    None,
                    CancellationToken::new(),
                )
                .await
                .expect("delete sample");
                restore_sqlite_connection(state.clone(), cfg.id.clone(), bak.to_string_lossy().to_string())
                    .await
                    .expect("restore");
                let restored = execute_sql(
                    state.clone(),
                    cfg.id.clone(),
                    "main".into(),
                    None,
                    "SELECT COUNT(*) FROM sample_export;".into(),
                    None,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
                assert_eq!(restored.rows[0][0], serde_json::json!(2));

                // Read-only policy must block writes at DBX boundary
                let mut ro_cfg = cfg.clone();
                ro_cfg.id = "ro-1m".into();
                ro_cfg.read_only = true;
                save_connection(state.clone(), ro_cfg.clone()).await.expect("save ro");
                connect_connection(state.clone(), ro_cfg.clone()).await.expect("connect ro");
                let blocked = execute_sql(
                    state.clone(),
                    ro_cfg.id,
                    "main".into(),
                    None,
                    "DELETE FROM sample_export WHERE id = 1;".into(),
                    None,
                    CancellationToken::new(),
                )
                .await;
                assert!(blocked.is_err(), "read-only connection must reject DELETE");
            })
            .await
            .unwrap();
    });
}

#[test]
fn disposable_postgres_end_to_end() {
    let pg_bin = find_postgres_bin().expect("PostgreSQL server binaries (set THOPTERA_TEST_PG_BIN)");
    let initdb = pg_bin.join("initdb");
    let pg_ctl = pg_bin.join("pg_ctl");
    if !initdb.exists() || !pg_ctl.exists() {
        panic!("Expected PostgreSQL binaries at {}", pg_bin.display());
    }

    ensure_dialects_registered();
    let tmp = TempDir::new().expect("temp dir");
    let pg_data = tmp.path().join("pgdata");
    let pg_sock = tmp.path().join("sock");
    let pg_log = tmp.path().join("pg.log");
    std::fs::create_dir_all(&pg_sock).expect("mkdir sock");

    let init_status = Command::new(&initdb)
        .arg("-D")
        .arg(&pg_data)
        .args(["-U", "postgres", "-A", "trust", "--encoding=UTF8", "--no-sync"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .expect("run initdb");
    assert!(init_status.success(), "initdb failed");

    let port = reserve_free_port();
    let opts = format!("-p {port} -k {} -F", pg_sock.display());
    let start_out = Command::new(&pg_ctl)
        .arg("-D")
        .arg(&pg_data)
        .arg("-l")
        .arg(&pg_log)
        .arg("-o")
        .arg(&opts)
        .arg("start")
        .output()
        .expect("start pg");
    assert!(start_out.status.success(), "pg_ctl start failed: {}", String::from_utf8_lossy(&start_out.stderr));
    let _pg_guard = PgGuard { pg_ctl: &pg_ctl, data_dir: &pg_data };
    wait_for_tcp(port, "PostgreSQL");

    let storage_db = tmp.path().join("dbx.db");
    let seed_sqlite = tmp.path().join("transfer_src.sqlite");
    std::fs::File::create(&seed_sqlite).expect("touch sqlite");

    let rt = DbRuntime::new().expect("DbRuntime");
    let handle = rt.handle();
    let tmp_path = tmp.path().to_path_buf();

    rt.block_on(async move {
        handle
            .spawn(async move {
                let storage = Storage::open_with_secret_key_policy(&storage_db, SecretKeyPolicy::ManagedDataDir)
                    .await
                    .expect("storage");
                let state = Arc::new(AppState::new_with_plugin_and_agent_dir_and_app_version(
                    storage,
                    tmp_path.join("p"),
                    tmp_path.join("a"),
                    "0.1.0",
                ));

                let mut pg_cfg = default_connection_config(DatabaseType::Postgres, "Disposable PG18");
                pg_cfg.host = "127.0.0.1".into();
                pg_cfg.port = port;
                pg_cfg.username = "postgres".into();
                pg_cfg.database = Some("postgres".into());
                pg_cfg.default_schema = Some("app".into());
                save_connection(state.clone(), pg_cfg.clone()).await.expect("save pg");
                connect_connection(state.clone(), pg_cfg.clone()).await.expect("connect pg");

                // DDL: schemas, FK tables, view
                execute_multi_sql(
                    state.clone(),
                    pg_cfg.id.clone(),
                    "postgres".into(),
                    None,
                    "\
                    CREATE SCHEMA app;\n\
                    CREATE TABLE app.customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n\
                    CREATE TABLE app.invoices (\n\
                        id INTEGER PRIMARY KEY,\n\
                        customer_id INTEGER NOT NULL REFERENCES app.customers(id),\n\
                        amount NUMERIC(10,2) NOT NULL\n\
                    );\n\
                    CREATE VIEW app.v_totals AS SELECT customer_id, SUM(amount) AS total FROM app.invoices GROUP BY customer_id;\n\
                    INSERT INTO app.customers VALUES (1, 'Northwind'), (2, 'Contoso');\n\
                    INSERT INTO app.invoices VALUES (10, 1, 150.00), (11, 2, 420.50);"
                        .into(),
                    None,
                    CancellationToken::new(),
                )
                .await
                .expect("pg ddl + seed");

                let schemas = list_schemas(state.clone(), pg_cfg.id.clone(), "postgres".into())
                    .await
                    .expect("list schemas");
                assert!(schemas.iter().any(|s| s == "app"));

                let tables = list_tables(state.clone(), pg_cfg.id.clone(), "postgres".into(), "app".into())
                    .await
                    .expect("list tables");
                assert!(tables.iter().any(|t| t.name == "customers"));
                assert!(tables.iter().any(|t| t.name == "invoices"));

                let cols = get_columns(
                    state.clone(),
                    pg_cfg.id.clone(),
                    "postgres".into(),
                    "app".into(),
                    "invoices".into(),
                )
                .await
                .expect("pg columns");
                assert_eq!(cols.len(), 3);

                let fks = list_foreign_keys(
                    state.clone(),
                    pg_cfg.id.clone(),
                    "postgres".into(),
                    "app".into(),
                    "invoices".into(),
                )
                .await
                .expect("pg fks");
                assert_eq!(fks.len(), 1);
                assert_eq!(fks[0].ref_table, "customers");

                let ddl = get_table_ddl(
                    state.clone(),
                    pg_cfg.id.clone(),
                    "postgres".into(),
                    "app".into(),
                    "invoices".into(),
                )
                .await
                .expect("pg ddl");
                assert!(ddl.contains("invoices"));

                // Manual transaction rollback & commit
                let tx_rb = begin_manual_tx(state.clone(), pg_cfg.id.clone(), "postgres".into(), Some("app".into()))
                    .await
                    .expect("pg begin tx");
                execute_in_manual_tx(
                    state.clone(),
                    tx_rb.clone(),
                    "postgres".into(),
                    Some("app".into()),
                    "INSERT INTO app.customers VALUES (99, 'Temp');".into(),
                )
                .await
                .unwrap();
                rollback_manual_tx(state.clone(), tx_rb).await.unwrap();

                let tx_cm = begin_manual_tx(state.clone(), pg_cfg.id.clone(), "postgres".into(), Some("app".into()))
                    .await
                    .unwrap();
                execute_in_manual_tx(
                    state.clone(),
                    tx_cm.clone(),
                    "postgres".into(),
                    Some("app".into()),
                    "INSERT INTO app.customers VALUES (3, 'Tailspin');".into(),
                )
                .await
                .unwrap();
                commit_manual_tx(state.clone(), tx_cm).await.unwrap();

                let cnt = execute_sql(
                    state.clone(),
                    pg_cfg.id.clone(),
                    "postgres".into(),
                    None,
                    "SELECT COUNT(*) FROM app.customers;".into(),
                    None,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
                assert_eq!(cnt.rows[0][0], serde_json::json!(3));

                // Schema Diff against empty target schema
                let diff = prepare_schema_diff(SchemaDiffPreparationOptions {
                    source_tables: vec![TableInfo {
                        name: "invoices".into(),
                        table_type: "TABLE".into(),
                        valid: None,
                        comment: None,
                        parent_schema: None,
                        parent_name: None,
                    }],
                    target_tables: Vec::new(),
                    source_details: vec![TableSchemaDetail {
                        name: "invoices".into(),
                        columns: cols,
                        indexes: Vec::new(),
                        foreign_keys: fks,
                        triggers: Vec::new(),
                        ddl: Some(ddl),
                    }],
                    target_details: Vec::new(),
                    database_type: DatabaseType::Postgres,
                    target_schema: Some("public".into()),
                    enable_rollback: true,
                    ..SchemaDiffPreparationOptions::default()
                });
                assert!(!diff.diffs.is_empty());
                assert!(!diff.sync_sql.trim().is_empty());

                assert_structure_sync_is_complete(state.clone(), &pg_cfg).await;

                // Cross-engine SQLite -> PostgreSQL Transfer
                let mut sq_cfg = default_connection_config(DatabaseType::Sqlite, "Transfer Src SQLite");
                sq_cfg.host = seed_sqlite.to_string_lossy().to_string();
                save_connection(state.clone(), sq_cfg.clone()).await.unwrap();
                connect_connection(state.clone(), sq_cfg.clone()).await.unwrap();
                execute_multi_sql(
                    state.clone(),
                    sq_cfg.id.clone(),
                    "main".into(),
                    None,
                    "CREATE TABLE widgets (id INTEGER PRIMARY KEY, sku TEXT NOT NULL); INSERT INTO widgets VALUES (1, 'W-100'), (2, 'W-200');".into(),
                    None,
                    CancellationToken::new(),
                )
                .await
                .unwrap();

                let source = TransferEndpoint {
                    connection_id: sq_cfg.id.clone(),
                    database: "main".into(),
                    schema: String::new(),
                };
                let target = TransferEndpoint {
                    connection_id: pg_cfg.id.clone(),
                    database: "postgres".into(),
                    schema: "app".into(),
                };
                let copy = |from: &TransferEndpoint, to: &TransferEndpoint, table: &str, replace| {
                    run_database_transfer(state.clone(), from.clone(), to.clone(), vec![table.into()], replace, Default::default())
                };
                // Replacing a table with itself would empty it.
                for replace in [true, false] {
                    let refused = copy(&target, &target, "widgets", replace).await.expect_err("same place");
                    assert!(refused.contains("same database"), "{refused}");
                }
                let missing = copy(&source, &target, "no_such_table", false).await;
                assert!(missing.is_err(), "a table that was not copied is not a success");
                let progress = copy(&source, &target, "widgets", false)
                .await
                .expect("transfer sqlite -> pg");
                assert_eq!(progress.rows_transferred, 2);
                copy(&source, &target, "widgets", true).await.expect("replacing leaves the source rows only");

                assert_columns_are_mapped(&state, &source, &target).await;

                let pg_widgets = execute_sql(
                    state,
                    pg_cfg.id,
                    "postgres".into(),
                    Some("app".into()),
                    "SELECT COUNT(*) FROM app.widgets;".into(),
                    None,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
                assert_eq!(pg_widgets.rows[0][0], serde_json::json!(2));
            })
            .await
            .unwrap();
    });
}

#[test]
fn disposable_redis_end_to_end() {
    let redis_bin = find_program("redis-server").expect("redis-server binary on PATH");
    if !redis_bin.exists() {
        panic!("Expected redis-server at {}", redis_bin.display());
    }

    ensure_dialects_registered();
    let port = reserve_free_port();
    let child = Command::new(redis_bin)
        .args(["--port", &port.to_string(), "--bind", "127.0.0.1", "--save", "", "--appendonly", "no"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn redis-server");
    let _redis_guard = ChildGuard(child);
    wait_for_tcp(port, "Redis");

    let tmp = TempDir::new().expect("temp dir");
    let storage_db = tmp.path().join("dbx.db");
    let rt = DbRuntime::new().expect("DbRuntime");
    let handle = rt.handle();
    let tmp_path = tmp.path().to_path_buf();

    rt.block_on(async move {
        handle
            .spawn(async move {
                let storage = Storage::open_with_secret_key_policy(&storage_db, SecretKeyPolicy::ManagedDataDir)
                    .await
                    .expect("storage");
                let state = Arc::new(AppState::new_with_plugin_and_agent_dir_and_app_version(
                    storage,
                    tmp_path.join("p"),
                    tmp_path.join("a"),
                    "0.1.0",
                ));

                let mut cfg = default_connection_config(DatabaseType::Redis, "Disposable Redis");
                cfg.host = "127.0.0.1".into();
                cfg.port = port;
                save_connection(state.clone(), cfg.clone()).await.expect("save redis");
                connect_connection(state.clone(), cfg.clone()).await.expect("connect redis");

                let raw_key = redis_key_bytes_to_raw(b"thoptera:session:1");
                redis_set_string(state.clone(), cfg.id.clone(), 0, raw_key.clone(), "{\"ok\":true}".into(), Some(120))
                    .await
                    .expect("redis SET");

                let scan =
                    redis_scan(state.clone(), cfg.id.clone(), 0, 0, "thoptera:*".into(), 50).await.expect("redis SCAN");
                assert!(scan.keys.iter().any(|k| k.key_display == "thoptera:session:1"));

                let val = redis_get(state.clone(), cfg.id.clone(), 0, raw_key.clone()).await.expect("redis GET");
                assert_eq!(val.redis_type, "string");

                let ping = redis_exec(state.clone(), cfg.id.clone(), 0, "PING".into()).await.expect("redis PING");
                assert_eq!(ping.value, serde_json::json!("PONG"));

                let incr = redis_exec(state.clone(), cfg.id.clone(), 0, "INCR thoptera:counter".into())
                    .await
                    .expect("redis INCR");
                assert_eq!(incr.value, serde_json::json!(1));

                let _slow = redis_slowlog(state.clone(), cfg.id.clone(), 10).await.expect("redis SLOWLOG");

                redis_delete_key(state.clone(), cfg.id.clone(), 0, raw_key).await.expect("redis DEL");

                let scan_after =
                    redis_scan(state, cfg.id, 0, 0, "thoptera:session:*".into(), 50).await.expect("redis SCAN after");
                assert!(scan_after.keys.is_empty());
            })
            .await
            .unwrap();
    });
}

#[test]
fn realistic_multi_schema_wide_table_and_correctness() {
    ensure_dialects_registered();

    // 1. Dialect SQL pagination syntax (PostgreSQL & SQLite must use LIMIT ... OFFSET ..., never LIMIT 0,200)
    let preview = |db_type, schema: &str, table: &str, order: Option<(&str, bool)>, offset| {
        let order = order.map(|(column, asc)| (column.to_string(), asc));
        build_table_page_sql(&page_query(db_type, "", schema, table, None, order, 200, offset))
    };
    let pg = preview(DatabaseType::Postgres, "analytics", "wide_metrics", Some(("metric_val", false)), 400);
    assert!(pg.contains(r#"FROM "analytics"."wide_metrics""#), "{pg}");
    assert!(pg.contains(r#"ORDER BY "metric_val" DESC"#), "{pg}");
    assert!(pg.contains("LIMIT 200 OFFSET 400"), "{pg}");
    let mysql = preview(DatabaseType::Mysql, "billing", "invoices", None, 0);
    assert!(mysql.contains("`billing`.`invoices`"), "{mysql}");
    // Oracle-family servers older than 12c reject OFFSET/FETCH; DBX pages them by ROWNUM.
    for db_type in [DatabaseType::Oracle, DatabaseType::Tibero] {
        let sql = preview(db_type, "HR", "EMPLOYEES", None, 200);
        assert!(sql.contains("ROWNUM") && !sql.contains("LIMIT") && !sql.contains("FETCH"), "{sql}");
    }
    let informix = preview(DatabaseType::Informix, "", "orders", None, 200);
    assert!(informix.contains("FIRST") && !informix.contains("LIMIT"), "{informix}");
    let hive = preview(DatabaseType::Hive, "default", "events", None, 0);
    assert!(hive.contains("`events`"), "Hive treats double quotes as strings: {hive}");

    // 2. Disposable SQLite with 200+ tables/views + 26-column mixed-type wide table + read-only gate
    let tmp = TempDir::new().expect("temp dir");
    let storage_db = tmp.path().join("dbx.db");
    let data_sqlite = tmp.path().join("realistic_wide.sqlite");
    std::fs::File::create(&data_sqlite).expect("touch sqlite");

    let rt = DbRuntime::new().expect("DbRuntime");
    let handle = rt.handle();
    let tmp_path = tmp.path().to_path_buf();

    rt.block_on(async move {
        handle
            .spawn(async move {
                let storage = Storage::open_with_secret_key_policy(&storage_db, SecretKeyPolicy::ManagedDataDir)
                    .await
                    .expect("open storage");
                let state = Arc::new(AppState::new_with_plugin_and_agent_dir_and_app_version(
                    storage,
                    tmp_path.join("p"),
                    tmp_path.join("a"),
                    "0.1.0",
                ));

                let mut cfg = default_connection_config(DatabaseType::Sqlite, "Realistic SQLite");
                cfg.host = data_sqlite.to_string_lossy().to_string();
                save_connection(state.clone(), cfg.clone()).await.expect("save sqlite");
                connect_connection(state.clone(), cfg.clone()).await.expect("connect sqlite");

                let mut ddl = String::from(
                    "CREATE TABLE wide_events (\n\
                     id INTEGER PRIMARY KEY,\n\
                     c02 BIGINT,\n\
                     c03 REAL,\n\
                     c04 DOUBLE PRECISION,\n\
                     c05 NUMERIC(12,2),\n\
                     c06 TEXT,\n\
                     c07 VARCHAR(64),\n\
                     c08 BLOB,\n\
                     c09 BOOLEAN,\n\
                     c10 INTEGER,\n\
                     c11 REAL,\n\
                     c12 TEXT,\n\
                     c13 INTEGER,\n\
                     c14 NUMERIC(10,4),\n\
                     c15 TEXT,\n\
                     c16 BLOB,\n\
                     c17 INTEGER,\n\
                     c18 REAL,\n\
                     c19 TEXT,\n\
                     c20 VARCHAR(32),\n\
                     c21 INTEGER,\n\
                     c22 DOUBLE PRECISION,\n\
                     c23 TEXT,\n\
                     c24 BOOLEAN,\n\
                     c25 INTEGER,\n\
                     c26 TEXT\n\
                     );\n\
                     INSERT INTO wide_events VALUES \
                     (1, 300, 12.5, 99.125, 149.95, 'alpha', 'tag-a', X'DEADBEEF', 1, 10, 1.1, 'm1', 2, 3.1415, 'n1', X'0102', 7, 8.5, 'p1', 'q1', 100, 2.5, 'r1', 1, 9, '2026-01-03'),\
                     (2, 100, 4.25, 10.5, NULL, 'beta', 'tag-b', NULL, 0, 20, 2.2, NULL, 4, 1.25, 'n2', X'CAFE', 8, 9.5, 'p2', 'q2', 200, 3.5, 'r2', 0, 8, '2026-01-01'),\
                     (3, 500, 77.0, 512.0, 999.00, 'gamma', 'tag-g', X'ABCD', 1, 30, 3.3, 'm3', 6, 9.99, 'n3', X'BEEF', 9, 10.5, 'p3', 'q3', 300, 4.5, 'r3', 1, 7, '2026-01-02');\n",
                );
                for i in 0..200 {
                    ddl.push_str(&format!("CREATE TABLE tbl_{i:03} (id INTEGER PRIMARY KEY, label TEXT);\n"));
                }
                for i in 0..10 {
                    ddl.push_str(&format!("CREATE VIEW v_summary_{i:02} AS SELECT id, c06 FROM wide_events;\n"));
                }

                execute_multi_sql(state.clone(), cfg.id.clone(), "main".into(), None, ddl, None, CancellationToken::new())
                    .await
                    .expect("seed 211 sqlite objects");

                let objs = list_tables(state.clone(), cfg.id.clone(), "main".into(), String::new())
                    .await
                    .expect("list 211 objects");
                assert!(objs.len() >= 211, "expected 211+ SQLite objects, got {}", objs.len());

                let wide = fetch_table_page(
                    state.clone(),
                    cfg.id.clone(),
                    page_query(DatabaseType::Sqlite, "main", "", "wide_events", None, Some(("c02".into(), false)), 200, 0),
                    CancellationToken::new(),
                )
                .await
                .expect("fetch wide_events");
                assert_eq!(wide.columns.len(), 26);
                assert_eq!(wide.column_types.len(), 26);
                assert!(!wide.column_types.iter().all(|t| t == "TEXT"), "SQLite column_types must not collapse to TEXT: {:?}", wide.column_types);
                assert_eq!(wide.column_types[0].to_ascii_uppercase(), "INTEGER");
                assert_eq!(wide.column_types[2].to_ascii_uppercase(), "REAL");
                assert!(wide.column_types[4].to_ascii_uppercase().contains("NUMERIC"));
                assert_eq!(wide.column_types[7].to_ascii_uppercase(), "BLOB");
                // Strictly ordered DESC by c02: (500, 300, 100)
                assert_eq!(wide.rows[0][0], serde_json::json!(3));
                assert_eq!(wide.rows[1][0], serde_json::json!(1));
                assert_eq!(wide.rows[2][0], serde_json::json!(2));

                let proj = execute_sql(
                    state.clone(),
                    cfg.id.clone(),
                    "main".into(),
                    None,
                    "SELECT c06, c05, c08 FROM wide_events ORDER BY c02 DESC;".into(),
                    None,
                    CancellationToken::new(),
                )
                .await
                .expect("projected sql");
                assert_eq!(proj.columns, vec!["c06", "c05", "c08"]);
                assert_eq!(proj.rows[0][0], serde_json::json!("gamma"));
                assert_eq!(proj.rows[1][0], serde_json::json!("alpha"));
                assert_eq!(proj.rows[2][0], serde_json::json!("beta"));

                // Read-only SQLite connection blocks writes at execution boundary
                let mut ro_cfg = default_connection_config(DatabaseType::Sqlite, "RO SQLite");
                ro_cfg.host = data_sqlite.to_string_lossy().to_string();
                ro_cfg.read_only = true;
                save_connection(state.clone(), ro_cfg.clone()).await.expect("save ro sqlite");
                connect_connection(state.clone(), ro_cfg.clone()).await.expect("connect ro sqlite");
                let write_err = execute_sql(
                    state.clone(),
                    ro_cfg.id.clone(),
                    "main".into(),
                    None,
                    "INSERT INTO wide_events (id, c06) VALUES (99, 'blocked');".into(),
                    None,
                    CancellationToken::new(),
                )
                .await;
                assert!(write_err.is_err(), "read-only SQLite connection must block INSERT");
                let ro_query_ok = execute_sql(
                    state,
                    ro_cfg.id,
                    "main".into(),
                    None,
                    "SELECT id, c06 FROM wide_events ORDER BY id ASC;".into(),
                    None,
                    CancellationToken::new(),
                )
                .await
                .expect("read-only SELECT should succeed");
                assert_eq!(ro_query_ok.rows.len(), 3);
            })
            .await
            .unwrap();
    });

    // 3. Disposable PostgreSQL multi-schema + 26-col wide table + read-only gate
    let pg_bin = find_postgres_bin().expect("PostgreSQL server binaries (set THOPTERA_TEST_PG_BIN)");
    let initdb = pg_bin.join("initdb");
    let pg_ctl = pg_bin.join("pg_ctl");
    if initdb.exists() && pg_ctl.exists() {
        let pg_tmp = TempDir::new().expect("pg temp dir");
        let pg_data = pg_tmp.path().join("pgdata");
        let pg_sock = pg_tmp.path().join("sock");
        let pg_log = pg_tmp.path().join("pg.log");
        std::fs::create_dir_all(&pg_sock).expect("mkdir sock");

        let init_status = Command::new(&initdb)
            .arg("-D")
            .arg(&pg_data)
            .args(["-U", "postgres", "-A", "trust", "--encoding=UTF8", "--no-sync"])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .status()
            .expect("run initdb");
        assert!(init_status.success(), "initdb failed");

        let port = reserve_free_port();
        let opts = format!("-p {port} -k {} -F", pg_sock.display());
        let start_out = Command::new(&pg_ctl)
            .arg("-D")
            .arg(&pg_data)
            .arg("-l")
            .arg(&pg_log)
            .arg("-o")
            .arg(&opts)
            .arg("start")
            .output()
            .expect("start pg");
        assert!(start_out.status.success(), "pg_ctl start failed: {}", String::from_utf8_lossy(&start_out.stderr));
        let _pg_guard = PgGuard { pg_ctl: &pg_ctl, data_dir: &pg_data };
        wait_for_tcp(port, "PostgreSQL (multi-schema test)");

        let storage_db = pg_tmp.path().join("dbx.db");
        let rt_pg = DbRuntime::new().expect("DbRuntime PG");
        let handle_pg = rt_pg.handle();
        let tmp_pg_path = pg_tmp.path().to_path_buf();

        rt_pg.block_on(async move {
            handle_pg
                .spawn(async move {
                    let storage = Storage::open_with_secret_key_policy(&storage_db, SecretKeyPolicy::ManagedDataDir)
                        .await
                        .expect("pg storage");
                    let state = Arc::new(AppState::new_with_plugin_and_agent_dir_and_app_version(
                        storage,
                        tmp_pg_path.join("p"),
                        tmp_pg_path.join("a"),
                        "0.1.0",
                    ));

                    let mut pg_cfg = default_connection_config(DatabaseType::Postgres, "PG18 Wide Test");
                    pg_cfg.host = "127.0.0.1".into();
                    pg_cfg.port = port;
                    pg_cfg.username = "postgres".into();
                    pg_cfg.database = Some("postgres".into());
                    pg_cfg.default_schema = Some("analytics".into());
                    save_connection(state.clone(), pg_cfg.clone()).await.expect("save pg");
                    connect_connection(state.clone(), pg_cfg.clone()).await.expect("connect pg");

                    let mut ddl = String::from(
                        "CREATE SCHEMA analytics;\n\
                         CREATE SCHEMA audit;\n\
                         CREATE TABLE analytics.wide_metrics (\n\
                         id INTEGER PRIMARY KEY,\n\
                         metric_val DOUBLE PRECISION,\n\
                         amount NUMERIC(12,2),\n\
                         tag TEXT,\n\
                         active BOOLEAN,\n\
                         raw_bytes BYTEA,\n\
                         c07 INTEGER, c08 INTEGER, c09 INTEGER, c10 INTEGER,\n\
                         c11 TEXT, c12 TEXT, c13 TEXT, c14 TEXT, c15 TEXT,\n\
                         c16 DOUBLE PRECISION, c17 DOUBLE PRECISION, c18 BOOLEAN,\n\
                         c19 INTEGER, c20 TEXT, c21 INTEGER, c22 TEXT,\n\
                         c23 INTEGER, c24 TEXT, c25 INTEGER, c26 TEXT\n\
                         );\n\
                         INSERT INTO analytics.wide_metrics (id, metric_val, amount, tag, active, c07) VALUES \
                         (1, 20.5, 100.00, 'east', true, 1),\n\
                         (2, 95.25, 450.50, 'west', false, 2),\n\
                         (3, 5.0, 25.00, 'north', true, 3);\n",
                    );
                    for i in 0..27 {
                        ddl.push_str(&format!("CREATE TABLE analytics.t_{i:02} (id INT PRIMARY KEY);\n"));
                        ddl.push_str(&format!("CREATE TABLE audit.a_{i:02} (id INT PRIMARY KEY);\n"));
                    }
                    execute_multi_sql(
                        state.clone(),
                        pg_cfg.id.clone(),
                        "postgres".into(),
                        None,
                        ddl,
                        None,
                        CancellationToken::new(),
                    )
                    .await
                    .expect("pg multi-schema seed");

                    let schemas = list_schemas(state.clone(), pg_cfg.id.clone(), "postgres".into())
                        .await
                        .expect("pg list schemas");
                    assert!(schemas.iter().any(|s| s == "analytics"));
                    assert!(schemas.iter().any(|s| s == "audit"));

                    let analytics_tables =
                        list_tables(state.clone(), pg_cfg.id.clone(), "postgres".into(), "analytics".into())
                            .await
                            .expect("pg analytics tables");
                    assert!(analytics_tables.len() >= 28);

                    let page = fetch_table_page(
                        state.clone(),
                        pg_cfg.id.clone(),
                        page_query(
                            DatabaseType::Postgres,
                            "postgres",
                            "analytics",
                            "wide_metrics",
                            None,
                            Some(("metric_val".into(), false)),
                            200,
                            0,
                        ),
                        CancellationToken::new(),
                    )
                    .await
                    .expect("pg fetch_table_page");
                    assert_eq!(page.columns.len(), 26);
                    assert_eq!(page.rows[0][3], serde_json::json!("west"));
                    assert_eq!(page.rows[1][3], serde_json::json!("east"));
                    assert_eq!(page.rows[2][3], serde_json::json!("north"));

                    let proj = execute_sql(
                        state.clone(),
                        pg_cfg.id.clone(),
                        "postgres".into(),
                        Some("analytics".into()),
                        "SELECT tag, metric_val FROM analytics.wide_metrics ORDER BY id DESC;".into(),
                        None,
                        CancellationToken::new(),
                    )
                    .await
                    .expect("pg projected select");
                    assert_eq!(proj.columns, vec!["tag", "metric_val"]);
                    assert_eq!(proj.rows[0][0], serde_json::json!("north"));
                    assert_eq!(proj.rows[1][0], serde_json::json!("west"));
                    assert_eq!(proj.rows[2][0], serde_json::json!("east"));

                    let mut pg_ro = default_connection_config(DatabaseType::Postgres, "PG18 ReadOnly");
                    pg_ro.host = "127.0.0.1".into();
                    pg_ro.port = port;
                    pg_ro.username = "postgres".into();
                    pg_ro.database = Some("postgres".into());
                    pg_ro.read_only = true;
                    save_connection(state.clone(), pg_ro.clone()).await.expect("save pg ro");
                    connect_connection(state.clone(), pg_ro.clone()).await.expect("connect pg ro");
                    let ro_err = execute_sql(
                        state,
                        pg_ro.id,
                        "postgres".into(),
                        Some("analytics".into()),
                        "DELETE FROM analytics.wide_metrics WHERE id = 1;".into(),
                        None,
                        CancellationToken::new(),
                    )
                    .await;
                    assert!(ro_err.is_err(), "read-only PostgreSQL connection must reject DELETE");
                })
                .await
                .unwrap();
        });
    }

    // 4. Disposable Redis read-only enforcement
    let redis_bin = find_program("redis-server").expect("redis-server binary on PATH");
    if redis_bin.exists() {
        let port = reserve_free_port();
        let child = Command::new(redis_bin)
            .args(["--port", &port.to_string(), "--bind", "127.0.0.1", "--save", "", "--appendonly", "no"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn redis-server");
        let _redis_guard = ChildGuard(child);
        wait_for_tcp(port, "Redis (read-only test)");

        let tmp_r = TempDir::new().expect("redis temp");
        let storage_db = tmp_r.path().join("dbx.db");
        let rt_r = DbRuntime::new().expect("DbRuntime Redis");
        let handle_r = rt_r.handle();
        let tmp_r_path = tmp_r.path().to_path_buf();

        rt_r.block_on(async move {
            handle_r
                .spawn(async move {
                    let storage = Storage::open_with_secret_key_policy(&storage_db, SecretKeyPolicy::ManagedDataDir)
                        .await
                        .expect("redis storage");
                    let state = Arc::new(AppState::new_with_plugin_and_agent_dir_and_app_version(
                        storage,
                        tmp_r_path.join("p"),
                        tmp_r_path.join("a"),
                        "0.1.0",
                    ));
                    let mut cfg = default_connection_config(DatabaseType::Redis, "RO Redis");
                    cfg.host = "127.0.0.1".into();
                    cfg.port = port;
                    cfg.read_only = true;
                    save_connection(state.clone(), cfg.clone()).await.expect("save ro redis");
                    connect_connection(state.clone(), cfg.clone()).await.expect("connect ro redis");

                    let raw_key = redis_key_bytes_to_raw(b"ro:blocked");
                    let set_res = redis_set_string(state.clone(), cfg.id.clone(), 0, raw_key, "val".into(), None).await;
                    assert!(set_res.is_err(), "read-only Redis must reject redis_set_string");
                    let cli_res = redis_exec(state, cfg.id, 0, "SET ro:blocked 1".into()).await;
                    assert!(cli_res.is_err(), "read-only Redis must reject mutating CLI command");
                })
                .await
                .unwrap();
        });
    }
}

/// Saves pending grid changes exactly as the data grid does and returns the outcome.
async fn save_grid(
    state: &Arc<AppState>,
    cfg: &ConnectionConfig,
    database: &str,
    schema: &str,
    table: &str,
    change: impl FnOnce(&mut DataGridSaveStatementOptions),
) -> Result<u64, String> {
    let columns = get_columns(state.clone(), cfg.id.clone(), database.into(), schema.into(), table.into()).await?;
    let primary_keys: Vec<String> = columns.iter().filter(|c| c.is_primary_key).map(|c| c.name.clone()).collect();
    let mut query = page_query(cfg.db_type, database, schema, table, None, None, 100, 0);
    query.primary_keys = primary_keys.clone();
    let page = fetch_table_page(state.clone(), cfg.id.clone(), query, CancellationToken::new()).await?;
    let mut options = DataGridSaveStatementOptions {
        database_type: Some(cfg.db_type),
        identifier_quote: None,
        compatibility_mode: None,
        server_version: None,
        table_meta: DataGridTableMeta {
            catalog: None,
            database: Some(database.into()),
            schema: Some(schema.to_string()).filter(|s| !s.is_empty()),
            table_name: table.into(),
            primary_keys,
            columns: Some(
                columns
                    .into_iter()
                    .map(|c| DataGridColumnInfo {
                        name: c.name,
                        data_type: c.data_type,
                        is_nullable: c.is_nullable,
                        is_primary_key: c.is_primary_key,
                        column_default: c.column_default,
                        extra: c.extra,
                        collation: c.collation,
                    })
                    .collect(),
            ),
        },
        columns: page.columns,
        source_columns: None,
        rows: page.rows,
        dirty_rows: Vec::new(),
        deleted_rows: Vec::new(),
        new_rows: Vec::new(),
        include_database_name: false,
    };
    change(&mut options);
    apply_grid_save(state.clone(), cfg.id.clone(), database.into(), prepare_data_grid_save(options)).await
}

async fn scalar(state: &Arc<AppState>, cfg: &ConnectionConfig, database: &str, sql: &str) -> serde_json::Value {
    execute_sql(state.clone(), cfg.id.clone(), database.into(), None, sql.into(), None, CancellationToken::new())
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .rows[0][0]
        .clone()
}

/// Values must survive database -> driver -> grid -> edit -> database unchanged, and
/// a table without a primary key must never lose rows the user did not select.
async fn assert_fidelity_and_guarded_saves(
    state: &Arc<AppState>,
    cfg: &ConnectionConfig,
    database: &str,
    schema: &str,
    binary: &str,
) {
    use serde_json::json;
    let name = |table: &str| if schema.is_empty() { table.to_string() } else { format!("{schema}.{table}") };
    let binary_literal = if cfg.db_type == DatabaseType::Postgres { "'\\x00ff10'" } else { "X'00FF10'" };
    let seed = format!(
        "CREATE TABLE {t} (id BIGINT PRIMARY KEY, big BIGINT, exact NUMERIC(38,10), flag BOOLEAN, label TEXT, \
         zip VARCHAR(16), payload {binary});\n\
         INSERT INTO {t} VALUES (1, 9223372036854775807, 12345678901234567890.0123456789, TRUE, '', '00731', {binary_literal});\n\
         INSERT INTO {t} VALUES (2, -9223372036854775808, NULL, FALSE, NULL, 'NULL', NULL);\n\
         CREATE TABLE {k} (a INTEGER, b INTEGER, c INTEGER, note TEXT);\n\
         INSERT INTO {k} VALUES (1, 1, 1, 'keep'), (1, 1, 1, 'drop'), (2, 2, 2, 'twin'), (2, 2, 2, 'twin');",
        t = name("fidelity"),
        k = name("keyless"),
    );
    execute_multi_sql(state.clone(), cfg.id.clone(), database.into(), None, seed, None, CancellationToken::new())
        .await
        .expect("seed");

    let query = page_query(cfg.db_type, database, schema, "fidelity", None, Some(("id".into(), true)), 10, 0);
    let page = fetch_table_page(state.clone(), cfg.id.clone(), query, CancellationToken::new()).await.expect("page");
    let text = |v: &serde_json::Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
    assert_eq!(text(&page.rows[0][1]), "9223372036854775807");
    assert_eq!(text(&page.rows[1][1]), "-9223372036854775808");
    assert_eq!(page.rows[0][4], json!(""), "an empty string is not NULL");
    assert!(page.rows[1][4].is_null());
    assert_eq!(page.rows[0][5], json!("00731"));
    assert_eq!(page.rows[1][5], json!("NULL"), "the text NULL is not SQL NULL");
    assert!(text(&page.rows[0][6]).to_ascii_lowercase().contains("00ff10"), "{:?}", page.rows[0][6]);
    if cfg.db_type == DatabaseType::Postgres {
        assert_eq!(text(&page.rows[0][2]), "12345678901234567890.0123456789");
    }

    // Edit through the primary key: text stays text, a boolean stays a boolean.
    let affected = save_grid(state, cfg, database, schema, "fidelity", |o| {
        let row = o.rows.iter().position(|r| text(&r[0]) == "1").expect("row 1");
        o.dirty_rows = vec![(row, vec![(3, json!(false)), (4, json!("O'Brien \u{1F98B}")), (5, json!("00042"))])];
    })
    .await
    .expect("keyed update");
    assert_eq!(affected, 1);
    let t = name("fidelity");
    let flag = if cfg.db_type == DatabaseType::Postgres { "NOT flag" } else { "flag = 0" };
    let check =
        format!("SELECT COUNT(*) FROM {t} WHERE id = 1 AND {flag} AND zip = '00042' AND label = 'O''Brien \u{1F98B}'");
    assert_eq!(text(&scalar(state, cfg, database, &check).await), "1");

    // Rows that differ only in the fourth column: exactly one may disappear.
    let k = name("keyless");
    save_grid(state, cfg, database, schema, "keyless", |o| {
        o.deleted_rows = vec![o.rows.iter().position(|r| r[3] == json!("drop")).expect("drop row")];
    })
    .await
    .expect("keyless delete of a distinguishable row");
    let kept = format!("SELECT COUNT(*) FROM {k} WHERE note = 'keep'");
    assert_eq!(text(&scalar(state, cfg, database, &kept).await), "1");

    // Two identical rows cannot be told apart, so the save must refuse and change nothing.
    let refused = save_grid(state, cfg, database, schema, "keyless", |o| {
        o.deleted_rows = vec![o.rows.iter().position(|r| r[3] == json!("twin")).expect("twin row")];
    })
    .await;
    assert!(refused.is_err(), "deleting one of two identical rows must be refused, got {refused:?}");
    let all = format!("SELECT COUNT(*) FROM {k}");
    assert_eq!(text(&scalar(state, cfg, database, &all).await), "3");
}

fn open_test_state(tmp: &Path) -> impl std::future::Future<Output = Arc<AppState>> + Send + 'static {
    let (db, plugins, agents) = (tmp.join("dbx.db"), tmp.join("p"), tmp.join("a"));
    async move {
        let storage =
            Storage::open_with_secret_key_policy(&db, SecretKeyPolicy::ManagedDataDir).await.expect("open storage");
        Arc::new(AppState::new_with_plugin_and_agent_dir_and_app_version(storage, plugins, agents, "0.1.0"))
    }
}

#[test]
fn sqlite_values_and_guarded_saves_round_trip() {
    ensure_dialects_registered();
    let tmp = TempDir::new().expect("temp dir");
    let file = tmp.path().join("fidelity.sqlite");
    std::fs::File::create(&file).expect("touch sqlite");
    let state = open_test_state(tmp.path());
    let rt = DbRuntime::new().expect("DbRuntime");
    let task = rt.handle().spawn(async move {
        let state = state.await;
        let mut cfg = default_connection_config(DatabaseType::Sqlite, "Fidelity SQLite");
        cfg.host = file.to_string_lossy().into_owned();
        save_connection(state.clone(), cfg.clone()).await.expect("save");
        connect_connection(state.clone(), cfg.clone()).await.expect("connect");
        assert_fidelity_and_guarded_saves(&state, &cfg, "main", "", "BLOB").await;
        let table = "CREATE TABLE odd (id INTEGER PRIMARY KEY AUTOINCREMENT, code VARCHAR(8) NOT NULL DEFAULT 'x', \
                     price DECIMAL(10,2) DEFAULT 1.5, at DATETIME DEFAULT CURRENT_TIMESTAMP)";
        assert_structure_round_trips(&state, &cfg, "main", "", table, "code", "ALTER").await;
        suggestions::assert_suggestions_run_on_new_tables(&state, &cfg, "main").await;
    });
    rt.block_on(task).expect("task");
}

#[test]
fn postgres_values_saves_and_edited_connections_round_trip() {
    let pg_bin = find_postgres_bin().expect("PostgreSQL server binaries (set THOPTERA_TEST_PG_BIN)");
    ensure_dialects_registered();
    let tmp = TempDir::new().expect("temp dir");
    let data = tmp.path().join("pgdata");
    let init = Command::new(pg_bin.join("initdb"))
        .arg("-D")
        .arg(&data)
        .args(["-U", "postgres", "-A", "trust", "--encoding=UTF8", "--no-sync"])
        .stdout(Stdio::null())
        .status()
        .expect("run initdb");
    assert!(init.success(), "initdb failed (it refuses to run as root)");
    let port = reserve_free_port();
    let pg_ctl = pg_bin.join("pg_ctl");
    let started = Command::new(&pg_ctl)
        .arg("-D")
        .arg(&data)
        .arg("-l")
        .arg(tmp.path().join("pg.log"))
        .args(["-o", &format!("-p {port} -k {} -F", tmp.path().display()), "start"])
        .stdout(Stdio::null())
        .status()
        .expect("start postgres");
    assert!(started.success(), "pg_ctl start failed");
    let _guard = PgGuard { pg_ctl: &pg_ctl, data_dir: &data };
    wait_for_tcp(port, "PostgreSQL");

    let state = open_test_state(tmp.path());
    let rt = DbRuntime::new().expect("DbRuntime");
    let backup_dir = tmp.path().join("backups");
    let import_dir = tmp.path().to_path_buf();
    let task = rt.handle().spawn(async move {
        let state = state.await;
        let mut cfg = default_connection_config(DatabaseType::Postgres, "Fidelity PostgreSQL");
        cfg.host = "127.0.0.1".into();
        cfg.port = port;
        cfg.username = "postgres".into();
        cfg.database = Some("postgres".into());
        save_connection(state.clone(), cfg.clone()).await.expect("save");
        connect_connection(state.clone(), cfg.clone()).await.expect("connect");
        assert_fidelity_and_guarded_saves(&state, &cfg, "postgres", "public", "BYTEA").await;
        let table = "CREATE TYPE mood AS ENUM ('ok', 'bad');\n\
                     CREATE TABLE odd (id BIGINT GENERATED ALWAYS AS IDENTITY (START WITH 5 INCREMENT BY 2) PRIMARY KEY, \
                     ref INT GENERATED BY DEFAULT AS IDENTITY, seq SERIAL, code VARCHAR(8) NOT NULL DEFAULT 'x', \
                     price NUMERIC(10,2) DEFAULT 1.5, feel mood NOT NULL DEFAULT 'ok', tags TEXT[], \
                     twice NUMERIC GENERATED ALWAYS AS (price * 2) STORED, at TIMESTAMPTZ(3) DEFAULT now())";
        assert_structure_round_trips(&state, &cfg, "postgres", "public", table, "code", "DROP NOT NULL").await;

        assert_keys_can_be_added_and_dropped(&state, &cfg, "postgres", "public").await;
        assert_checks_can_be_changed(&state, &cfg, "postgres", "public").await;
        assert_postgres_triggers_can_be_changed(&state, &cfg, "postgres").await;
        assert_related_objects_can_be_dropped(&state, &cfg, "postgres", "public").await;
        assert_built_query_runs(&state, &cfg, "postgres", "public").await;
        assert_values_are_bound(&state, &cfg, "postgres", "public").await;
        suggestions::assert_suggestions_run_on_new_tables(&state, &cfg, "postgres").await;
        assert_sessions_and_accounts(&state, &cfg, "postgres", "public").await;

        let plan = explain_sql(
            state.clone(),
            cfg.id.clone(),
            "postgres".into(),
            None,
            "SELECT * FROM public.fidelity WHERE id = 1".into(),
            CancellationToken::new(),
        )
        .await
        .expect("estimated plan");
        assert!(plan.rows.iter().any(|r| r[0].as_str().is_some_and(|l| l.contains("Plan"))), "{:?}", plan.rows);

        assert_import_keeps_values(&state, &cfg, "postgres", "public", &import_dir).await;
        assert_files_go_out_and_in(&state, &cfg, "postgres", "public", &import_dir).await;

        // A backup must run without any other DBX process and contain the rows.
        let data_dir = backup_dir.join("profile");
        std::fs::create_dir_all(&data_dir).expect("profile dir");
        start_backup_worker(state.clone(), &data_dir, CancellationToken::new());
        let dest = backup_dir.join("out").to_string_lossy().into_owned();
        let config = full_backup_config(cfg.id.clone(), "postgres".into(), dest);
        let backup = run_backup_now(state.clone(), data_dir, config, CancellationToken::new());
        let files = tokio::time::timeout(Duration::from_secs(60), backup)
            .await
            .expect("the worker picks the job up")
            .expect("backup succeeds");
        let dump: String = files.iter().map(|f| std::fs::read_to_string(f).expect("backup file")).collect();
        assert!(dump.contains("12345678901234567890.0123456789"), "exact values reach the backup");
        assert!(dump.to_uppercase().contains("CREATE TABLE"), "the structure is included");
        assert_backup_can_be_restored(&state, &cfg, &files).await;

        // Editing a connected profile must take effect: the old pool may not be reused.
        execute_sql(
            state.clone(),
            cfg.id.clone(),
            "postgres".into(),
            None,
            "CREATE ROLE auditor LOGIN".into(),
            None,
            CancellationToken::new(),
        )
        .await
        .expect("create role");
        cfg.username = "auditor".into();
        save_connection(state.clone(), cfg.clone()).await.expect("save edited profile");
        assert_eq!(scalar(&state, &cfg, "postgres", "SELECT current_user::text").await, serde_json::json!("auditor"));

        // A cancelled statement must stop on the server, not only in the window.
        let cancel = CancellationToken::new();
        let (s, id, token) = (state.clone(), cfg.id.clone(), cancel.clone());
        let running = tokio::spawn(async move {
            execute_sql(s, id, "postgres".into(), None, "SELECT pg_sleep(30)".into(), None, token).await
        });
        tokio::time::sleep(Duration::from_millis(500)).await;
        cancel.cancel();
        let cancelled = tokio::time::timeout(Duration::from_secs(5), running).await.expect("returns promptly");
        assert!(cancelled.expect("join").is_err());
        tokio::time::sleep(Duration::from_millis(300)).await;
        let still_running =
            "SELECT COUNT(*) FROM pg_stat_activity WHERE state = 'active' AND query LIKE 'SELECT pg_sleep%'";
        let left = scalar(&state, &cfg, "postgres", still_running).await;
        assert!(left == serde_json::json!(0) || left == serde_json::json!("0"), "still running: {left}");
    });
    rt.block_on(task).expect("task");
}

/// Runs the generated script and compares again: nothing may be left out, and nothing invented.
async fn assert_structure_sync_is_complete(state: Arc<AppState>, base: &ConnectionConfig) {
    let run = |sql: &str| {
        execute_multi_sql(
            state.clone(),
            base.id.clone(),
            "postgres".into(),
            None,
            sql.to_string(),
            None,
            CancellationToken::new(),
        )
    };
    let made = run("CREATE SCHEMA sync_a; CREATE SCHEMA sync_b;
        CREATE TABLE sync_a.owner (id integer PRIMARY KEY, name text NOT NULL);
        CREATE TABLE sync_a.pet (id integer PRIMARY KEY, owner_id integer REFERENCES sync_a.owner (id), tag text);
        CREATE INDEX pet_tag ON sync_a.pet (tag);
        CREATE VIEW sync_a.tagged AS SELECT id FROM sync_a.pet WHERE tag IS NOT NULL;
        CREATE TABLE sync_b.owner (id integer PRIMARY KEY);
        CREATE TABLE sync_b.pet (id integer PRIMARY KEY, owner_id integer, tag text);")
    .await
    .unwrap();
    assert_eq!(failed_statement(&made), None);
    // DBX adds advice about a setting that only its own app has.
    let (_, message) = failed_statement(&run("SELECT 1; SELECT * FROM nowhere").await.unwrap()).expect("a failure");
    assert!(message.contains("nowhere") && !message.contains("diagnostics"), "{message}");

    let mut sides = Vec::new();
    for schema in ["sync_a", "sync_b"] {
        let mut cfg = base.clone();
        cfg.default_schema = Some(schema.into());
        sides.push(cfg);
    }
    let compare = || compare_schemas(state.clone(), sides[0].clone(), sides[1].clone());
    let diff = compare().await.unwrap();
    let statements = dbx_sql::sql::split_sql_statements(&diff.sync_sql);
    let done =
        deploy_schema_diff(state.clone(), base.id.clone(), "postgres".into(), statements, Some("sync_b".into()), true)
            .await;
    assert_eq!(done.status, "committed", "{:?}\n{}", done.error, diff.sync_sql);

    let again = compare().await.unwrap();
    assert!(again.sync_sql.trim().is_empty(), "left after synchronizing:\n{}", again.sync_sql);
    let structure =
        load_table_structure(state.clone(), base.id.clone(), "postgres".into(), "sync_b".into(), "pet".into())
            .await
            .unwrap();
    assert!(structure.problems.is_empty(), "{:?}", structure.problems);
    assert!(structure.indexes.iter().any(|index| index.name == "pet_tag"));
    assert_eq!(structure.foreign_keys[0].ref_table, "owner");

    // A copy has the rows and the indexes, also with an identity and a generated column.
    let made = run("CREATE TABLE sync_a.numbered (id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY, n integer,
            twice integer GENERATED ALWAYS AS (n * 2) STORED);
        CREATE INDEX numbered_n ON sync_a.numbered (n);
        INSERT INTO sync_a.numbered (n) VALUES (4), (5);")
    .await
    .unwrap();
    assert_eq!(failed_statement(&made), None);
    for (target, with_data, rows) in [("numbered_copy", true, 2), ("numbered_empty", false, 0)] {
        let (schema, source) = (Some("sync_a".into()), "numbered".into());
        duplicate_table(state.clone(), base.clone(), "postgres".into(), schema, source, target.into(), with_data)
            .await
            .unwrap();
        let count = run(&format!("SELECT count(*), coalesce(sum(twice), 0) FROM sync_a.{target};")).await.unwrap();
        assert_eq!(
            count[0].result.rows[0],
            [serde_json::json!(rows), serde_json::json!(if with_data { 18 } else { 0 })]
        );
        let indexes = list_indexes(state.clone(), base.id.clone(), "postgres".into(), "sync_a".into(), target.into())
            .await
            .unwrap();
        assert_eq!(indexes.len(), 2, "{indexes:?}");
    }

    // A structure that cannot be read is an error, not an empty one.
    let mut gone = sides[0].clone();
    gone.database = Some("no_such_database".into());
    assert!(compare_schemas(state.clone(), gone, sides[1].clone()).await.is_err());
}

/// Restores the files into an empty database and compares every table with its source.
async fn assert_backup_can_be_restored(state: &Arc<AppState>, cfg: &ConnectionConfig, files: &[String]) {
    let run = |database: &str, sql: &str| {
        let (state, id, database, sql) = (state.clone(), cfg.id.clone(), database.to_string(), sql.to_string());
        async move { execute_sql(state, id, database, None, sql, None, CancellationToken::new()).await }
    };
    let restore = |database: &str, file: &str, cancel: CancellationToken| {
        let (state, id, database, file) = (state.clone(), cfg.id.clone(), database.to_string(), PathBuf::from(file));
        async move { import_sql_file(state, id, database, None, file, cancel).await }
    };
    run("postgres", "CREATE DATABASE restored").await.expect("empty database");
    for file in files {
        let summary = restore("restored", file, CancellationToken::new()).await.expect("restore");
        assert!(summary.contains("Statements executed"), "{summary}");
    }
    let tables = "SELECT table_schema || '.' || table_name FROM information_schema.tables \
                  WHERE table_type = 'BASE TABLE' AND table_schema NOT IN ('pg_catalog', 'information_schema') ORDER BY 1";
    let source = run("postgres", tables).await.expect("tables").rows;
    assert!(!source.is_empty());
    assert_eq!(run("restored", tables).await.expect("tables").rows, source, "every table is back");
    for table in source {
        let name = table[0].as_str().expect("name").replace('.', "\".\"");
        let rows = format!("SELECT t::text FROM \"{name}\" t ORDER BY 1");
        let before = run("postgres", &rows).await.expect("source rows").rows;
        assert_eq!(run("restored", &rows).await.expect("restored rows").rows, before, "{name}");
    }

    // A second run meets existing tables: an error that says how far it came, never a silent success.
    let error = restore("restored", &files[0], CancellationToken::new()).await.expect_err("the tables exist");
    assert!(error.contains("Statements that ran before"), "{error}");
    let stopped = CancellationToken::new();
    stopped.cancel();
    assert!(restore("restored", &files[0], stopped).await.is_err(), "a cancelled file is not a success");
}

fn run_tool(program: &str, args: &[&str]) {
    let status = Command::new(program).args(args).stdout(Stdio::null()).stderr(Stdio::null()).status();
    assert!(status.unwrap_or_else(|e| panic!("{program}: {e}")).success(), "{program} {args:?}");
}

/// Two authorities (`ca`, `other_ca`) and, signed by the first, a server certificate (`db`),
/// one issued for another host (`misnamed`) and one for a client (`client`).
fn make_certificates(dir: &Path) {
    let at = |name: String| dir.join(name).to_string_lossy().into_owned();
    let new_key = ["-newkey", "rsa:2048", "-nodes", "-keyout"];
    // The defaults of an installed openssl.cnf differ, and some do not mark an authority as one.
    let config = at("req.cnf".into());
    std::fs::write(
        &config,
        "[req]\ndistinguished_name=name\nx509_extensions=ca\n[name]\n[ca]\nbasicConstraints=critical,CA:TRUE\n",
    )
    .expect("openssl settings");
    for name in ["ca", "other_ca"] {
        let (key, cert, subject) = (at(format!("{name}.key")), at(format!("{name}.pem")), format!("/CN={name}"));
        let mut args = vec!["req", "-config", &config, "-x509"];
        args.extend(new_key);
        args.extend([key.as_str(), "-days", "2", "-out", &cert, "-subj", &subject]);
        run_tool("openssl", &args);
    }
    for (name, hosts) in
        [("db", "DNS:localhost,IP:127.0.0.1"), ("misnamed", "DNS:elsewhere.test"), ("client", "DNS:client.test")]
    {
        let [key, request, cert, extensions] = ["key", "csr", "pem", "ext"].map(|kind| at(format!("{name}.{kind}")));
        std::fs::write(&extensions, format!("subjectAltName={hosts}\nbasicConstraints=CA:FALSE\n"))
            .expect("extensions");
        let mut args = vec!["req", "-config", &config];
        args.extend(new_key);
        args.extend([key.as_str(), "-out", &request, "-subj", "/CN=synthetic"]);
        run_tool("openssl", &args);
        let (ca, ca_key) = (at("ca.pem".into()), at("ca.key".into()));
        let mut args = vec!["x509", "-req", "-days", "2", "-in", &request, "-CA", &ca, "-CAkey", &ca_key];
        args.extend(["-CAcreateserial", "-extfile", &extensions, "-out", &cert]);
        run_tool("openssl", &args);
    }
}

/// What the connection form stores for a certificate check and its files.
fn with_tls(cfg: &ConnectionConfig, check: CertificateCheck, dir: &Path, files: [&str; 3]) -> ConnectionConfig {
    let files = files.map(|name| if name.is_empty() { String::new() } else { dir.join(name).display().to_string() });
    let params = check.apply(cfg.db_type, cfg.url_params.as_deref());
    let mut cfg = cfg.clone();
    cfg.id = format!("{check:?}-{}", files.join("-"));
    cfg.ssl = true;
    cfg.url_params = with_certificate_files(cfg.db_type, params.as_deref(), files.each_ref().map(String::as_str));
    [cfg.ca_cert_path, cfg.client_cert_path, cfg.client_key_path] = files;
    cfg
}

async fn try_connect(state: &Arc<AppState>, cfg: ConnectionConfig) -> Result<(), String> {
    save_connection(state.clone(), cfg.clone()).await.expect("save");
    connect_connection(state.clone(), cfg).await.map(|_| ())
}

/// `trusted` and `misnamed` are the same server with a right certificate and with one issued
/// for another host. Each check must refuse exactly what it promises to.
async fn assert_certificates_are_checked(
    state: &Arc<AppState>,
    trusted: &ConnectionConfig,
    misnamed: &ConnectionConfig,
    dir: &Path,
) {
    use CertificateCheck::{Authority, Identity, None as Unchecked};
    let client = |ca: &'static str| [ca, "client.pem", "client.key"];
    let connect = async |cfg, check, files| try_connect(state, with_tls(cfg, check, dir, files)).await;
    connect(trusted, Unchecked, client("")).await.expect("encrypted, not checked");
    connect(misnamed, Unchecked, client("")).await.expect("encrypted, not checked");
    connect(trusted, Unchecked, [""; 3]).await.expect_err("the server asks for a client certificate");
    for &check in CertificateCheck::choices(trusted.db_type) {
        if check == Unchecked {
            continue;
        }
        connect(trusted, check, client("ca.pem")).await.unwrap_or_else(|e| panic!("{check:?}: {e}"));
        connect(trusted, check, client("other_ca.pem")).await.expect_err("a certificate from another authority");
        connect(trusted, check, client("")).await.expect_err("an authority nobody trusts");
    }
    connect(misnamed, Identity, client("ca.pem")).await.expect_err("a certificate for another host");
    if CertificateCheck::choices(trusted.db_type).contains(&Authority) {
        connect(misnamed, Authority, client("ca.pem")).await.expect("only the authority is checked");
    }
}

#[test]
fn redis_certificates_are_checked() {
    let redis = find_program("redis-server").expect("redis-server binary on PATH");
    ensure_dialects_registered();
    let tmp = TempDir::new().expect("temp dir");
    make_certificates(tmp.path());
    let at = |name: String| tmp.path().join(name).to_string_lossy().into_owned();
    let start = |name: &str| {
        let port = reserve_free_port();
        let child = Command::new(&redis)
            .args(["--port", "0", "--tls-port", &port.to_string(), "--bind", "127.0.0.1", "--save", ""])
            .args(["--tls-cert-file", &at(format!("{name}.pem")), "--tls-key-file", &at(format!("{name}.key"))])
            .args(["--tls-ca-cert-file", &at("ca.pem".into()), "--tls-auth-clients", "yes"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn redis-server");
        let guard = ServerGuard(child);
        wait_for_tcp(port, "Redis with TLS");
        let mut cfg = default_connection_config(DatabaseType::Redis, name);
        (cfg.host, cfg.port) = ("127.0.0.1".into(), port);
        (guard, cfg)
    };
    let ((_trusted, trusted), (_misnamed, misnamed)) = (start("db"), start("misnamed"));
    let state = open_test_state(tmp.path());
    let dir = tmp.path().to_path_buf();
    let rt = DbRuntime::new().expect("DbRuntime");
    let task = rt.handle().spawn(async move {
        assert_certificates_are_checked(&state.await, &trusted, &misnamed, &dir).await;
    });
    rt.block_on(task).expect("task");
}

#[test]
#[ignore = "needs MariaDB server binaries (set THOPTERA_TEST_MYSQL_BIN)"]
fn mariadb_certificates_are_checked() {
    ensure_dialects_registered();
    let tmp = TempDir::new().expect("temp dir");
    make_certificates(tmp.path());
    let start = |name: &str| {
        let dir = tmp.path().join(format!("server-{name}"));
        std::fs::create_dir(&dir).expect("server directory");
        let option = |key: &str, file: String| format!("--ssl-{key}={}", tmp.path().join(file).display());
        let options = [
            option("cert", format!("{name}.pem")),
            option("key", format!("{name}.key")),
            option("ca", "ca.pem".into()),
        ];
        let (guard, port) = start_mariadb(&dir, " REQUIRE X509", &options);
        let mut cfg = default_connection_config(DatabaseType::Mysql, name);
        (cfg.host, cfg.port) = ("127.0.0.1".into(), port);
        (cfg.username, cfg.password) = ("app".into(), "synthetic".into());
        cfg.database = Some("shop".into());
        (guard, cfg)
    };
    let ((_trusted, trusted), (_misnamed, misnamed)) = (start("db"), start("misnamed"));
    let state = open_test_state(tmp.path());
    let dir = tmp.path().to_path_buf();
    let rt = DbRuntime::new().expect("DbRuntime");
    let task = rt.handle().spawn(async move {
        assert_certificates_are_checked(&state.await, &trusted, &misnamed, &dir).await;
    });
    rt.block_on(task).expect("task");
}

/// An HTTP proxy that knows only `CONNECT` and asks for `credentials`. Counts the tunnels it opened.
async fn start_http_proxy(credentials: &'static str) -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let opened = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = opened.clone();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let count = count.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    let Ok(byte) = client.read_u8().await else { return };
                    head.push(byte);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let target = head.strip_prefix("CONNECT ").and_then(|rest| rest.split(' ').next()).unwrap_or_default();
                if !head.contains(credentials) {
                    let _ = client.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n").await;
                    return;
                }
                let mut server = tokio::net::TcpStream::connect(target).await.expect("the target");
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await;
                let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
            });
        }
    });
    (port, opened)
}

/// A SOCKS5 proxy (RFC 1928) that lets nobody in without `credentials` (RFC 1929).
async fn start_socks_proxy(credentials: (&'static str, &'static str)) -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let opened = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = opened.clone();
    async fn field(client: &mut tokio::net::TcpStream) -> std::io::Result<Vec<u8>> {
        let mut bytes = vec![0; client.read_u8().await?.into()];
        client.read_exact(&mut bytes).await?;
        Ok(bytes)
    }
    let serve = move |mut client: tokio::net::TcpStream, count: Arc<std::sync::atomic::AtomicUsize>| async move {
        const REFUSED: std::io::ErrorKind = std::io::ErrorKind::PermissionDenied;
        if client.read_u8().await? != 5 || !field(&mut client).await?.contains(&2) {
            client.write_all(&[5, 0xff]).await?;
            return Err(REFUSED.into());
        }
        client.write_all(&[5, 2]).await?;
        client.read_u8().await?;
        let (user, password) = (field(&mut client).await?, field(&mut client).await?);
        if (user.as_slice(), password.as_slice()) != (credentials.0.as_bytes(), credentials.1.as_bytes()) {
            client.write_all(&[1, 1]).await?;
            return Err(REFUSED.into());
        }
        client.write_all(&[1, 0]).await?;
        let mut request = [0; 4];
        client.read_exact(&mut request).await?;
        assert_eq!(request[..2], [5, 1], "a CONNECT request");
        let host = match request[3] {
            1 => std::net::Ipv4Addr::from(client.read_u32().await?).to_string(),
            3 => String::from_utf8(field(&mut client).await?).expect("a host name"),
            kind => panic!("address type {kind}"),
        };
        let target = client.read_u16().await?;
        let mut server = tokio::net::TcpStream::connect((host, target)).await?;
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        tokio::io::copy_bidirectional(&mut client, &mut server).await.map(drop)
    };
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            tokio::spawn(serve(client, count.clone()));
        }
    });
    (port, opened)
}

/// PostgreSQL behind an SSH server and with TLS, both real. An unknown server key needs the
/// user's consent, is remembered, and a changed one is refused; a certificate from another
/// authority is refused.
#[test]
#[ignore = "needs sshd, ssh-keygen and openssl"]
fn postgres_through_ssh_and_tls() {
    use dbx_core::db::ssh_prompt::{SshPromptAnswer, clear_ssh_prompt_gateway, install_ssh_prompt_gateway};
    use dbx_core::models::connection::{ProxyTunnelConfig, ProxyType, SshTunnelConfig, TransportLayerConfig};
    use std::sync::atomic::Ordering;

    let pg_bin = find_postgres_bin().expect("PostgreSQL server binaries");
    ensure_dialects_registered();
    let tmp = TempDir::new().expect("temp dir");
    let at = |name: &str| tmp.path().join(name).to_string_lossy().into_owned();
    for name in ["host_key", "new_host_key", "user_key"] {
        run_tool("ssh-keygen", &["-q", "-t", "ed25519", "-N", "", "-f", &at(name)]);
    }
    make_certificates(tmp.path());

    let data = tmp.path().join("pgdata");
    let pg_ctl = pg_bin.join("pg_ctl");
    let port = reserve_free_port();
    run_tool(
        &pg_bin.join("initdb").to_string_lossy(),
        &["-D", &at("pgdata"), "-U", "postgres", "-A", "trust", "--no-sync"],
    );
    let options = format!(
        "-p {port} -k {} -F -c ssl=on -c ssl_cert_file={} -c ssl_key_file={}",
        tmp.path().display(),
        at("db.pem"),
        at("db.key")
    );
    run_tool(&pg_ctl.to_string_lossy(), &["-D", &at("pgdata"), "-l", &at("pg.log"), "-o", &options, "start"]);
    let _guard = PgGuard { pg_ctl: &pg_ctl, data_dir: &data };
    wait_for_tcp(port, "PostgreSQL");

    let ssh_port = reserve_free_port();
    let dir = tmp.path().to_path_buf();
    let sshd = move |key: &str| {
        let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let (listen, host_key) = (format!("ListenAddress 127.0.0.1:{ssh_port}"), format!("HostKey {}", at(key)));
        let keys = format!("AuthorizedKeysFile {}", at("user_key.pub"));
        let pid = format!("PidFile {}", at("sshd.pid"));
        let settings = [listen, host_key, keys, pid, "StrictModes no".into(), "UsePAM no".into()];
        let mut command = Command::new("/usr/sbin/sshd");
        command.args(["-D", "-f", "/dev/null"]).stderr(Stdio::null());
        for setting in &settings {
            command.args(["-o", setting]);
        }
        let child = ServerGuard(command.spawn().expect("start sshd"));
        wait_for_tcp(ssh_port, "sshd");
        child
    };
    let server = sshd("host_key");

    let user = String::from_utf8(Command::new("id").arg("-un").output().expect("id").stdout).expect("user name");
    let mut cfg = default_connection_config(DatabaseType::Postgres, "Behind SSH");
    cfg.host = "127.0.0.1".into();
    cfg.port = port;
    cfg.username = "postgres".into();
    cfg.database = Some("postgres".into());
    let tls = ConnectionConfig {
        id: "tls".into(),
        ssl: true,
        ca_cert_path: at("ca.pem"),
        // What the connection form stores for "Verify CA and host".
        url_params: with_certificate_files(
            DatabaseType::Postgres,
            CertificateCheck::Identity.apply(DatabaseType::Postgres, None).as_deref(),
            [&at("ca.pem"), "", ""],
        ),
        ..cfg.clone()
    };
    let wrong_ca = ConnectionConfig {
        id: "wrong-ca".into(),
        url_params: with_certificate_files(
            DatabaseType::Postgres,
            tls.url_params.as_deref(),
            [&at("other_ca.pem"), "", ""],
        ),
        ..tls.clone()
    };
    let mut layer: SshTunnelConfig = serde_json::from_value(serde_json::json!({})).expect("defaults");
    layer.enabled = true;
    (layer.host, layer.port, layer.user) = ("127.0.0.1".into(), ssh_port, user.trim().into());
    layer.key_path = at("user_key");
    cfg.transport_layers = vec![TransportLayerConfig::Ssh(layer)];

    let state = open_test_state(tmp.path());
    let rt = DbRuntime::new().expect("DbRuntime");
    let task = rt.handle().spawn(async move {
        let state = state.await;
        let connect = |cfg: ConnectionConfig| {
            let state = state.clone();
            async move {
                save_connection(state.clone(), cfg.clone()).await.expect("save");
                connect_connection(state, cfg).await
            }
        };
        connect(tls.clone()).await.expect("TLS with the right authority");
        let encrypted = "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()";
        assert_eq!(scalar(&state, &tls, "postgres", encrypted).await, serde_json::json!(true));
        connect(wrong_ca).await.expect_err("a certificate from another authority");

        let http = start_http_proxy("Basic b3BzOnByMHh5").await;
        let socks = start_socks_proxy(("ops", "pr0xy")).await;
        for (kind, (proxy_port, tunnels)) in [(ProxyType::Http, http), (ProxyType::Socks5, socks)] {
            let through_proxy = |password: &str| {
                let mut layer: ProxyTunnelConfig = serde_json::from_value(serde_json::json!({})).expect("defaults");
                (layer.enabled, layer.proxy_type) = (true, kind);
                (layer.host, layer.port) = ("127.0.0.1".into(), proxy_port);
                (layer.username, layer.password) = ("ops".into(), password.into());
                let layers = vec![TransportLayerConfig::Proxy(layer)];
                ConnectionConfig { id: format!("{kind:?}-{password}"), transport_layers: layers, ..cfg.clone() }
            };
            connect(through_proxy("wrong")).await.expect_err("the proxy refuses this password");
            assert_eq!(tunnels.load(Ordering::SeqCst), 0, "{kind:?}");
            connect(through_proxy("pr0xy")).await.expect("through the proxy");
            assert!(tunnels.load(Ordering::SeqCst) > 0, "the traffic did not go through the {kind:?} proxy");
        }

        clear_ssh_prompt_gateway();
        connect(cfg.clone()).await.expect_err("nobody confirmed the server key");
        let (tx, mut prompts) = tokio::sync::mpsc::channel(4);
        install_ssh_prompt_gateway(tx);
        let user = tokio::spawn(async move {
            let prompt = prompts.recv().await.expect("the engine asks");
            assert!(prompt.request.fingerprint.is_some_and(|f| f.starts_with("SHA256:")));
            prompt.responder.send(SshPromptAnswer::Accept { remember: true }).expect("waiting");
        });
        connect(cfg.clone()).await.expect("through SSH");
        user.await.expect("answered");
        assert_eq!(scalar(&state, &cfg, "postgres", "SELECT current_user::text").await, serde_json::json!("postgres"));

        clear_ssh_prompt_gateway();
        let again = ConnectionConfig { id: "again".into(), ..cfg.clone() };
        connect(again).await.expect("the key is remembered");

        drop(server);
        let _changed = sshd("new_host_key");
        let changed = ConnectionConfig { id: "changed".into(), ..cfg };
        connect(changed).await.expect_err("a changed key must not be trusted silently");
    });
    rt.block_on(task).expect("task");
}

/// A file with a byte order mark, blank cells, quoted line breaks, exact amounts and codes
/// with leading zeros, first into a new table and then into it again with other headings.
/// Renamed, swapped and left-out columns, into new and existing tables.
async fn assert_columns_are_mapped(state: &Arc<AppState>, source: &TransferEndpoint, target: &TransferEndpoint) {
    let run = async |at: &TransferEndpoint, sql: &str| {
        let schema = Some(at.schema.clone()).filter(|s| !s.is_empty());
        let (id, database) = (at.connection_id.clone(), at.database.clone());
        execute_multi_sql(state.clone(), id, database, schema, sql.into(), None, CancellationToken::new())
            .await
            .expect("sql")
    };
    let copy = async |from: &TransferEndpoint, to: &TransferEndpoint, table: &str, replace, names: &[(&str, &str)]| {
        let names = names.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let mapping = HashMap::from([(table.to_string(), names)]);
        run_database_transfer(state.clone(), from.clone(), to.clone(), vec![table.into()], replace, mapping).await
    };
    let rows = async |sql: &str| {
        let done = execute_sql(
            state.clone(),
            target.connection_id.clone(),
            target.database.clone(),
            None,
            sql.into(),
            None,
            CancellationToken::new(),
        );
        serde_json::json!(done.await.expect("rows").rows)
    };
    run(
        source,
        "CREATE TABLE parts (id INTEGER PRIMARY KEY, sku TEXT NOT NULL, note TEXT, secret TEXT);
         INSERT INTO parts VALUES (1, 'P-1', 'first', 'x'), (2, 'P-2', NULL, 'y');
         CREATE TABLE swapped (a TEXT, b TEXT); INSERT INTO swapped VALUES ('was a', 'was b');",
    )
    .await;
    run(target, "CREATE TABLE app.swapped (a TEXT, b TEXT); CREATE SCHEMA mapped;").await;

    // A new table: one column renamed, one left out.
    let done = copy(source, target, "parts", false, &[("sku", "Part Code"), ("secret", "")]).await.expect("new table");
    assert_eq!(done.rows_transferred, 2);
    let found = rows("SELECT * FROM app.parts ORDER BY id").await;
    assert_eq!(found, serde_json::json!([[1, "P-1", "first"], [2, "P-2", null]]));
    let listed =
        load_transfer_columns(state.clone(), target.clone(), None, vec!["parts".into()]).await.expect("columns");
    let names: Vec<_> = listed[0].source.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "Part Code", "note"]);
    assert!(listed[0].source[0].is_primary_key);

    // An existing table that also has the source names: the chosen names win.
    copy(source, target, "swapped", false, &[("a", "b"), ("b", "a")]).await.expect("swapped");
    assert_eq!(rows("SELECT a, b FROM app.swapped").await, serde_json::json!([["was b", "was a"]]));

    // PostgreSQL to PostgreSQL uses COPY.
    let mapped = TransferEndpoint { schema: "mapped".into(), ..target.clone() };
    copy(target, &mapped, "parts", false, &[("Part Code", "sku"), ("note", "")]).await.expect("copy");
    assert_eq!(rows("SELECT id, sku FROM mapped.parts ORDER BY id").await, serde_json::json!([[1, "P-1"], [2, "P-2"]]));

    // A mapping that does not fit must not empty the target first.
    for wrong in [("a", "missing"), ("a", "b"), ("gone", "a")] {
        assert!(copy(source, target, "swapped", true, &[wrong]).await.is_err(), "{wrong:?}");
    }
    assert_eq!(rows("SELECT COUNT(*) FROM app.swapped").await, serde_json::json!([[1]]));

    let both = load_transfer_columns(
        state.clone(),
        source.clone(),
        Some(target.clone()),
        vec!["swapped".into(), "parts".into()],
    );
    let both = both.await.expect("both sides");
    assert_eq!(both[0].target.as_ref().map(Vec::len), Some(2));
    assert_eq!(both[1].source.len(), 4);
}

async fn assert_import_keeps_values(
    state: &Arc<AppState>,
    cfg: &ConnectionConfig,
    database: &str,
    schema: &str,
    dir: &Path,
) {
    use serde_json::json;
    let target = TransferEndpoint { connection_id: cfg.id.clone(), database: database.into(), schema: schema.into() };
    let first = dir.join("first.csv");
    std::fs::write(
        &first,
        "\u{feff}id,amount,zip,due,note\n1,1234567890123456.78,00731,2024-02-29,\"two\nlines, \"\"quoted\"\"\"\n2,,40115,,\n",
    )
    .expect("write csv");
    let plan = plan_import(state.clone(), target.clone(), "imported".into(), first).await.expect("plan");
    assert!(!plan.table_exists);
    let types: Vec<_> = plan.columns.iter().map(|c| (c.source.as_str(), c.data_type.as_str())).collect();
    assert_eq!(types, [("id", "BIGINT"), ("amount", "NUMERIC"), ("zip", "TEXT"), ("due", "DATE"), ("note", "TEXT")]);
    let ddl = plan.create_table_sql().expect("ddl").expect("a new table");
    assert!(ddl.contains("\"amount\" NUMERIC"), "{ddl}");
    assert_eq!(run_import(state.clone(), plan).await.expect("import").rows_imported, 2);
    let value = |sql: &'static str| scalar(state, cfg, database, sql);
    assert_eq!(value("SELECT amount::text FROM imported WHERE id = 1").await, json!("1234567890123456.78"));
    assert_eq!(value("SELECT zip FROM imported WHERE id = 1").await, json!("00731"));
    assert_eq!(value("SELECT note FROM imported WHERE id = 1").await, json!("two\nlines, \"quoted\""));
    assert_eq!(value("SELECT (amount IS NULL AND due IS NULL)::text FROM imported WHERE id = 2").await, json!("true"));

    let second = dir.join("second.csv");
    std::fs::write(&second, "ZIP,Id,Unknown\n00100,3,ignored\n").expect("write csv");
    let plan = plan_import(state.clone(), target, "imported".into(), second).await.expect("plan");
    assert!(plan.table_exists && plan.create_table_sql() == Ok(None));
    let mapped: Vec<_> = plan.columns.iter().map(|c| c.target.as_str()).collect();
    assert_eq!(mapped, ["zip", "id", ""], "headings match without regard to case; unknown ones are left out");
    assert_eq!(run_import(state.clone(), plan).await.expect("append").rows_imported, 1);
    assert_eq!(value("SELECT zip FROM imported WHERE id = 3").await, json!("00100"));
}

/// A table with more rows than one page goes out in every format, and comes back the same.
async fn assert_files_go_out_and_in(
    state: &Arc<AppState>,
    cfg: &ConnectionConfig,
    database: &str,
    schema: &str,
    dir: &Path,
) {
    let place = |table: &str, filter: &str| {
        Rows::Statement(Box::new(Statement::table(cfg.clone(), database.into(), schema.into(), table, filter)))
    };
    let export = async |rows: Rows, format: FileFormat, name: &str| {
        let options = ExportOptions { format, null_text: "\\N".into(), table: "gone_out".into(), ..Default::default() };
        let path = dir.join(format!("{name}.{}", format.extension()));
        let done = export_rows(state.clone(), rows, options, path.clone(), |_| {}, CancellationToken::new());
        done.await.map(|done| (done.rows, path))
    };
    let postgres = cfg.db_type == DatabaseType::Postgres;
    let create = |name: &str| {
        let time = if postgres { "TIMESTAMP(6)" } else { "DATETIME(6)" };
        format!("CREATE TABLE {name} (id BIGINT PRIMARY KEY, price DECIMAL(30,10), note TEXT, day DATE, moment {time})")
    };
    let numbers = if postgres {
        "generate_series(1, 5000) AS n(i)".to_string()
    } else {
        let digit = "(SELECT 0 d UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 \
                      UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9)";
        format!(
            "(SELECT a.d + 10 * b.d + 100 * c.d + 1000 * e.d + 1 AS i FROM {digit} a, {digit} b, {digit} c, {digit} e \
             WHERE e.d < 5) AS n"
        )
    };
    let setup = format!(
        "{}; {}; INSERT INTO gone_out SELECT i, i + 0.0000000001, concat('row ', i), DATE '2024-02-29', NULL FROM {numbers}; \
         INSERT INTO gone_out VALUES (9007199254740993, 12345678901234567890.0123456789, \
         'a;b,\t\"c\" | ''d'' ☂', NULL, '2026-12-31 23:59:59.123456'), (9007199254740994, NULL, '', NULL, NULL), \
         (9007199254740995, -0.5, NULL, NULL, NULL)",
        create("gone_out"),
        create("come_back")
    );
    assert_eq!(failed_statement(&run_all(state, cfg, database, &setup).await), None);
    let sums = async |table: &str| {
        let sql = format!(
            "SELECT count(*), sum(id), sum(price), count(note), count(DISTINCT note), count(day), count(moment), \
             min(CASE WHEN id = 9007199254740993 THEN note END), min(CASE WHEN id = 9007199254740994 THEN note END), \
             max(moment) FROM {table}"
        );
        let found = run_all(state, cfg, database, &sql).await;
        assert_eq!(failed_statement(&found), None);
        found[0].result.rows[0].iter().map(cell_text).collect::<Vec<_>>()
    };
    let expected = sums("gone_out").await;
    assert_eq!(expected[0], "5003");
    for format in [FileFormat::Csv, FileFormat::Tsv, FileFormat::Json, FileFormat::JsonLines, FileFormat::Xlsx] {
        let (rows, path) = export(place("gone_out", ""), format, "all").await.expect(format.title());
        assert_eq!(rows, 5003, "{format:?}");
        let target =
            TransferEndpoint { connection_id: cfg.id.clone(), database: database.into(), schema: schema.into() };
        let settings = ImportSettings { empty_is_null: false, replace: true, ..Default::default() };
        let (plan, first) =
            plan_import_with(state.clone(), target, "come_back".into(), path, settings).await.expect("plan");
        assert!(plan.table_exists && plan.columns.iter().all(|column| column.source == column.target), "{plan:?}");
        assert_eq!(first.columns.len(), 5);
        let seen = std::sync::atomic::AtomicU64::new(0);
        let watch = |rows, _| seen.store(rows, std::sync::atomic::Ordering::SeqCst);
        let done = run_import_watched(state.clone(), plan, watch, CancellationToken::new()).await;
        assert_eq!(done.unwrap_or_else(|error| panic!("{format:?}: {error}")).rows_imported, 5003);
        assert!(seen.into_inner() > 0, "the progress is told");
        let mut back = sums("come_back").await;
        if format == FileFormat::Xlsx {
            // A workbook has no empty text beside an empty cell.
            back[3..5].clone_from_slice(&expected[3..5]);
            back[8].clone_from(&expected[8]);
        }
        assert_eq!(back, expected, "{format:?}");
    }
    let (_, script) = export(place("gone_out", ""), FileFormat::Sql, "script").await.expect("sql");
    assert_eq!(failed_statement(&run_all(state, cfg, database, "DELETE FROM gone_out").await), None);
    let place_of = Some(schema.to_string()).filter(|schema| !schema.is_empty());
    let run =
        import_sql_file(state.clone(), cfg.id.clone(), database.into(), place_of, script, CancellationToken::new());
    run.await.expect("the script runs");
    assert_eq!(sums("gone_out").await, expected);

    // Some rows and columns only, and a filter that ends in a comment.
    let Rows::Statement(some) = place("gone_out", "id <= 3 -- the first") else { unreachable!() };
    let some = Rows::Statement(Box::new(some.with_columns(&["note".into(), "id".into()])));
    let (rows, path) = export(some, FileFormat::Csv, "some").await.expect("some rows");
    let mut lines: Vec<_> = std::fs::read_to_string(path).expect("the file").lines().map(str::to_string).collect();
    lines.sort();
    assert_eq!((rows, lines.join("|").as_str()), (3, "note,id|row 1,1|row 2,2|row 3,3"));

    // A statement that fails, and one that is cancelled, leave nothing behind.
    let bad = export(place("gone_out", "missing = 1"), FileFormat::Csv, "bad").await;
    assert!(bad.is_err() && !dir.join("bad.csv").exists());
    let cancel = CancellationToken::new();
    cancel.cancel();
    let path = dir.join("stopped.csv");
    let stopped = export_rows(state.clone(), place("gone_out", ""), Default::default(), path.clone(), |_| {}, cancel);
    assert!(stopped.await.is_err() && !path.exists());
    let left = std::fs::read_dir(dir).expect("the folder").flatten();
    let left: Vec<_> = left.filter(|file| file.file_name().to_string_lossy().starts_with('.')).collect();
    assert!(left.is_empty(), "{left:?}");
    let drop = "DROP TABLE gone_out; DROP TABLE come_back";
    assert_eq!(failed_statement(&run_all(state, cfg, database, drop).await), None);
}

/// Opening a table in the designer must propose nothing, and changing one column must
/// leave every other column alone.
async fn assert_structure_round_trips(
    state: &Arc<AppState>,
    cfg: &ConnectionConfig,
    database: &str,
    schema: &str,
    create: &str,
    edited: &str,
    expected: &str,
) {
    let schema_arg = (!schema.is_empty()).then(|| schema.to_string());
    execute_multi_sql(
        state.clone(),
        cfg.id.clone(),
        database.into(),
        schema_arg,
        create.into(),
        None,
        CancellationToken::new(),
    )
    .await
    .expect("create table");
    let columns = get_columns(state.clone(), cfg.id.clone(), database.into(), schema.into(), "odd".into())
        .await
        .expect("columns");
    let mut drafts: Vec<_> =
        columns.into_iter().enumerate().map(|(ix, column)| column_draft(ix, column, cfg.db_type)).collect();
    let untouched = plan_column_changes(cfg.db_type, schema, "odd", drafts.clone()).sql;
    assert!(untouched.statements.is_empty(), "an unedited table must stay unedited: {:?}", untouched.statements);

    drafts.iter_mut().find(|c| c.name == edited).expect("edited column").is_nullable = true;
    let changed = plan_column_changes(cfg.db_type, schema, "odd", drafts).sql;
    let sql = changed.statements.join("\n");
    if cfg.db_type == DatabaseType::Sqlite {
        // SQLite cannot alter nullability in place; the planner must say so instead of guessing.
        assert!(!changed.warnings.is_empty() || sql.contains(expected), "{changed:?}");
        return;
    }
    assert!(sql.contains(expected), "{sql}");
    assert!(!sql.to_uppercase().contains("IDENTITY"), "other columns must not change: {sql}");
}

async fn run_all(
    state: &Arc<AppState>,
    cfg: &ConnectionConfig,
    database: &str,
    sql: &str,
) -> Vec<dbx_core::query::ExecuteMultiResult> {
    execute_multi_sql(state.clone(), cfg.id.clone(), database.into(), None, sql.into(), None, CancellationToken::new())
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
}

/// What the designer plans for indexes and foreign keys must be accepted by the server and
/// show up in its catalog, including keys over two columns and unique constraints.
async fn assert_columns_can_be_moved(state: &Arc<AppState>, cfg: &ConnectionConfig, database: &str) {
    let setup = "CREATE TABLE ordered (id BIGINT AUTO_INCREMENT PRIMARY KEY, code VARCHAR(8) NOT NULL DEFAULT 'x' \
                 COMMENT 'it''s', price DECIMAL(10,2) DEFAULT 1.5, feel ENUM('ok','it''s') NOT NULL DEFAULT 'ok'); \
                 INSERT INTO ordered (code, feel) VALUES ('a', 'it''s')";
    assert_eq!(failed_statement(&run_all(state, cfg, database, setup).await), None);
    let columns = || async {
        get_columns(state.clone(), cfg.id.clone(), database.into(), String::new(), "ordered".into())
            .await
            .expect("columns")
    };
    let before = columns().await;
    let mut drafts: Vec<_> =
        before.iter().cloned().enumerate().map(|(ix, column)| column_draft(ix, column, cfg.db_type)).collect();
    let last = drafts.pop().expect("four columns");
    drafts.insert(1, last);
    let plan = plan_table_changes(cfg.db_type, "", "ordered", drafts, Vec::new(), Vec::new()).sql;
    assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
    assert_eq!(plan.statements.len(), 1, "only the moved column is touched: {:?}", plan.statements);
    assert_eq!(failed_statement(&run_all(state, cfg, database, &plan.statements.join("\n")).await), None);
    let after = columns().await;
    assert_eq!(after.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["id", "feel", "code", "price"]);
    for column in &before {
        let moved = after.iter().find(|c| c.name == column.name).expect("still there");
        assert_eq!(serde_json::json!(moved), serde_json::json!(column), "nothing but the position changed");
    }
    assert_eq!(scalar(state, cfg, database, "SELECT feel FROM ordered").await, serde_json::json!("it's"));
}

async fn assert_keys_can_be_added_and_dropped(
    state: &Arc<AppState>,
    cfg: &ConnectionConfig,
    database: &str,
    schema: &str,
) {
    let setup = "CREATE TABLE parent (a INT NOT NULL, b INT NOT NULL, PRIMARY KEY (a, b)); \
                 CREATE TABLE child (id INT PRIMARY KEY, a INT, b INT, code VARCHAR(9), CONSTRAINT child_code UNIQUE (code))";
    assert_eq!(failed_statement(&run_all(state, cfg, database, setup).await), None);
    let args = || (state.clone(), cfg.id.clone(), database.to_string(), schema.to_string(), "child".to_string());
    let indexes = || async {
        let (s, id, db, sc, t) = args();
        list_indexes(s, id, db, sc, t).await.expect("indexes")
    };
    let foreign_keys = || async {
        let (s, id, db, sc, t) = args();
        foreign_key_groups(&list_foreign_keys(s, id, db, sc, t).await.expect("foreign keys"))
    };

    let mut key = foreign_key_groups(&[dbx_core::db::ForeignKeyInfo {
        name: "child_parent".into(),
        column: "a".into(),
        ref_schema: (!schema.is_empty()).then(|| schema.to_string()),
        ref_table: "parent".into(),
        ref_column: "a".into(),
        on_update: None,
        on_delete: Some("CASCADE".into()),
    }])
    .remove(0);
    (key.column, key.ref_column, key.original) = ("a, b".into(), "a, b".into(), None);
    let index = planned_index("new".into(), "child_a_code".into(), "a, code", true);
    let plan = plan_table_changes(cfg.db_type, schema, "child", Vec::new(), vec![index], vec![key]).sql;
    assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
    assert_eq!(failed_statement(&run_all(state, cfg, database, &plan.statements.join("\n")).await), None);
    let added = indexes().await.into_iter().find(|i| i.name == "child_a_code").expect("the index exists");
    assert!(added.is_unique && added.columns == ["a", "code"], "{added:?}");
    let keys = foreign_keys().await;
    assert_eq!(keys.len(), 1, "a key over two columns is one key: {keys:?}");
    assert_eq!((keys[0].column.as_str(), keys[0].on_delete.as_str()), ("a, b", "CASCADE"));

    // Changing both replaces them; what was not touched stays.
    let index = changed_index(&planned_existing(&added), "child_code_a".into(), "code, a", false).expect("complete");
    let mut key = keys[0].clone();
    (key.name, key.on_delete) = ("child_parent_2".into(), "SET NULL".into());
    let key = checked_foreign_key(key).expect("complete");
    let plan = plan_table_changes(cfg.db_type, schema, "child", Vec::new(), vec![index], vec![key]).sql;
    assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
    assert_eq!(failed_statement(&run_all(state, cfg, database, &plan.statements.join("\n")).await), None);
    let now = indexes().await;
    let changed = now.iter().find(|i| i.name == "child_code_a").expect("the changed index exists");
    assert!(!changed.is_unique && changed.columns == ["code", "a"], "{changed:?}");
    assert!(now.iter().all(|i| i.name != "child_a_code"), "the old index is gone");
    let keys = foreign_keys().await;
    assert_eq!(keys.len(), 1, "{keys:?}");
    assert_eq!((keys[0].name.as_str(), keys[0].column.as_str()), ("child_parent_2", "a, b"));
    assert_eq!(keys[0].on_delete, "SET NULL");

    // The foreign key goes first: MySQL needs an index as long as the key exists.
    let mut dropped = keys;
    dropped[0].marked_for_drop = true;
    let plan = plan_table_changes(cfg.db_type, schema, "child", Vec::new(), Vec::new(), dropped).sql;
    assert_eq!(failed_statement(&run_all(state, cfg, database, &plan.statements.join("\n")).await), None);
    for name in ["child_code_a", "child_code"] {
        let index = indexes().await.into_iter().find(|i| i.name == name).expect(name);
        let change = vec![IndexDraft::drop_existing(&index)];
        let plan = plan_table_changes(cfg.db_type, schema, "child", Vec::new(), change, Vec::new()).sql;
        assert_eq!(failed_statement(&run_all(state, cfg, database, &plan.statements.join("\n")).await), None, "{name}");
        assert!(indexes().await.iter().all(|i| i.name != name), "{name} is gone");
    }
    assert!(foreign_keys().await.is_empty());
}

/// Why the server refused `sql`. A lone statement fails as a whole, one of several in its result.
async fn refusal(state: &Arc<AppState>, cfg: &ConnectionConfig, database: &str, sql: &str) -> Option<String> {
    let (state, id, database) = (state.clone(), cfg.id.clone(), database.to_string());
    match execute_multi_sql(state, id, database, None, sql.into(), None, CancellationToken::new()).await {
        Ok(results) => failed_statement(&results).map(|failure| format!("{failure:?}")),
        Err(error) => Some(error.to_string()),
    }
}

/// Checks as the server lists them survive being read, changed under the same name and dropped.
async fn assert_checks_can_be_changed(state: &Arc<AppState>, cfg: &ConnectionConfig, database: &str, schema: &str) {
    let checks = || async {
        let (s, id) = (state.clone(), cfg.id.clone());
        let listed = list_constraints(s, id, database.to_string(), schema.to_string(), "priced".to_string()).await;
        listed.expect("constraints").into_iter().filter(|c| c.constraint_type == "CHECK").collect::<Vec<_>>()
    };
    let apply = |original: Option<&str>, target: Option<(&str, CheckCondition)>| {
        let change = CheckConstraintChange {
            original: original.map(str::to_string),
            target: target.map(|(name, condition)| CheckConstraintDraft { name: name.to_string(), condition }),
        };
        let sql =
            build_check_constraint_change_sql(cfg.db_type, schema, "priced", &change).expect("planned").join("\n");
        async move { refusal(state, cfg, database, &sql).await }
    };
    let setup = "CREATE TABLE priced (id INT PRIMARY KEY, price INT, note VARCHAR(20)); \
                 INSERT INTO priced VALUES (1, 5, 'a)b')";
    assert_eq!(failed_statement(&run_all(state, cfg, database, setup).await), None);

    let condition = parse_check_condition("price > 0 AND (note <> ')' OR note IS NULL)");
    assert_eq!(apply(None, Some(("priced_ok", condition))).await, None);
    let added = checks().await;
    assert_eq!(added.len(), 1, "{added:?}");
    // What the server made of the condition is accepted again, under the same name.
    let mut condition = parse_check_condition(&added[0].definition);
    condition.expression.push_str(" AND price < 10");
    assert_eq!(apply(Some("priced_ok"), Some(("priced_ok", condition))).await, None);
    for (price, accepted) in [(20, false), (0, false), (7, true)] {
        let insert = format!("INSERT INTO priced VALUES ({}, {price}, 'x')", price + 100);
        let failed = refusal(state, cfg, database, &insert).await;
        assert_eq!(failed.is_none(), accepted, "{price}: {failed:?}");
    }
    // A condition that existing rows break is refused, and the old check stays.
    let refused = apply(Some("priced_ok"), Some(("priced_ok", parse_check_condition("price > 6")))).await;
    assert!(refused.is_some(), "a row breaks the new condition");
    let kept = checks().await;
    assert!(kept.len() == 1 && kept[0].definition.contains("10"), "{kept:?}");

    assert_eq!(apply(Some("priced_ok"), None).await, None);
    assert!(checks().await.is_empty());
}

/// Triggers as the server lists them survive being read, changed under the same name and dropped.
async fn assert_triggers_can_be_changed(state: &Arc<AppState>, cfg: &ConnectionConfig, database: &str) {
    let run = async |sql: &str| {
        let results = run_all(state, cfg, database, sql).await;
        assert_eq!(failed_statement(&results), None, "{sql}");
    };
    let listed = async || {
        let list = list_table_triggers_core(state, &cfg.id, database, "", "watched").await;
        list.expect("triggers")
    };
    let named = async |name: &str| listed().await.into_iter().find(|t| t.name == name).expect("trigger");
    let change = async |original: Option<&TableTrigger>, target: Option<TableTrigger>| {
        let change = TriggerChange { original: original.cloned(), target };
        change_table_trigger_core(state, &cfg.id, database, "", "watched", &change).await
    };
    let body = |what: &str| {
        format!(
            "BEGIN\n  INSERT INTO seen (what) VALUES ('{what}; é');\n  INSERT INTO seen (what) VALUES (\"two\");\nEND"
        )
    };

    run("CREATE TABLE watched (id INT PRIMARY KEY); \
         CREATE TABLE seen (n INT AUTO_INCREMENT PRIMARY KEY, what VARCHAR(20)); \
         CREATE USER 'keeper'@'%'")
    .await;
    // `middle` belongs to another account and has its own SQL mode, and it was put between the others.
    for (name, order) in [("first", ""), ("last", ""), ("middle", "FOLLOWS first")] {
        let definer = if name == "middle" { "DEFINER='keeper'@'%' " } else { "" };
        let sql = format!(
            "CREATE {definer}TRIGGER {name} AFTER INSERT ON watched FOR EACH ROW {order} \
             INSERT INTO seen (what) VALUES ('{name}')"
        );
        run(&format!("SET SESSION sql_mode = 'NO_ZERO_DATE,NO_ENGINE_SUBSTITUTION'; {sql}")).await;
    }
    let before = listed().await;
    let order = |list: &[TableTrigger]| list.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
    assert_eq!(order(&before), ["first", "middle", "last"]);
    let old = named("middle").await;
    assert_eq!((old.definer.as_deref(), &old.fixed), (Some("keeper@%"), &None));
    assert_eq!((old.follows.as_deref(), old.precedes.as_deref()), (Some("first"), Some("last")));

    let edited = TableTrigger { source: body("new"), ..old.clone() };
    change(Some(&old), Some(edited.clone())).await.expect("changed");
    let mut expected = before.clone();
    expected[1] = edited.clone();
    assert_eq!(listed().await, expected, "only the body of one trigger is different");

    // The server refuses the statement: nothing happens to the trigger or its neighbours.
    let broken = TableTrigger { source: "INSERT INTO".into(), ..edited.clone() };
    let error = change(Some(&edited), Some(broken)).await.expect_err("refused");
    assert!(error.contains("was not changed"), "{error}");
    // Somebody else changed it since it was loaded.
    let error = change(Some(&old), Some(edited.clone())).await.expect_err("stale");
    assert!(error.contains("no longer as it was loaded"), "{error}");
    assert_eq!(listed().await, expected);

    // The last step fails after the old trigger is gone: the engine puts it back in its place.
    let request = TriggerChange {
        original: Some(edited.clone()),
        target: Some(TableTrigger { source: body("never"), ..edited.clone() }),
    };
    let plan = build_trigger_change(cfg.db_type, "", "watched", &request).expect("plan");
    let TriggerChangePlan::MysqlReplacement(mut plan) = plan else { panic!("{plan:?}") };
    plan.create_new = plan.create_new.replace("BEGIN", "BEGIN nonsense");
    let pool_key = state.get_or_create_pool(&cfg.id, Some(database)).await.expect("pool");
    let handle = state.pool_handle(&pool_key).await;
    let Some(PoolKind::Mysql(pool, _)) = handle.as_ref() else { panic!("a MySQL pool") };
    let error = replace_trigger(pool, database, "watched", &edited, &plan).await.expect_err("refused late");
    assert!(error.contains("is back as it was"), "{error}");
    assert_eq!(listed().await, expected);

    // Two neighbours changed one after the other, as one save of the designer does it.
    let last = named("last").await;
    let first = named("first").await;
    change(Some(&first), Some(TableTrigger { name: "zero".into(), ..first.clone() })).await.expect("renamed");
    change(Some(&edited), Some(TableTrigger { source: body("next"), ..edited.clone() })).await.expect("neighbour");
    assert_eq!(order(&listed().await), ["zero", "middle", "last"]);
    assert_eq!(named("last").await, last);
    let edited = named("middle").await;

    // Another name keeps the place; another event leaves the group, and the rest stays in order.
    let renamed = TableTrigger { name: "centre".into(), ..edited.clone() };
    change(Some(&edited), Some(renamed)).await.expect("renamed");
    assert_eq!(order(&listed().await), ["zero", "centre", "last"]);
    run("GRANT ALL ON *.* TO 'keeper'@'%'; INSERT INTO watched VALUES (1)").await;
    let seen = scalar(state, cfg, database, "SELECT GROUP_CONCAT(what ORDER BY n) FROM seen").await;
    assert_eq!(seen, serde_json::json!("first,next; é,two,last"), "in order, and as the definer");
    let now = named("centre").await;
    let moved = TableTrigger { timing: "BEFORE".into(), event: "DELETE".into(), ..now.clone() };
    change(Some(&now), Some(moved)).await.expect("moved");
    let now = named("centre").await;
    assert_eq!((now.timing.as_str(), now.event.as_str()), ("BEFORE", "DELETE"));
    assert_eq!((&now.definer, &now.sql_mode, &now.follows), (&old.definer, &old.sql_mode, &None));

    let new =
        TableTrigger { name: "added".into(), timing: "BEFORE".into(), event: "UPDATE".into(), ..Default::default() };
    change(None, Some(TableTrigger { source: "SET NEW.id = OLD.id;".into(), ..new })).await.expect("added");
    for trigger in listed().await {
        change(Some(&trigger), None).await.expect("dropped");
    }
    assert!(listed().await.is_empty());
    run("DROP USER 'keeper'@'%'").await;
}

/// PostgreSQL changes a trigger in one transaction and keeps what is not in its definition.
async fn assert_postgres_triggers_can_be_changed(state: &Arc<AppState>, cfg: &ConnectionConfig, database: &str) {
    let run = async |sql: &str| {
        let results = run_all(state, cfg, database, sql).await;
        assert_eq!(failed_statement(&results), None, "{sql}");
    };
    run("CREATE SCHEMA audit; CREATE TABLE audit.watched (id int, a int, b int); CREATE TABLE audit.other (id int); \
         CREATE FUNCTION audit.note() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$; \
         CREATE FUNCTION public.note() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$; \
         CREATE TRIGGER \"Watch it\" BEFORE INSERT OR UPDATE OF a ON audit.watched FOR EACH ROW \
             WHEN (NEW.a > 0) EXECUTE FUNCTION public.note('x'); \
         ALTER TABLE audit.watched ENABLE REPLICA TRIGGER \"Watch it\"; \
         COMMENT ON TRIGGER \"Watch it\" ON audit.watched IS 'it''s important'; \
         CREATE TRIGGER cut AFTER TRUNCATE ON audit.watched EXECUTE FUNCTION audit.note()")
    .await;
    let listed =
        async |table: &str| list_table_triggers_core(state, &cfg.id, database, "audit", table).await.expect("triggers");
    let apply = async |original: Option<&TableTrigger>, target: Option<TableTrigger>| {
        let change = TriggerChange { original: original.cloned(), target };
        change_table_trigger_core(state, &cfg.id, database, "audit", "watched", &change).await
    };
    let before = listed("watched").await;
    let [old, cut] = &before[..] else { panic!("{before:?}") };
    assert_eq!(
        (old.name.as_str(), old.timing.as_str(), old.event.as_str()),
        ("Watch it", "BEFORE", "INSERT OR UPDATE")
    );
    assert_eq!((cut.timing.as_str(), cut.event.as_str()), ("AFTER", "TRUNCATE"));
    // `audit.note` hides `public.note` in a session that works in `audit`.
    assert!(old.source.contains("public.note('x')"), "{}", old.source);

    let edited = TableTrigger { source: old.source.replace("'x'", "'y'"), ..old.clone() };
    apply(Some(old), Some(edited.clone())).await.expect("changed");
    assert_eq!(listed("watched").await, [edited.clone(), cut.clone()], "state and comment are as before");

    for (source, why) in [
        (edited.source.replace("public.note", "public.missing"), "a function that does not exist"),
        (
            edited.source.replace("audit.watched", "audit.other").replace(" OF a", "").replace("new.a", "new.id"),
            "another table",
        ),
        (edited.source.replace("\"Watch it\"", "cut"), "a name that is taken"),
    ] {
        let broken = TableTrigger { source, ..edited.clone() };
        apply(Some(&edited), Some(broken)).await.expect_err(why);
        assert_eq!(listed("watched").await, [edited.clone(), cut.clone()], "{why}");
        assert!(listed("other").await.is_empty(), "{why}");
    }
    apply(Some(old), Some(edited.clone())).await.expect_err("it changed since it was loaded");

    let off = TableTrigger { enabled: Some(false), ..cut.clone() };
    apply(Some(cut), Some(off)).await.expect("disabled");
    let now = listed("watched").await;
    assert_eq!((now[1].enabled, now[1].firing.as_deref()), (Some(false), Some("D")));
    apply(Some(&now[1]), None).await.expect("dropped");
    let new = "CREATE CONSTRAINT TRIGGER late AFTER INSERT ON audit.watched DEFERRABLE INITIALLY DEFERRED \
               FOR EACH ROW EXECUTE FUNCTION audit.note();";
    apply(None, Some(TableTrigger { source: new.into(), ..Default::default() })).await.expect("added");
    let now = listed("watched").await;
    assert!(now.iter().any(|t| t.name == "late" && t.source.contains("INITIALLY DEFERRED")), "{now:?}");

    // The copy on a partition is part of the parent's trigger.
    run("CREATE TABLE audit.parted (id int) PARTITION BY LIST (id); \
         CREATE TABLE audit.part PARTITION OF audit.parted FOR VALUES IN (1); \
         CREATE TRIGGER whole AFTER INSERT ON audit.parted FOR EACH ROW EXECUTE FUNCTION audit.note()")
    .await;
    assert_eq!(listed("parted").await[0].fixed, None);
    assert!(listed("part").await.iter().all(|copy| copy.fixed.is_some()));
    run("ALTER TABLE audit.part DISABLE TRIGGER whole").await;
    assert!(listed("parted").await[0].fixed.is_some(), "a partition has its own state");
    run("DROP SCHEMA audit CASCADE; DROP FUNCTION public.note()").await;
}

/// Several objects chosen in the tree are dropped together, although they refer to each other. The names
/// sort in the order that the server would refuse.
async fn assert_related_objects_can_be_dropped(
    state: &Arc<AppState>,
    cfg: &ConnectionConfig,
    database: &str,
    schema: &str,
) {
    let setup = "CREATE TABLE drop_a (id INT PRIMARY KEY); \
                 CREATE TABLE drop_b (id INT PRIMARY KEY, a INT, FOREIGN KEY (a) REFERENCES drop_a (id)); \
                 CREATE TABLE drop_c (id INT PRIMARY KEY, b INT, FOREIGN KEY (b) REFERENCES drop_b (id)); \
                 CREATE TABLE drop_kept (id INT PRIMARY KEY); \
                 CREATE VIEW drop_v AS SELECT id FROM drop_a";
    assert_eq!(failed_statement(&run_all(state, cfg, database, setup).await), None);
    let drop_all = |names: &[&str]| {
        let statements = names.iter().map(|name| {
            let kind = if *name == "drop_v" { "VIEW" } else { "BASE TABLE" };
            let item = ObjectDetailItem::table(database, schema, name, kind);
            let sql = drop_object_sql(cfg.db_type, &item).expect("an object");
            ObjectStatement::new(cfg.db_type, &item, sql)
        });
        change_objects(state.clone(), cfg.id.clone(), database.into(), statements.collect())
    };
    let left = || async {
        let listed = list_tables(state.clone(), cfg.id.clone(), database.into(), schema.into()).await.expect("tables");
        listed.into_iter().map(|table| table.name).filter(|name| name.starts_with("drop_")).collect::<Vec<_>>()
    };
    // Another table still refers to it.
    assert!(drop_all(&["drop_a"]).await.is_err());
    assert_eq!(left().await.len(), 5);
    drop_all(&["drop_a", "drop_b", "drop_c", "drop_v"]).await.expect("dropped together");
    assert_eq!(left().await, ["drop_kept"]);
    drop_all(&["drop_kept"]).await.expect("dropped");
}

/// The visual builder joins real tables along their keys, and the server accepts what it writes.
async fn assert_built_query_runs(state: &Arc<AppState>, cfg: &ConnectionConfig, database: &str, schema: &str) {
    let setup = "CREATE TABLE qb_people (id INT PRIMARY KEY, name VARCHAR(40), boss INT, \
                    FOREIGN KEY (boss) REFERENCES qb_people (id)); \
                 CREATE TABLE qb_orders (id INT PRIMARY KEY, person INT, total DECIMAL(10,2), \
                    FOREIGN KEY (person) REFERENCES qb_people (id)); \
                 INSERT INTO qb_people VALUES (1, 'Ann', NULL), (2, 'O''Neil 5%', 1), (3, 'Cy', 1); \
                 INSERT INTO qb_orders VALUES (1, 2, 10.50), (2, 2, 4.25), (3, 1, 7.00)";
    assert_eq!(failed_statement(&run_all(state, cfg, database, setup).await), None);
    let place = || (state.clone(), cfg.id.clone(), database.to_string(), schema.to_string());
    let (s, id, db, sc) = place();
    let (columns, problems) = get_all_columns(s, id, db, sc).await.expect("columns");
    assert!(problems.is_empty(), "{problems:?}");
    let (s, id, db, sc) = place();
    let (keys, _) = list_foreign_keys_for_database(s, id, db, sc).await.expect("keys");
    if cfg.db_type == DatabaseType::Postgres {
        // One query for the schema says the same as one for each table.
        let at_once = dbx_core::schema::list_foreign_keys_for_database_core(state, &cfg.id, database, schema).await;
        for (table, keys) in at_once.expect("the keys of the schema") {
            let (s, id, db, sc) = place();
            let of_table = list_foreign_keys(s, id, db, sc, table).await.expect("the keys of the table");
            assert_eq!(format!("{keys:?}"), format!("{of_table:?}"));
        }
    }
    let rows = |model: &QueryModel| {
        let sql = model.sql().expect("a statement");
        async move {
            let results = run_all(state, cfg, database, &sql).await;
            assert_eq!(failed_statement(&results), None, "{sql}");
            results[0].result.rows.iter().map(|row| row.iter().map(cell_text).collect::<Vec<_>>()).collect::<Vec<_>>()
        }
    };

    let mut model = QueryModel::new(cfg.db_type, schema.into());
    let people = model.add_table("qb_people", columns["qb_people"].clone(), &keys);
    let orders = model.add_table("qb_orders", columns["qb_orders"].clone(), &keys);
    assert_eq!(model.joins.len(), 1, "joined along the key");
    assert_eq!(rows(&model).await.len(), 3);
    // The key points from orders to people: every person is wanted.
    model.set_join_kind(0, JoinKind::Right);
    let column = |table, column: &str| ColumnRef { table, column: column.into() };
    model.add_field(column(people, "name"), true);
    model.add_field(column(orders, "id"), true);
    model.fields[0].descending = Some(false);
    model.fields[1].aggregate = Some("COUNT");
    model.fields[1].alias = "number of orders".into();
    assert_eq!(rows(&model).await, [["Ann", "1"], ["Cy", "0"], ["O'Neil 5%", "2"]]);
    model.fields[1].operator = Some(">=");
    model.fields[1].value = "1".into();
    model.fields[0].operator = Some("ENDS WITH");
    model.fields[0].value = "l 5%".into();
    assert_eq!(rows(&model).await, [["O'Neil 5%", "2"]]);

    let mut model = QueryModel::new(cfg.db_type, schema.into());
    model.add_table("qb_people", columns["qb_people"].clone(), &keys);
    let boss = model.add_table("qb_people", columns["qb_people"].clone(), &keys);
    model.distinct = true;
    // The second copy refers to the first, so it shows those who have a boss.
    model.set_shown(column(boss, "name"), true);
    model.fields[0].descending = Some(false);
    assert_eq!(rows(&model).await, [["Cy"], ["O'Neil 5%"]]);
    assert_combined_query_runs(state, cfg, database, schema).await;
    let drop = "DROP TABLE qb_orders; DROP TABLE qb_people";
    assert_eq!(failed_statement(&run_all(state, cfg, database, drop).await), None);
}

/// Two schemas, or two databases where a statement reaches both, a subquery and a union.
async fn assert_combined_query_runs(state: &Arc<AppState>, cfg: &ConnectionConfig, database: &str, schema: &str) {
    let postgres = cfg.db_type == DatabaseType::Postgres;
    let (create, home) = if postgres { ("SCHEMA", schema) } else { ("DATABASE", database) };
    let setup = format!("CREATE {create} qb_away");
    assert_eq!(failed_statement(&run_all(state, cfg, database, &setup).await), None);
    let setup = format!(
        "CREATE TABLE qb_away.qb_notes (id INT PRIMARY KEY, person INT, word VARCHAR(20), \
         FOREIGN KEY (person) REFERENCES {home}.qb_people (id)); \
         INSERT INTO qb_away.qb_notes VALUES (1, 1, 'first'), (2, 3, 'last')"
    );
    assert_eq!(failed_statement(&run_all(state, cfg, database, &setup).await), None);
    let catalog = async |wanted: &str| {
        let (id, db) = (cfg.id.clone(), database.to_string());
        let read = load_builder_catalog(state.clone(), id, cfg.db_type, db, wanted.to_string()).await.expect("catalog");
        assert!(read.problems.is_empty() && read.schemas.iter().any(|name| name == "qb_away"), "{:?}", read.schemas);
        read
    };
    let (near, away) = (catalog("").await, catalog("qb_away").await);
    assert_eq!((near.schema.as_str(), away.schema.as_str()), (home, "qb_away"));
    assert!(near.columns.contains_key("qb_people") && !near.columns.contains_key("qb_notes"));
    let rows = async |query: &BuiltQuery| {
        let sql = query.sql().expect("a statement");
        let results = run_all(state, cfg, database, &sql).await;
        assert_eq!(failed_statement(&results), None, "{sql}");
        let rows = results[0].result.rows.iter().map(|row| row.iter().map(cell_text).collect::<Vec<_>>().join(" "));
        rows.collect::<Vec<_>>()
    };
    let column = |table, column: &str| ColumnRef { table, column: column.into() };

    let mut query = BuiltQuery::new(cfg.db_type, near.schema.clone());
    let people = query.add_table("qb_people", near.columns["qb_people"].clone(), &near.keys);
    query.schema = away.schema.clone();
    let notes = query.add_table("qb_notes", away.columns["qb_notes"].clone(), &away.keys);
    assert_eq!(query.joins.len(), 1, "joined along a key to the other schema");
    query.add_field(column(people, "name"), true);
    query.add_field(column(notes, "word"), true);
    query.fields[0].descending = Some(false);
    assert_eq!(rows(&query).await, ["Ann first", "Cy last"]);

    // Those with a note who ordered nothing, by a subquery as a value.
    query.schema = near.schema.clone();
    let buyers = query.add_subquery();
    let orders = query.add_table("qb_orders", near.columns["qb_orders"].clone(), &near.keys);
    query.add_field(column(orders, "person"), true);
    query.select(0);
    let id = query.add_field(column(people, "id"), false);
    let field = query.fields.iter_mut().find(|field| field.id == id).expect("the field");
    (field.operator, field.subquery) = (Some("NOT IN"), Some(buyers));
    assert_eq!(rows(&query).await, ["Cy last"]);

    // What everyone spent, by a subquery as a table, and with it a line for those of the other schema.
    let mut query = BuiltQuery::new(cfg.db_type, near.schema.clone());
    let people = query.add_table("qb_people", near.columns["qb_people"].clone(), &near.keys);
    let spent = query.add_subquery();
    let orders = query.add_table("qb_orders", near.columns["qb_orders"].clone(), &near.keys);
    query.add_field(column(orders, "person"), true);
    query.add_field(column(orders, "id"), true);
    query.fields[1].aggregate = Some("COUNT");
    query.fields[1].alias = "orders made".into();
    query.select(0);
    let card = query.add_subquery_table(spent).expect("a card");
    query.add_join(column(card, "person"), column(people, "id"));
    query.add_field(column(people, "name"), true);
    query.add_field(column(card, "orders made"), true);
    query.fields[0].descending = Some(true);
    assert_eq!(rows(&query).await, ["O'Neil 5% 2", "Ann 1"]);
    let second = query.add_union();
    query.schema = away.schema.clone();
    for _ in 0..2 {
        let notes = query.add_table("qb_notes", away.columns["qb_notes"].clone(), &away.keys);
        if query.fields.is_empty() {
            query.add_field(column(notes, "word"), true);
            query.add_field(column(notes, "person"), true);
        }
    }
    // Two copies without a join: every note comes twice, until the union leaves out what is there.
    let mut found = rows(&query).await;
    found.sort();
    assert_eq!(found, ["Ann 1", "O'Neil 5% 2", "first 1", "last 3"]);
    query.set_all(second, true);
    assert_eq!(rows(&query).await.len(), 6);

    let drop = format!("DROP TABLE qb_away.qb_notes; DROP {create} qb_away");
    assert_eq!(failed_statement(&run_all(state, cfg, database, &drop).await), None);
}

type Entered<'a> = (&'a str, ParameterType, Option<&'a str>);

/// Runs a statement with parameters as the query tab does.
async fn run_bound(
    state: &Arc<AppState>,
    cfg: &ConnectionConfig,
    database: &str,
    schema: &str,
    sql: &str,
    entered: &[Entered<'_>],
) -> Result<dbx_core::db::QueryResult, String> {
    let values = entered.iter().map(|(name, kind, text)| {
        let parameter = Parameter { name: name.to_string(), kind: *kind, ..Default::default() };
        (name.to_string(), value_of(&parameter, *text).expect("a value of its type"))
    });
    let bound = bind(sql, cfg.db_type, &values.collect::<Vec<_>>()).expect("a marker for every value");
    let place = Some(schema.to_string()).filter(|schema| !schema.is_empty());
    let (id, database) = (cfg.id.clone(), database.to_string());
    let ran = execute_bound_sql(state.clone(), id, database, place, bound, None, CancellationToken::new()).await?;
    match failed_statement(&ran) {
        Some((_, message)) => Err(message),
        None => Ok(ran.into_iter().next().expect("one result").result),
    }
}

/// Every type of a parameter reaches the server as a value, whatever is in it.
async fn assert_values_are_bound(state: &Arc<AppState>, cfg: &ConnectionConfig, database: &str, schema: &str) {
    let time = if cfg.db_type == DatabaseType::Postgres { "TIMESTAMP(6)" } else { "DATETIME(6)" };
    let table = format!(
        "CREATE TABLE bound_values (id BIGINT PRIMARY KEY, price DECIMAL(30,10), name VARCHAR(80), day DATE, \
         moment {time}, active BOOLEAN)"
    );
    assert_eq!(failed_statement(&run_all(state, cfg, database, &table).await), None);
    let run = async |sql: &str, entered: &[Entered<'_>]| run_bound(state, cfg, database, schema, sql, entered).await;
    use ParameterType::*;
    let evil = "'); DROP TABLE bound_values; -- ☂ \\ ? $1 :id";
    let row = [
        ("id", WholeNumber, Some("9007199254740993")),
        ("price", Number, Some("12345678901234567890.0123456789")),
        ("name", Text, Some(evil)),
        ("day", Date, Some("2024-02-29")),
        ("moment", DateTime, Some("2026-12-31 23:59:59.123456")),
        ("active", YesNo, Some("yes")),
    ];
    let insert = "INSERT INTO bound_values VALUES (:id, :price, :name, :day, :moment, :active)";
    assert_eq!(run(insert, &row).await.expect("a row of values").affected_rows, 1);
    let nothing = row.map(|(name, kind, _)| (name, kind, Some("7").filter(|_| name == "id")));
    assert_eq!(run(insert, &nothing).await.expect("a row of NULL").affected_rows, 1);
    for value in &row {
        let name = value.0;
        let found = run(&format!("SELECT id FROM bound_values WHERE {name} = :{name}"), &[*value]).await;
        let found = found.unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(found.rows.iter().map(|row| cell_text(&row[0])).collect::<Vec<_>>(), ["9007199254740993"], "{name}");
    }
    let empty =
        run("SELECT count(*) FROM bound_values WHERE price IS NULL AND name IS NULL AND id = :id", &nothing[..1]);
    assert_eq!(cell_text(&empty.await.expect("the empty row").rows[0][0]), "1");
    // The same value in two places, and more rows than one.
    let twice = run("SELECT id FROM bound_values WHERE id >= :id OR id = :id ORDER BY id", &nothing[..1]);
    assert_eq!(twice.await.expect("both rows").rows.len(), 2);
    assert!(run("SELECT * FROM bound_values WHERE missing = :id", &row[..1]).await.is_err());

    let value = value_of(&Parameter { name: "id".into(), kind: WholeNumber, ..Default::default() }, Some("7"));
    let (sql, values) =
        bind("SELECT * FROM bound_values WHERE id = :id", cfg.db_type, &[("id".into(), value.unwrap())]).unwrap();
    let place = Some(schema.to_string()).filter(|schema| !schema.is_empty());
    let plan = explain_sql(state.clone(), cfg.id.clone(), database.into(), place, sql, CancellationToken::new());
    let plan = dbx_drivers::bound::with_bound_values(values, plan).await.expect("a plan with values");
    assert!(!plan.rows.is_empty());
    assert_eq!(failed_statement(&run_all(state, cfg, database, "DROP TABLE bound_values").await), None);
}

fn cell_text(value: &serde_json::Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_string)
}

/// Server administration against a real server: every list loads, a session can be ended,
/// accounts can be created, granted to and removed, and a failing statement is noticed.
async fn assert_sessions_and_accounts(state: &Arc<AppState>, cfg: &ConnectionConfig, database: &str, schema: &str) {
    for tab in AdminTab::ALL {
        let listed = run_all(state, cfg, database, list_sql(cfg.db_type, tab).expect("supported")).await;
        assert_eq!(failed_statement(&listed), None, "{tab:?}");
        assert_eq!(listed[0].result.rows.is_empty(), tab == AdminTab::Locks, "{tab:?}");
    }
    assert_blocking_session_is_named(state, cfg, database).await;

    let sleep = if cfg.db_type == DatabaseType::Postgres { "SELECT pg_sleep(30)" } else { "SELECT SLEEP(30)" };
    let stop = CancellationToken::new();
    let (s, id, db, token) = (state.clone(), cfg.id.clone(), database.to_string(), stop.clone());
    let sleeper = tokio::spawn(async move { execute_sql(s, id, db, None, sleep.into(), None, token).await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    let list = list_sql(cfg.db_type, AdminTab::Sessions).expect("sessions");
    let sessions = run_all(state, cfg, database, list).await;
    let is_sleeper = |row: &&Vec<serde_json::Value>| {
        row.iter().skip(1).any(|v| v.as_str().is_some_and(|text| text.trim_end_matches(';') == sleep))
    };
    let row = sessions[0].result.rows.iter().find(is_sleeper).expect("the sleeping session is listed");
    let sql = session_sql(cfg.db_type, SessionAction::Terminate, row).expect("can be ended");
    session_result(&run_all(state, cfg, database, &sql).await[0].result.rows).expect("the server ended it");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sessions = run_all(state, cfg, database, list).await;
    assert!(sessions[0].result.rows.iter().all(|other| other[0] != row[0]), "session {} is gone", row[0]);
    // DBX sends a read again after losing its connection (never a write), so stop it.
    stop.cancel();
    let _ = tokio::time::timeout(Duration::from_secs(5), sleeper).await.expect("stops promptly");

    let account = Account { name: "clerk's".into(), host: "localhost".into(), is_role: false };
    let scope = if schema.is_empty() { database } else { schema }.to_string();
    let apply = |change: AccountChange| {
        let sql = account_sql(cfg.db_type, &account, &change).expect("sql");
        async move { failed_statement(&run_all(state, cfg, database, &sql).await) }
    };
    let grant = |privileges: &str| (privileges.to_string(), scope.clone(), "child".to_string());
    assert_eq!(apply(AccountChange::Create { password: r"it's\one".into() }).await, None);
    assert_eq!(apply(AccountChange::SetPassword { password: r"it's	wo".into() }).await, None);
    let (privileges, database_name, table) = grant("select, update");
    assert_eq!(apply(AccountChange::Grant { privileges, database: database_name, table }).await, None);
    let grants = grants_sql(cfg.db_type, &account).expect("grants");
    let shown = format!("{:?}", run_all(state, cfg, database, &grants).await[0].result.rows);
    assert!(shown.contains("SELECT") && shown.contains("UPDATE") && shown.contains("child"), "{shown}");
    let (privileges, database_name, table) = grant("select, update");
    assert_eq!(apply(AccountChange::Revoke { privileges, database: database_name, table }).await, None);
    {
        let team = Account { name: "the \"team\"".into(), is_role: true, ..Account::default() };
        let create = account_sql(cfg.db_type, &team, &AccountChange::CreateRole).expect("sql");
        assert_eq!(failed_statement(&run_all(state, cfg, database, &create).await), None);
        for (change, member) in [
            (AccountChange::Join { role: team.name.clone() }, true),
            (AccountChange::Leave { role: team.name.clone() }, false),
        ] {
            assert_eq!(apply(change).await, None);
            let shown = format!("{:?}", run_all(state, cfg, database, &grants).await[0].result.rows);
            assert_eq!(shown.contains("team"), member, "{shown}");
        }
        let accounts = run_all(state, cfg, database, list_sql(cfg.db_type, AdminTab::Users).expect("users")).await;
        let is_mariadb = accounts[0].result.columns.iter().any(|name| name == "is_role");
        if has_default_roles(cfg.db_type) {
            for change in [
                AccountChange::Join { role: team.name.clone() },
                AccountChange::DefaultRole { role: team.name.clone() },
            ] {
                assert_eq!(apply(change).await, None);
            }
            // MariaDB shows it with the grants, MySQL only in a table of its own.
            let mysql = "SELECT DEFAULT_ROLE_USER FROM mysql.default_roles";
            let defaults = if is_mariadb { grants.as_str() } else { mysql };
            let shown = format!("{:?}", run_all(state, cfg, database, defaults).await[0].result.rows);
            assert!(shown.contains(if is_mariadb { "SET DEFAULT ROLE" } else { "team" }), "{shown}");
        }
        let listed = accounts[0].result.rows.iter().filter_map(|row| Account::from_row(cfg.db_type, row));
        let listed = listed.filter(|other| other.name == team.name).collect::<Vec<_>>();
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(listed[0].is_role, is_mariadb, "{listed:?}");
        let drop = account_sql(cfg.db_type, &team, &AccountChange::Drop).expect("sql");
        assert_eq!(failed_statement(&run_all(state, cfg, database, &drop).await), None);
    }
    assert_column_privileges(state, cfg, database, &scope, &account).await;
    assert_eq!(apply(AccountChange::Drop).await, None);

    // DBX reports the failure inside a successful answer; it must not pass for a result.
    let batch = run_all(state, cfg, database, "SELECT 1; SELECT * FROM no_such_table; SELECT 2").await;
    let (at, message) = failed_statement(&batch).expect("the second statement failed");
    assert_eq!(at, 1);
    assert!(message.contains("no_such_table"), "{message}");
}

/// Privileges on columns with awkward names are granted, read back and taken away, and one on the
/// whole table is told apart.
async fn assert_column_privileges(
    state: &Arc<AppState>,
    cfg: &ConnectionConfig,
    database: &str,
    scope: &str,
    account: &Account,
) {
    let postgres = cfg.db_type == DatabaseType::Postgres;
    let (table, quote) = ("pay \"r`oll", if postgres { '"' } else { '`' });
    let name = |name: &str| format!("{quote}{}{quote}", name.replace(quote, &format!("{quote}{quote}")));
    let odd = "Ünit's \"`";
    let place = format!("{}.{}", name(scope), name(table));
    let run = async |sql: &str| {
        let results = run_all(state, cfg, database, sql).await;
        assert_eq!(failed_statement(&results), None, "{sql}");
        results.into_iter().next().map(|first| first.result.rows).unwrap_or_default()
    };
    run(&format!("CREATE TABLE {place} (id INT PRIMARY KEY, {} INT, salary INT)", name(odd))).await;
    let list = list_column_privileges_sql(cfg.db_type, account, scope, table).expect("supported");
    let read = async || read_column_privileges(&run(&list).await).expect("privileges");
    let cell = |column: &str, privilege: &str| (column.to_string(), privilege.to_string());
    let change = async |rows: &[ColumnPrivilege], wanted: &[(&str, &str)], option: bool| {
        let wanted = wanted.iter().map(|(column, privilege)| cell(column, privilege)).collect();
        let statements =
            column_privileges_sql(cfg.db_type, account, (scope, table), rows, &wanted, option, false).expect("sql");
        for sql in &statements {
            run(sql).await;
        }
        let now = read().await;
        assert_eq!(granted_cells(&now), wanted, "{statements:?}");
        now
    };

    let rows = read().await;
    assert_eq!((rows.len(), granted_cells(&rows).len()), (12, 0));
    assert_eq!(rows[4].column, odd);
    let rows = change(&rows, &[("id", "SELECT"), (odd, "SELECT"), (odd, "UPDATE"), ("id", "REFERENCES")], true).await;
    assert!(rows.iter().filter(|row| row.granted).all(|row| row.grantable == postgres && !row.by_table));
    let grants = format!("{:?}", run(&grants_sql(cfg.db_type, account).expect("grants")).await);
    assert!(grants.contains("REFERENCES"), "{grants}");
    let rows = change(&rows, &[("id", "SELECT"), ("salary", "INSERT")], false).await;
    if postgres {
        assert!(rows.iter().all(|row| row.effective == Some(row.granted)), "{rows:?}");
        let role = name(&account.name);
        let ask = async |what: &str| {
            let tx = begin_manual_tx(state.clone(), cfg.id.clone(), database.into(), None).await.expect("transaction");
            let run = |sql: String| execute_in_manual_tx(state.clone(), tx.clone(), database.into(), None, sql);
            assert_eq!(failed_statement(&run(format!("SET LOCAL ROLE {role}")).await.expect("role")), None);
            let answer = run(format!("SELECT {what} FROM {place}")).await;
            let _ = rollback_manual_tx(state.clone(), tx).await;
            answer.map_or_else(|error| Some((0, error)), |results| failed_statement(&results))
        };
        assert_eq!(ask("id").await, None);
        assert!(ask("salary").await.expect("refused").1.contains("permission denied"));
    }

    run(&format!(
        "GRANT UPDATE ON {place} TO {}",
        if postgres { name(&account.name) } else { "'clerk''s'@'localhost'".into() }
    ))
    .await;
    let rows = read().await;
    assert!(rows.iter().all(|row| row.by_table == (row.privilege == "UPDATE")), "{rows:?}");
    assert_eq!(granted_cells(&rows), [cell("id", "SELECT"), cell("salary", "INSERT")].into());
    change(&rows, &[], false).await;
    run(&format!("DROP TABLE {place}")).await;
    if !postgres {
        run("REVOKE ALL PRIVILEGES, GRANT OPTION FROM 'clerk''s'@'localhost'").await;
    }
}

/// One session holds a row, another waits for it: the holder comes first in the list, and
/// ending it lets the other one through.
async fn assert_blocking_session_is_named(state: &Arc<AppState>, cfg: &ConnectionConfig, database: &str) {
    let setup = "CREATE TABLE held (id INT PRIMARY KEY, n INT); INSERT INTO held VALUES (1, 0)";
    assert_eq!(failed_statement(&run_all(state, cfg, database, setup).await), None);
    let holder = begin_manual_tx(state.clone(), cfg.id.clone(), database.into(), None).await.expect("transaction");
    let update = |by: i32| format!("UPDATE held SET n = n + {by} WHERE id = 1");
    let held = execute_in_manual_tx(state.clone(), holder.clone(), database.into(), None, update(1)).await;
    assert_eq!(failed_statement(&held.expect("update")), None);
    let (s, id, db, sql) = (state.clone(), cfg.id.clone(), database.to_string(), update(10));
    let waiter = tokio::spawn(async move { execute_sql(s, id, db, None, sql, None, CancellationToken::new()).await });

    let list = list_sql(cfg.db_type, AdminTab::Locks).expect("locks");
    let mut locks = Vec::new();
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        locks = run_all(state, cfg, database, list).await[0].result.rows.clone();
        if !locks.is_empty() {
            break;
        }
    }
    assert_eq!(locks.len(), 1, "{locks:?}");
    let end = session_sql(cfg.db_type, SessionAction::Terminate, &locks[0]).expect("can be ended");
    session_result(&run_all(state, cfg, database, &end).await[0].result.rows).expect("the server ended it");
    let waited = tokio::time::timeout(Duration::from_secs(10), waiter).await.expect("no longer waits");
    waited.expect("task").expect("the waiting update went through");
    let _ = rollback_manual_tx(state.clone(), holder).await;
    let left = run_all(state, cfg, database, "SELECT n FROM held").await;
    assert_eq!(left[0].result.rows[0][0].to_string().trim_matches('"'), "10", "the ended transaction left nothing");
    assert_eq!(failed_statement(&run_all(state, cfg, database, "DROP TABLE held").await), None);
}

fn find_server(names: &[&str]) -> Option<PathBuf> {
    let dirs = std::env::var_os("THOPTERA_TEST_MYSQL_BIN")
        .map(PathBuf::from)
        .into_iter()
        .chain(["/usr/sbin", "/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from));
    dirs.flat_map(|dir| names.iter().map(move |name| dir.join(name))).find(|path| path.is_file())
}

/// A new server in `dir` with the database `shop` and the user `app`.
fn start_mariadb(dir: &Path, require: &str, options: &[String]) -> (ServerGuard, u16) {
    let server = find_server(&["mariadbd"]).expect("mariadbd");
    let install = find_server(&["mariadb-install-db", "../scripts/mariadb-install-db"]).expect("mariadb-install-db");
    let base = format!("--basedir={}", server.ancestors().nth(2).expect("installation directory").display());
    let data = format!("--datadir={}", dir.join("mariadb").display());
    // A server that starts deletes the temporary tables it finds in this folder. In the shared
    // one they belong to the servers of the tests that run at the same time.
    let tmp = dir.join("mariadb-tmp");
    std::fs::create_dir_all(&tmp).expect("temporary folder");
    let tmp = format!("--tmpdir={}", tmp.display());
    let init_file = dir.join("init.sql");
    let sql = format!(
        "CREATE DATABASE shop;\nCREATE USER 'app'@'localhost' IDENTIFIED BY 'synthetic'{require};\nGRANT ALL ON *.* TO 'app'@'localhost' WITH GRANT OPTION;\n"
    );
    std::fs::write(&init_file, sql).expect("write init file");
    let installed = Command::new(install)
        .args(["--no-defaults", "--auth-root-authentication-method=normal", &base, &data, &tmp])
        .output()
        .expect("run mariadb-install-db");
    let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    assert!(installed.status.success(), "mariadb-install-db: {}{}", said(&installed.stderr), said(&installed.stdout));
    let port = reserve_free_port();
    let child = Command::new(server)
        .args(["--no-defaults", &base, &data, &tmp, "--bind-address=127.0.0.1", "--character-set-server=utf8mb4"])
        .arg(format!("--port={port}"))
        .arg(format!("--socket={}", dir.join("m.sock").display()))
        .arg(format!("--init-file={}", init_file.display()))
        .args(options)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start mariadbd");
    let guard = ServerGuard(child);
    wait_for_tcp(port, "MariaDB");
    (guard, port)
}

#[test]
#[ignore = "needs MariaDB server binaries (set THOPTERA_TEST_MYSQL_BIN)"]
fn mariadb_values_saves_and_structure_round_trip() {
    ensure_dialects_registered();
    let tmp = TempDir::new().expect("temp dir");
    let tmp_path = tmp.path().to_path_buf();
    let (_guard, port) = start_mariadb(tmp.path(), "", &[]);

    let state = open_test_state(tmp.path());
    let rt = DbRuntime::new().expect("DbRuntime");
    let task = rt.handle().spawn(async move {
        let state = state.await;
        let mut cfg = default_connection_config(DatabaseType::Mysql, "Fidelity MariaDB");
        cfg.host = "127.0.0.1".into();
        cfg.port = port;
        cfg.username = "app".into();
        cfg.password = "synthetic".into();
        cfg.database = Some("shop".into());
        save_connection(state.clone(), cfg.clone()).await.expect("save");
        connect_connection(state.clone(), cfg.clone()).await.expect("connect");
        assert_fidelity_and_guarded_saves(&state, &cfg, "shop", "", "BLOB").await;
        let table = "CREATE TABLE odd (id BIGINT AUTO_INCREMENT PRIMARY KEY, code VARCHAR(8) NOT NULL DEFAULT 'x', \
                     price DECIMAL(10,2) DEFAULT 1.5, feel ENUM('ok','it''s') NOT NULL DEFAULT 'ok', \
                     twice DECIMAL(12,2) GENERATED ALWAYS AS (price * 2) STORED, \
                     at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP)";
        assert_structure_round_trips(&state, &cfg, "shop", "", table, "code", "MODIFY COLUMN `code` varchar(8)").await;
        assert_columns_can_be_moved(&state, &cfg, "shop").await;
        assert_keys_can_be_added_and_dropped(&state, &cfg, "shop", "").await;
        assert_checks_can_be_changed(&state, &cfg, "shop", "").await;
        assert_triggers_can_be_changed(&state, &cfg, "shop").await;
        assert_related_objects_can_be_dropped(&state, &cfg, "shop", "").await;
        assert_built_query_runs(&state, &cfg, "shop", "").await;
        assert_values_are_bound(&state, &cfg, "shop", "").await;
        let files_dir = tmp_path.join("files");
        std::fs::create_dir_all(&files_dir).expect("a folder");
        assert_files_go_out_and_in(&state, &cfg, "shop", "", &files_dir).await;
        suggestions::assert_suggestions_run_on_new_tables(&state, &cfg, "shop").await;
        assert_sessions_and_accounts(&state, &cfg, "shop", "").await;
        assert_mariadb_backup_can_be_restored(&state, &cfg, &tmp_path).await;
    });
    rt.block_on(task).expect("task");
}

/// A container that is removed when the test ends.
struct Container(String);

impl Drop for Container {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "--force", "--volumes", &self.0]).output();
    }
}

/// Starts `image` with `port` published on a free local port, and waits until its log says `ready`.
fn start_container(image: &str, port: u16, options: &[String], arguments: &[&str], ready: &str) -> (Container, u16) {
    let local = reserve_free_port();
    let started = Command::new("docker")
        .args(["run", "--detach", "--publish", &format!("127.0.0.1:{local}:{port}")])
        .args(options)
        .arg(image)
        .args(arguments)
        .output()
        .expect("run docker");
    assert!(started.status.success(), "{image}: {}", String::from_utf8_lossy(&started.stderr));
    let container = Container(String::from_utf8_lossy(&started.stdout).trim().to_string());
    for _ in 0..180 {
        let log = Command::new("docker").args(["logs", &container.0]).output().expect("docker logs");
        if [log.stdout, log.stderr].iter().any(|text| String::from_utf8_lossy(text).contains(ready)) {
            return (container, local);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    panic!("{image} did not become ready");
}

/// The certificates of `name` as `server.*`, readable for the user of a container.
fn certificates_for_container(dir: &Path, name: &str) -> String {
    let target = dir.join(format!("container-{name}"));
    std::fs::create_dir(&target).expect("directory");
    let read = |file: String| std::fs::read_to_string(dir.join(file)).expect("certificate");
    let (cert, key) = (read(format!("{name}.pem")), read(format!("{name}.key")));
    for (file, text) in [
        ("server.pem", cert.clone()),
        ("server.key", key.clone()),
        ("both.pem", format!("{cert}{key}")),
        ("ca.pem", read("ca.pem".into())),
    ] {
        std::fs::write(target.join(file), text).expect("write");
    }
    format!("--volume={}:/certs:ro", target.display())
}

#[test]
#[ignore = "needs Docker"]
fn container_mysql_values_saves_and_structure_round_trip() {
    ensure_dialects_registered();
    let tmp = TempDir::new().expect("temp dir");
    let tmp_path = tmp.path().to_path_buf();
    let options = ["--env=MYSQL_ROOT_PASSWORD=synthetic", "--env=MYSQL_DATABASE=shop"].map(String::from);
    let (_guard, port) = start_container("mysql:8.4", 3306, &options, &[], "port: 3306  MySQL");
    let state = open_test_state(tmp.path());
    let rt = DbRuntime::new().expect("DbRuntime");
    let task = rt.handle().spawn(async move {
        let state = state.await;
        let mut cfg = default_connection_config(DatabaseType::Mysql, "MySQL 8.4");
        (cfg.host, cfg.port) = ("127.0.0.1".into(), port);
        (cfg.username, cfg.password) = ("root".into(), "synthetic".into());
        cfg.database = Some("shop".into());
        try_connect(&state, cfg.clone()).await.expect("connect");
        assert_fidelity_and_guarded_saves(&state, &cfg, "shop", "", "BLOB").await;
        assert_columns_can_be_moved(&state, &cfg, "shop").await;
        assert_keys_can_be_added_and_dropped(&state, &cfg, "shop", "").await;
        assert_checks_can_be_changed(&state, &cfg, "shop", "").await;
        assert_triggers_can_be_changed(&state, &cfg, "shop").await;
        assert_related_objects_can_be_dropped(&state, &cfg, "shop", "").await;
        assert_built_query_runs(&state, &cfg, "shop", "").await;
        assert_values_are_bound(&state, &cfg, "shop", "").await;
        let files_dir = tmp_path.join("files");
        std::fs::create_dir_all(&files_dir).expect("a folder");
        assert_files_go_out_and_in(&state, &cfg, "shop", "", &files_dir).await;
        suggestions::assert_suggestions_run_on_new_tables(&state, &cfg, "shop").await;
        assert_sessions_and_accounts(&state, &cfg, "shop", "").await;
        assert_mariadb_backup_can_be_restored(&state, &cfg, &tmp_path).await;
    });
    rt.block_on(task).expect("task");
}

#[test]
#[ignore = "needs Docker"]
fn container_mongodb_certificates_are_checked() {
    ensure_dialects_registered();
    let tmp = TempDir::new().expect("temp dir");
    make_certificates(tmp.path());
    // This driver wants the client's certificate and key in one file.
    let client = ["client.pem", "client.key"].map(|name| std::fs::read_to_string(tmp.path().join(name)).expect("read"));
    std::fs::write(tmp.path().join("client.pem"), client.concat()).expect("write");
    let start = |name: &str| {
        let volume = certificates_for_container(tmp.path(), name);
        let arguments = ["--bind_ip_all", "--tlsMode=requireTLS", "--tlsCertificateKeyFile=/certs/both.pem"];
        let arguments = [&arguments[..], &["--tlsCAFile=/certs/ca.pem"]].concat();
        let (guard, port) = start_container("mongo:8.0", 27017, &[volume], &arguments, "Waiting for connections");
        let mut cfg = default_connection_config(DatabaseType::MongoDb, name);
        (cfg.host, cfg.port) = ("127.0.0.1".into(), port);
        (guard, cfg)
    };
    let ((_trusted, trusted), (_misnamed, misnamed)) = (start("db"), start("misnamed"));
    let state = open_test_state(tmp.path());
    let dir = tmp.path().to_path_buf();
    let rt = DbRuntime::new().expect("DbRuntime");
    let task = rt.handle().spawn(async move {
        assert_certificates_are_checked(&state.await, &trusted, &misnamed, &dir).await;
    });
    rt.block_on(task).expect("task");
}

#[test]
#[ignore = "needs Docker"]
fn container_mongodb_documents_are_paged_changed_and_deleted() {
    ensure_dialects_registered();
    let tmp = TempDir::new().expect("temp dir");
    let (_guard, port) = start_container("mongo:8.0", 27017, &[], &["--bind_ip_all"], "Waiting for connections");
    let state = open_test_state(tmp.path());
    let rt = DbRuntime::new().expect("DbRuntime");
    let task = rt.handle().spawn(async move {
        let state = state.await;
        let mut cfg = default_connection_config(DatabaseType::MongoDb, "MongoDB 8.0");
        (cfg.host, cfg.port) = ("127.0.0.1".into(), port);
        try_connect(&state, cfg.clone()).await.expect("connect");
        assert_documents_can_be_changed(&state, &cfg.id).await;
    });
    rt.block_on(task).expect("task");
}

async fn assert_documents_can_be_changed(state: &Arc<AppState>, id: &str) {
    let find = async |collection: &str, filter: &str, sort: &str, skip| {
        let query = DocumentQuery { collection: collection.into(), filter: filter.into(), sort: sort.into() };
        doc_find(state.clone(), id.into(), "shop".into(), query, skip, None).await.expect("find")
    };
    let insert = async |collection: &str, doc: serde_json::Value| {
        let insert = doc_insert(state.clone(), id.into(), "shop".into(), collection.into(), doc.to_string());
        insert.await.unwrap_or_else(|e| panic!("{doc}: {e}"));
    };
    let replace = async |original: &serde_json::Value, edited: &serde_json::Value| {
        let (original, edited) = (original.clone(), edited.to_string());
        mongo_replace(state.clone(), id.into(), "shop".into(), "kinds".into(), original, edited).await
    };
    let delete = async |doc: &serde_json::Value| {
        mongo_delete(state.clone(), id.into(), "shop".into(), "kinds".into(), doc["_id"].clone()).await
    };
    let kinds = async || find("kinds", "", "", 0).await.extended_documents.expect("typed documents");

    for n in 0..150 {
        insert("many", json!({ "_id": n, "odd": n % 2 == 1 })).await;
    }
    let first = find("many", "{}", "{\"_id\": 1}", 0).await;
    assert_eq!((first.documents.len(), first.total), (100, 150));
    let second = find("many", "{}", "{\"_id\": 1}", 100).await;
    assert_eq!((second.documents.len(), second.total), (50, 150));
    let typed = second.extended_documents.expect("typed documents");
    assert_eq!(typed[0]["_id"], json!({ "$numberLong": "100" }));
    assert_eq!(find("many", "{\"odd\": true}", "", 0).await.total, 75);

    // The same 24 characters as an ObjectId and as a string are two documents.
    let hex = "65f0a1b2c3d4e5f601234567";
    let values = json!({
        "int": { "$numberInt": "5" },
        "long": { "$numberLong": "9007199254740993" },
        "double": { "$numberDouble": "2.0" },
        "decimal": { "$numberDecimal": "0.10" },
        "at": { "$date": { "$numberLong": "1767225600123" } },
        "raw": { "$binary": { "base64": "AP8n", "subType": "00" } },
        "nested": { "list": [{ "$numberLong": "1" }, null, "こんにちは"] },
        "word": "before",
    });
    let ids = [
        json!({ "$oid": hex }),
        json!(hex),
        json!({ "$numberInt": "7" }),
        json!("7"),
        json!({ "region": "north", "no": { "$numberInt": "1" } }),
    ];
    for id in &ids {
        let mut doc = values.clone();
        doc["_id"] = id.clone();
        insert("kinds", doc).await;
    }
    let before = kinds().await;
    assert_eq!(before.iter().map(|doc| doc["_id"].clone()).collect::<Vec<_>>(), ids);
    for (key, value) in values.as_object().expect("object") {
        assert_eq!(&before[0][key], value, "{key} is stored as it was written");
    }

    // Changing one value leaves the types of the others, and the other documents, as they were.
    let mut expected = before.clone();
    for n in 0..4 {
        expected[n]["word"] = json!(format!("after {n}"));
        replace(&before[n], &expected[n]).await.unwrap_or_else(|e| panic!("{}: {e}", ids[n]));
        assert_eq!(kinds().await, expected);
    }
    let error = replace(&before[0], &before[0]).await.expect_err("changed since it was loaded");
    assert!(error.contains("changed on the server"), "{error}");
    let error = replace(&expected[0], &expected[1]).await.expect_err("another _id");
    assert!(error.contains("_id"), "{error}");
    replace(&expected[4], &expected[4]).await.expect_err("an _id made of several values");
    assert_eq!(kinds().await, expected);

    for doc in &before {
        delete(doc).await.unwrap_or_else(|e| panic!("{}: {e}", doc["_id"]));
        expected.remove(0);
        assert_eq!(kinds().await, expected);
        let error = delete(doc).await.expect_err("already deleted");
        assert!(error.contains("no longer exists"), "{error}");
    }

    let meta = mongo_stats_and_indexes(state.clone(), id.into(), "shop".into(), "many".into()).await;
    let (stats, indexes, problem) = meta.expect("statistics");
    assert!(stats.is_object() && indexes.len() == 1 && problem.is_none(), "{stats} {indexes:?} {problem:?}");
    assert_documents_can_be_aggregated(state, id).await;
}

async fn assert_documents_can_be_aggregated(state: &Arc<AppState>, id: &str) {
    let aggregate = async |pipeline: serde_json::Value, explain: bool| {
        let (state, id, pipeline) = (state.clone(), id.to_string(), pipeline.to_string());
        mongo_aggregate(state, id, "shop".into(), "many".into(), pipeline, "{\"allowDiskUse\": true}".into(), explain)
            .await
    };
    let odd = json!([{ "$match": { "odd": true } }, { "$group": { "_id": null, "n": { "$sum": 1 } } }]);
    let counted = aggregate(odd, false).await.expect("aggregate");
    assert_eq!(counted.documents, [json!({ "_id": null, "n": 75 })]);
    let cut = aggregate(json!([]), false).await.expect("everything");
    assert_eq!((cut.documents.len(), cut.total), (100, 101), "more than the page is told");
    let copy = json!([{ "$match": { "odd": true } }, { "$out": "copy" }]);
    let count = async || {
        let query = DocumentQuery { collection: "copy".into(), filter: "{}".into(), ..DocumentQuery::default() };
        doc_find(state.clone(), id.into(), "shop".into(), query, 0, None).await.map(|found| found.total)
    };
    let plan = aggregate(copy.clone(), true).await.expect("a plan");
    assert_eq!((plan.documents.len(), count().await), (1, Ok(0)), "the plan writes nothing");
    let read_only = async |on: bool| state.configs.write().await.get_mut(id).expect("connection").read_only = on;
    read_only(true).await;
    assert!(aggregate(copy.clone(), false).await.unwrap_err().contains("read-only"));
    assert_eq!(count().await, Ok(0));
    read_only(false).await;
    aggregate(copy, false).await.expect("written");
    assert_eq!(count().await, Ok(75));
    assert!(aggregate(json!([{ "$nonsense": 1 }]), false).await.is_err());

    let place = || (state.clone(), id.to_string(), "shop".to_string(), "many".to_string());
    let create = async |draft: &MongoIndexDraft| {
        let (state, id, db, coll) = place();
        mongo_create_index(state, id, db, coll, draft.clone()).await
    };
    let drop = async |name: &str| {
        let (state, id, db, coll) = place();
        mongo_drop_index(state, id, db, coll, name.into()).await
    };
    let indexes = async || {
        let (state, id, db, coll) = place();
        mongo_stats_and_indexes(state, id, db, coll).await.expect("indexes").1
    };
    // The order of the keys is part of the index, and not that of the alphabet.
    let draft = MongoIndexDraft {
        keys: "{\"odd\": 1, \"_id\": -1}".into(),
        unique: true,
        partial_filter: "{\"odd\": true}".into(),
        options: "{\"hidden\": true}".into(),
        ..MongoIndexDraft::default()
    };
    assert_eq!(create(&draft).await.expect("created"), "odd_1__id_-1");
    assert!(create(&draft).await.unwrap_err().contains("already"));
    let soon = MongoIndexDraft {
        keys: "{\"at\": 1}".into(),
        name: "soon".into(),
        expire_after_seconds: "60".into(),
        sparse: true,
        ..MongoIndexDraft::default()
    };
    assert_eq!(create(&soon).await.expect("created"), "soon");
    let found = indexes().await;
    let keys = json!([{ "field": "odd", "direction": "1" }, { "field": "_id", "direction": "-1" }]);
    assert_eq!((found.len(), &found[1]["keys"]), (3, &keys), "{found:?}");
    assert_eq!((&found[1]["is_unique"], &found[1]["hidden"]), (&json!(true), &json!(true)));
    assert_eq!((&found[2]["expire_after_seconds"], &found[2]["is_sparse"]), (&json!(60), &json!(true)));
    read_only(true).await;
    assert!(drop("soon").await.is_err() && create(&soon).await.unwrap_err().contains("read-only"));
    read_only(false).await;
    assert!(drop("_id_").await.is_err() && drop("missing").await.is_err());
    assert_eq!(indexes().await.len(), 3);
    drop("soon").await.expect("deleted");
    drop("odd_1__id_-1").await.expect("deleted");
    assert_eq!(indexes().await.len(), 1);
}

/// Backs up a database with a view, a trigger, a foreign key and awkward values, and restores
/// it under another name on the same server. The original must stay as it was.
async fn assert_mariadb_backup_can_be_restored(state: &Arc<AppState>, cfg: &ConnectionConfig, dir: &Path) {
    let run = |database: &str, sql: &str| {
        let (state, id, database, sql) = (state.clone(), cfg.id.clone(), database.to_string(), sql.to_string());
        async move { execute_sql(state, id, database, None, sql, None, CancellationToken::new()).await }
    };
    run("shop", "CREATE DATABASE source CHARACTER SET utf8mb4").await.expect("source database");
    for sql in [
        "CREATE TABLE parent (id INT PRIMARY KEY, word VARCHAR(40), raw VARBINARY(8), at DATETIME(6))",
        "CREATE TABLE child (id INT PRIMARY KEY, parent_id INT NOT NULL, \
         CONSTRAINT fk_parent FOREIGN KEY (parent_id) REFERENCES parent (id))",
        "CREATE TABLE log (id INT AUTO_INCREMENT PRIMARY KEY, word VARCHAR(40))",
        "INSERT INTO parent VALUES (1, 'it''s; \\\\ 100%', x'00FF27', '2026-02-03 04:05:06.123456'), \
         (2, '', NULL, NULL), (3, 'NULL', x'', '1000-01-01'), (4, NULL, NULL, NULL), (5, 'こんにちは 🐬', NULL, NULL)",
        "INSERT INTO child VALUES (10, 1), (11, 5)",
        "CREATE TRIGGER parent_log AFTER INSERT ON parent FOR EACH ROW INSERT INTO log (word) VALUES (NEW.word)",
        "CREATE VIEW words AS SELECT id, word FROM parent WHERE word <> ''",
    ] {
        run("source", sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    let data_dir = dir.join("profile-backup");
    std::fs::create_dir_all(&data_dir).expect("profile dir");
    start_backup_worker(state.clone(), &data_dir, CancellationToken::new());
    let config = full_backup_config(cfg.id.clone(), "source".into(), dir.join("out").to_string_lossy().into_owned());
    let backup = run_backup_now(state.clone(), data_dir, config, CancellationToken::new());
    let files = tokio::time::timeout(Duration::from_secs(60), backup).await.expect("in time").expect("backup");

    run("shop", "CREATE DATABASE restored CHARACTER SET utf8mb4").await.expect("empty database");
    for file in files {
        let file = PathBuf::from(file);
        import_sql_file(state.clone(), cfg.id.clone(), "restored".into(), None, file, CancellationToken::new())
            .await
            .expect("restore");
    }
    for sql in [
        "SELECT id, word, HEX(raw), CAST(at AS CHAR) FROM parent ORDER BY id",
        "SELECT * FROM child ORDER BY id",
        "SELECT * FROM log ORDER BY id",
        "SELECT * FROM words ORDER BY id",
        "SELECT table_name, table_type FROM information_schema.tables WHERE table_schema = DATABASE() ORDER BY 1",
        "SELECT trigger_name, action_statement FROM information_schema.triggers WHERE trigger_schema = DATABASE()",
        "SELECT constraint_name, table_name, referenced_table_name FROM information_schema.referential_constraints \
         WHERE constraint_schema = DATABASE()",
    ] {
        let source = run("source", sql).await.expect("source").rows;
        assert_eq!(run("restored", sql).await.expect("restored").rows, source, "{sql}");
    }
    let parents = run("source", "SELECT COUNT(*) FROM parent").await.expect("count").rows;
    assert_eq!(parents[0][0].to_string().trim_matches('"'), "5", "the original was not written to");
}

/// 0.1.0 and 0.1.1 kept the key in the credential store of the system. This uses the real one, which
/// other programs share, so it runs on the throwaway machines of the CI only.
#[test]
#[ignore = "writes to the credential store of the system"]
fn credential_store_of_the_system_is_left_behind() {
    assert!(std::env::var_os("CI").is_some(), "for the CI only");
    ensure_dialects_registered();
    let dir = TempDir::new().expect("profile");
    let rt = DbRuntime::new().expect("DbRuntime");
    rt.block_on(async {
        let open = async |policy| {
            let storage = Storage::open_unmigrated(&dir.path().join("dbx.db")).await.expect("open storage");
            Arc::new(AppState::new_with_plugin_dir(storage.with_secret_key_policy(policy), dir.path().join("plugins")))
        };
        let mut cfg = default_connection_config(DatabaseType::Postgres, "Saved by 0.1.1");
        cfg.username = "u".into();
        cfg.password = "invented password".into();
        save_connection(open(SecretKeyPolicy::PlatformDefault).await, cfg.clone()).await.expect("save");
        let key = dir.path().join(".dbx").join("secret.key");
        assert!(!key.exists(), "the key is in the system's store");

        for start in ["the update", "the next start"] {
            let state = open(SecretKeyPolicy::ProfileStore).await;
            let listed = load_connections(state.clone()).await.expect("list").remove(0);
            assert!(listed.password.is_empty());
            let opened = completed(&state, listed).await.expect(start);
            assert_eq!(opened.password, cfg.password, "{start}");
            assert!(key.exists(), "{start}");
        }
        // A version that looks in the old place must not take the profile for one of its own.
        let old = open(SecretKeyPolicy::PlatformDefault).await;
        assert!(old.storage.load_connection(&cfg.id).await.is_err());
    });
}

struct ServerGuard(Child);

impl Drop for ServerGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Everything a user does with a schema that is not the login's, also from a tab that 0.1.2 saved
/// with the schema in the place of the database. Rows are fetched, one a table, and dropped.
async fn browse_tibero_schemas(state: Arc<AppState>, cfg: &ConnectionConfig) {
    let database = cfg.database.clone().unwrap_or_default();
    let id = || cfg.id.clone();
    let Ok(schemas) = list_schemas(state.clone(), id(), database.clone()).await else { panic!("schemas") };
    let home = home_schema(cfg, &schemas).cloned().unwrap_or_else(|| panic!("the login has a schema"));
    let current = "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM DUAL";
    let (mut with_tables, mut opened) = (0, 0);
    let mut smallest = (usize::MAX, String::new());
    for schema in std::iter::once(&home).chain(schemas.iter().filter(|schema| **schema != home)) {
        if with_tables == 4 {
            break;
        }
        let Ok(tables) = list_tables(state.clone(), id(), database.clone(), schema.clone()).await else {
            panic!("the tables of a schema")
        };
        let Some(table) = tables.first() else { continue };
        with_tables += 1;
        smallest = smallest.min((tables.len(), schema.clone()));
        for database in [&database, schema] {
            let again = list_tables(state.clone(), id(), database.clone(), schema.clone()).await;
            assert!(again.is_ok_and(|again| again.len() == tables.len()), "the same tables from an old tab");
            let place = (database.clone(), schema.clone(), table.name.clone());
            let columns = get_columns(state.clone(), id(), place.0, place.1, place.2).await;
            assert!(columns.is_ok_and(|columns| !columns.is_empty()), "columns");
            let sql = current.to_string();
            let token = CancellationToken::new();
            let result =
                execute_sql(state.clone(), id(), database.clone(), Some(schema.clone()), sql, None, token).await;
            assert!(result.is_ok_and(|result| cell_text(&result.rows[0][0]) == *schema), "a query in the schema");
            let page = page_query(DatabaseType::Tibero, database, schema, &table.name, None, None, 1, 0);
            opened += usize::from(fetch_table_page(state.clone(), id(), page, CancellationToken::new()).await.is_ok());
        }
        let tx = begin_manual_tx(state.clone(), id(), database.clone(), Some(schema.clone())).await;
        let tx = tx.unwrap_or_else(|_| panic!("a transaction"));
        let sql = current.to_string();
        let read = execute_in_manual_tx(state.clone(), tx.clone(), database.clone(), Some(schema.clone()), sql).await;
        assert!(read.is_ok_and(|read| cell_text(&read[0].result.rows[0][0]) == *schema), "a transaction in the schema");
        assert!(rollback_manual_tx(state.clone(), tx).await.is_ok(), "its end");
    }
    let schema = smallest.1;
    let built = load_builder_catalog(state.clone(), id(), cfg.db_type, database.clone(), schema.clone()).await;
    assert!(built.is_ok_and(|built| built.schema == schema && !built.columns.is_empty()), "the query builder");
    let side = ConnectionConfig { default_schema: Some(schema), ..cfg.clone() };
    let same = compare_schemas(state.clone(), side.clone(), side).await;
    assert!(same.is_ok_and(|same| same.diffs.is_empty()), "a schema equals itself");
    let sql = current.to_string();
    let result = execute_sql(state.clone(), id(), database, None, sql, None, CancellationToken::new()).await;
    assert!(result.is_ok_and(|result| cell_text(&result.rows[0][0]) == home), "back in the schema of the login");
    println!("schemas with tables: {with_tables}, tables opened: {opened} of {}", with_tables * 2);
    assert!(with_tables > 1 && opened > 2);
}

/// The state of a profile that the running application opens too.
async fn profile_state(profile: &Path) -> Arc<AppState> {
    let storage = Storage::open_unmigrated(&profile.join("dbx.db")).await.expect("open storage");
    let storage = storage.with_secret_key_policy(SecretKeyPolicy::ProfileStore);
    let (plugins, agents) = (profile.join("plugins"), profile.join("agents"));
    Arc::new(AppState::new_with_plugin_and_agent_dir_and_app_version(storage, plugins, agents, "0"))
}

/// A read-only live check that also prepares a profile for the running application.
///
/// `DBX_TIBERO_ENV_FILE` names the connection file, `THOPTERA_LIVE_DIR` a directory made by
/// `scripts/test-app-macos.sh`. The connection of the profile leads
/// through a proxy in this process, so the application shows no real address, and the network can be
/// interrupted without touching the server: an existing file `cut` in the directory means no network,
/// and `end` ends the test. Nothing here prints a value or a message of the server.
#[test]
#[ignore = "needs a Tibero server and its connection file"]
fn tibero_from_a_saved_connection() {
    let variable = |name: &str| std::env::var_os(name).map(PathBuf::from).unwrap_or_else(|| panic!("set {name}"));
    let dir = variable("THOPTERA_LIVE_DIR");
    assert!(dir.join(".thoptera-test").exists());
    ensure_dialects_registered();
    let rt = DbRuntime::new().expect("DbRuntime");
    let task = rt.handle().spawn(async move {
        let mut cfg = tibero::tibero_config("Tibero (live)");
        cfg.read_only = true;
        let cut = dir.join("cut");
        let proxy = tibero::through_a_proxy(&mut cfg, move || cut.exists()).await;

        let profile = dir.join("profile");
        let open = async || profile_state(&profile).await;
        save_connection(open().await, cfg.clone()).await.expect("save");

        // As after a restart: the password comes from the profile.
        let state = open().await;
        let listed = load_connections(state.clone()).await.expect("list");
        let listed = listed.into_iter().find(|c| c.id == cfg.id).expect("saved connection");
        assert!(listed.password.is_empty());
        let one = async || {
            let database = listed.database.clone().unwrap_or_default();
            let sql = "SELECT 1 FROM DUAL".to_string();
            execute_sql(state.clone(), listed.id.clone(), database, None, sql, None, CancellationToken::new()).await
        };
        let databases = connect_connection(state.clone(), listed.clone()).await.unwrap_or_default();
        let databases: Vec<_> = databases.into_iter().map(|database| Some(database.name)).collect();
        assert!(databases == std::slice::from_ref(&listed.database), "the configured database, and no other");
        assert_eq!(one().await.map(|r| cell_text(&r.rows[0][0])).ok().as_deref(), Some("1"));

        browse_tibero_schemas(state.clone(), &listed).await;

        std::fs::write(dir.join("cut"), "").expect("cut");
        tokio::time::sleep(Duration::from_secs(1)).await;
        let started = Instant::now();
        assert!(one().await.is_err(), "no network, no result");
        assert!(started.elapsed() < Duration::from_secs(60), "the failure is reported in time");
        std::fs::remove_file(dir.join("cut")).expect("restore the network");
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(one().await.map(|r| cell_text(&r.rows[0][0])).ok().as_deref(), Some("1"), "reconnects by itself");
        drop(state);

        std::fs::write(dir.join("ready"), "").expect("ready");
        while !dir.join("end").exists() {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        proxy.abort();
    });
    rt.block_on(task).expect("task");
}
