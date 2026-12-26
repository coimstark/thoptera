//! Non-destructive live verification of the native Tibero provider.
//!
//! Runs only synthetic `SELECT … FROM DUAL` statements and dictionary reads through a
//! read-only connection. It issues no DDL and no DML, and it selects from no user table.
//! Lost connections are produced by cutting a proxy inside this process, never on the server. Every line it prints is a step name, a pass/fail word and at most a
//! numeric vendor code: hosts, accounts, object names and driver messages stay in-process.
//!
//! `THOPTERA_TIBERO_ENV_FILE` names a dotenv file with TIBERO_HOST, TIBERO_PORT,
//! TIBERO_DATABASE, TIBERO_USER and TIBERO_PASSWORD. The file is parsed here, never by a
//! shell, so nothing is expanded, evaluated or placed in process arguments.

use dbx_driver_tibero::{
    begin_transaction, close, connect, execute_query, execute_query_with_options, get_columns, list_objects,
    list_schemas, list_tables, stream_first_result_set, test_connection, TiberoClient, TiberoStreamItem,
};
use dbx_types::models::connection::{ConnectionConfig, TiberoConnectionSettings};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;

fn parse_dotenv(text: &str) -> HashMap<String, String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.strip_prefix("export ").unwrap_or(line).split_once('='))
        .map(|(key, value)| {
            let value = value.trim();
            let quoted = value.len() >= 2
                && ((value.starts_with('"') && value.ends_with('"'))
                    || (value.starts_with('\'') && value.ends_with('\'')));
            let value = if quoted { &value[1..value.len() - 1] } else { value };
            (key.trim().to_string(), value.to_string())
        })
        .collect()
}

/// The vendor code is the only part of a driver message that is safe to print.
/// The SDK writes it as `(code -17001,`.
fn vendor_code(message: &str) -> String {
    let digits: String = message
        .split_once("(code ")
        .map(|(_, rest)| rest.chars().take_while(|c| *c == '-' || c.is_ascii_digit()).take(8).collect())
        .unwrap_or_default();
    if digits.is_empty() {
        "no vendor code".to_string()
    } else {
        format!("code {digits}")
    }
}

struct Report {
    failed: usize,
}

impl Report {
    fn record<T>(&mut self, step: &str, result: Result<T, String>) -> Option<T> {
        match result {
            Ok(value) => {
                println!("PASS  {step}");
                Some(value)
            }
            Err(message) => {
                self.failed += 1;
                println!("FAIL  {step} ({})", vendor_code(&message));
                None
            }
        }
    }

    fn check(&mut self, step: &str, ok: bool) {
        self.record(step, if ok { Ok(()) } else { Err(String::new()) });
    }
}

/// Where the vendor client is: in this process, or behind the driver on `THOPTERA_TIBERO_DRIVER_HOST`.
fn client_settings() -> TiberoConnectionSettings {
    TiberoConnectionSettings {
        dsn_alias: None,
        dsn_file: None,
        native_lib_dir: std::env::var("TIBERO_NATIVE_LIB_DIR").ok(),
        driver_host: std::env::var("THOPTERA_TIBERO_DRIVER_HOST").ok(),
    }
}

fn load_config() -> Result<ConnectionConfig, &'static str> {
    let path = std::env::var_os("THOPTERA_TIBERO_ENV_FILE").ok_or("THOPTERA_TIBERO_ENV_FILE is not set")?;
    let values = parse_dotenv(&std::fs::read_to_string(path).map_err(|_| "the connection file cannot be read")?);
    let get = |key: &str| values.get(key).filter(|v| !v.is_empty()).cloned();
    let port: u16 = get("TIBERO_PORT").and_then(|p| p.parse().ok()).ok_or("TIBERO_PORT is missing or invalid")?;
    let mut config: ConnectionConfig = serde_json::from_value(serde_json::json!({
        "id": "tibero-read-only",
        "name": "tibero-read-only",
        "db_type": "tibero",
        "host": get("TIBERO_HOST").ok_or("TIBERO_HOST is missing")?,
        "port": port,
        "username": get("TIBERO_USER").ok_or("TIBERO_USER is missing")?,
        "password": get("TIBERO_PASSWORD").ok_or("TIBERO_PASSWORD is missing")?,
        "database": get("TIBERO_DATABASE").ok_or("TIBERO_DATABASE is missing")?,
        "read_only": true
    }))
    .map_err(|_| "the connection settings are not valid")?;
    config.set_tibero_settings(&client_settings());
    Ok(config)
}

async fn single_text(client: &TiberoClient, sql: &str) -> Result<String, String> {
    let result = execute_query(client, sql).await?;
    let cell = result.rows.first().and_then(|row| row.first()).ok_or_else(String::new)?;
    Ok(cell.as_str().map_or_else(|| cell.to_string(), str::to_string))
}

async fn expect_text(report: &mut Report, client: &TiberoClient, step: &str, sql: &str, expected: &str) {
    let result = single_text(client, sql).await;
    let result = result.and_then(|actual| if actual == expected { Ok(()) } else { Err(String::new()) });
    report.record(step, result);
}

/// Passes connections on to the server until they are cut.
struct Proxy {
    port: u16,
    connections: Arc<Mutex<JoinSet<()>>>,
    accepting: JoinHandle<()>,
}

impl Proxy {
    async fn start(port: u16, server: (String, u16)) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port)).await?;
        let port = listener.local_addr()?.port();
        let connections = Arc::new(Mutex::new(JoinSet::new()));
        let accepted = connections.clone();
        let accepting = tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let server = server.clone();
                accepted.lock().unwrap().spawn(async move {
                    if let Ok(mut server) = TcpStream::connect(server).await {
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                    }
                });
            }
        });
        Ok(Self { port, connections, accepting })
    }

    fn cut(&self) {
        self.connections.lock().unwrap().abort_all();
    }
}

/// Text of `length` characters built from `piece`, larger than any bound buffer.
fn large_clob(piece: &str, copies: usize) -> String {
    format!(
        "SELECT 1 AS ID, {} AS NOTE, 'after' AS LAST FROM (SELECT TO_CLOB('{piece}') AS C FROM DUAL)",
        vec!["C"; copies].join("||")
    )
}

async fn check_large_values(report: &mut Report, client: &TiberoClient) {
    let ascii = "0123456789abcdef".repeat(120);
    let wide = "日本語é€".repeat(150);
    for (step, piece, copies) in
        [("CLOB over 64 KB", &ascii, 60), ("CLOB over 1 MB", &ascii, 700), ("CLOB of multi-byte text", &wide, 90)]
    {
        let result = execute_query(client, &large_clob(piece, copies)).await;
        if let Some(result) = report.record(step, result) {
            let row = result.rows.first();
            let complete = row.is_some_and(|r| r[1].as_str() == Some(&piece.repeat(copies)) && r[2] == "after");
            report.check(&format!("{step} arrives complete"), complete);
        }
    }
    let sql = "SELECT TO_CLOB(NULL), EMPTY_CLOB(), TO_BLOB(HEXTORAW('00FF7F41')), TO_BLOB(NULL), 7 FROM DUAL";
    if let Some(result) = report.record("empty and binary large values", execute_query(client, sql).await) {
        let row = result.rows.first();
        report.check("NULL CLOB and BLOB stay NULL", row.is_some_and(|r| r[0].is_null() && r[3].is_null()));
        report.check("BLOB bytes are exact", row.is_some_and(|r| r[2] == "0x00ff7f41"));
        report.check("column after large values", row.is_some_and(|r| r[4] == "7"));
    }
    let many = "SELECT TO_CLOB('row ' || LEVEL) AS T, LEVEL AS N FROM DUAL CONNECT BY LEVEL <= 100";
    let result = execute_query_with_options(client, many, &[], Some(50), None, None).await;
    if let Some(result) = report.record("row limit with large values", result) {
        let last = result.rows.last().map(|r| r[0].as_str() == Some("row 50"));
        report.check("50 rows, marked as cut", result.rows.len() == 50 && result.truncated && last == Some(true));
    }
}

async fn check_shapes(report: &mut Report, client: &TiberoClient) {
    let join = "SELECT A.ID, B.ID, A.ID AS X FROM (SELECT 1 AS ID FROM DUAL) A, (SELECT 2 AS ID FROM DUAL) B";
    if let Some(result) = report.record("join with repeated column names", execute_query(client, join).await) {
        let row = result.rows.first();
        report.check("both columns keep their name", result.columns == ["ID", "ID", "X"]);
        report.check("both columns keep their value", row.is_some_and(|r| r[0] == "1" && r[1] == "2" && r[2] == "1"));
    }
    for width in [256, 600] {
        let list: Vec<_> = (0..width).map(|n| format!("{n} AS C{n}")).collect();
        let sql = format!("SELECT {} FROM DUAL CONNECT BY LEVEL <= 3", list.join(","));
        if let Some(result) = report.record(&format!("{width} columns"), execute_query(client, &sql).await) {
            let expected = (width - 1).to_string();
            let complete = result.rows.len() == 3 && result.rows.iter().all(|r| r[width - 1] == expected.as_str());
            report.check(&format!("{width} columns are complete"), complete);
        }
    }
}

async fn check_metadata_of_results(report: &mut Report, client: &TiberoClient) {
    let sql = "SELECT 1 AS N, 'x' AS T, SYSDATE AS D, TO_CLOB('c') AS C FROM DUAL WHERE 1 = 0";
    if let Some(result) = report.record("query without rows", execute_query(client, sql).await) {
        report
            .check("an empty result has its columns", result.columns == ["N", "T", "D", "C"] && result.rows.is_empty());
        report.check("and their types", result.column_types == ["NUMBER", "CHAR", "DATE", "CLOB"]);
    }
    let mut header = None;
    let result = stream_first_result_set(client, sql, None, None, |item| {
        if let TiberoStreamItem::Columns { columns, .. } = item {
            header = Some(columns.len());
        }
        Ok(())
    })
    .await;
    report.record("stream without rows", result);
    report.check("an empty stream has its columns", header == Some(4));
    // More rows than the SDK's former ceiling of one million.
    let sql = "SELECT 1 FROM (SELECT LEVEL FROM DUAL CONNECT BY LEVEL <= 1100), \
               (SELECT LEVEL FROM DUAL CONNECT BY LEVEL <= 1000)";
    let mut streamed = 0usize;
    let result = stream_first_result_set(client, sql, None, None, |item| {
        streamed += usize::from(matches!(item, TiberoStreamItem::Row(_)));
        Ok(())
    })
    .await;
    report.record("stream of 1,100,000 rows", result);
    report.check("it is complete", streamed == 1_100_000);
}

async fn check_transaction(report: &mut Report, client: &TiberoClient) {
    let Some(mut tx) = report.record("open a transaction", begin_transaction(client).await) else { return };
    let rows = tx.execute("SELECT LEVEL FROM DUAL CONNECT BY LEVEL <= 100", 10).await;
    if let Some(rows) = report.record("read in a transaction", rows) {
        report.check("its row limit is honoured and marked", rows.rows.len() == 10 && rows.truncated);
    }
    report.check("it refuses a write", tx.execute("DELETE FROM THOPTERA_NO_SUCH_TABLE", 1).await.is_err());
    report.record("roll back", tx.rollback().await);
}

/// Ends the driver processes like a crash does. The other connections of the test have one too.
async fn check_lost_driver(report: &mut Report, client: &TiberoClient) {
    let one = "SELECT 1 FROM DUAL";
    let Some(mut tx) = report.record("open a transaction before the driver ends", begin_transaction(client).await)
    else {
        return;
    };
    let mut ended = 0;
    for process in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let name = std::fs::read_to_string(process.path().join("comm")).unwrap_or_default();
        // The kernel keeps the first 15 characters of a name.
        if name.trim() == &"thoptera-tibero-driver"[..15] {
            let status = std::process::Command::new("kill").arg("-9").arg(process.file_name()).status();
            ended += usize::from(status.is_ok_and(|status| status.success()));
        }
    }
    if ended == 0 {
        // The driver runs on another computer: what ends here is the ssh that this process started.
        let parent = std::process::id().to_string();
        let status = std::process::Command::new("pkill").args(["-9", "-P", &parent, "-x", "ssh"]).status();
        ended += usize::from(status.is_ok_and(|status| status.success()));
    }
    report.check("end the driver process", ended > 0);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let commit = tx.commit().await;
    report.check("a commit without the driver has an unknown outcome", commit.is_err_and(|m| m.contains("unknown")));
    report.record("a new driver process takes over", execute_query(client, one).await);
}

/// All of this happens on connections that go through the proxy.
async fn check_recovery(report: &mut Report, config: &ConnectionConfig) {
    let server = (config.host.clone(), config.port);
    let Ok(proxy) = Proxy::start(0, server.clone()).await else { return report.check("start the proxy", false) };
    let port = proxy.port;
    // The proxy is the server here, not a tunnel: the external driver refuses tunnels.
    let config = ConnectionConfig { host: "127.0.0.1".to_string(), ..config.clone() };
    let connected = connect(&config, "127.0.0.1", port).await;
    let Some(client) = report.record("connect through the proxy", connected) else { return };
    let one = "SELECT 1 FROM DUAL";

    proxy.cut();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let first = execute_query(&client, one).await;
    report.check(
        "a cut connection is reported as lost",
        first.is_err_and(|m| m.contains("connection to Tibero was lost")),
    );
    for turn in ["next", "second", "third", "fourth", "fifth"] {
        report.record(&format!("{turn} query after the cut"), execute_query(&client, one).await);
    }
    // Every worker had a dead connection; none of the others may fail now.
    let run = || execute_query(&client, one);
    report.record("four queries at once after the cut", tokio::try_join!(run(), run(), run(), run()));

    let tx = begin_transaction(&client).await;
    if let Some(mut tx) = report.record("open a transaction after the cut", tx) {
        report.record("read in it", tx.execute(one, 1).await);
        proxy.cut();
        tokio::time::sleep(Duration::from_millis(300)).await;
        report.check("a transaction does not move to a new connection", tx.execute(one, 1).await.is_err());
        report.check("it stays ended", tx.execute(one, 1).await.is_err());
        report.check("it cannot commit", tx.commit().await.is_err());
    }
    report.record("query after the lost transaction", execute_query(&client, one).await);

    // Now the server cannot be reached at all for a while.
    proxy.accepting.abort();
    proxy.cut();
    drop(proxy);
    tokio::time::sleep(Duration::from_millis(300)).await;
    for _ in 0..3 {
        report.check("unreachable server is an error", execute_query(&client, one).await.is_err());
    }
    let Ok(proxy) = Proxy::start(port, server).await else { return report.check("restart the proxy", false) };
    report.record("query once the server is back", execute_query(&client, one).await);
    if client.is_external() {
        check_lost_driver(report, &client).await;
    }
    report.record("close the recovered pool", close(&client).await);
    drop(proxy);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires an authorized Tibero 7 instance and vendor libtbcli.so on Linux x86_64"]
async fn native_tibero_read_only() {
    // Panic text could carry a driver message, so failures below never use unwrap/expect.
    let config = match load_config() {
        Ok(config) => config,
        Err(reason) => panic!("{reason}"),
    };
    let mut report = Report { failed: 0 };
    let port = config.port;
    // Tells a network problem from a driver problem. A tunnel may accept and then close.
    let reach = tokio::time::timeout(Duration::from_secs(8), async {
        let stream = TcpStream::connect((config.host.as_str(), port)).await.map_err(|e| e.kind().to_string())?;
        let mut byte = [0u8; 1];
        match tokio::time::timeout(Duration::from_secs(1), stream.peek(&mut byte)).await {
            Ok(Ok(0)) => Err("closed at once".to_string()),
            Ok(Err(e)) => Err(e.kind().to_string()),
            _ => Ok(()),
        }
    })
    .await
    .unwrap_or_else(|_| Err("no answer".to_string()));
    if let Err(reason) = &reach {
        println!("network: {reason}");
    }
    report.record("server accepts a TCP connection", reach);
    let Some(client) = report.record("connect and authenticate", connect(&config, &config.host, port).await) else {
        panic!("no connection; nothing else was tested");
    };

    report.record("health check", test_connection(&client).await);
    expect_text(&mut report, &client, "integer", "SELECT 1 FROM DUAL", "1").await;
    expect_text(
        &mut report,
        &client,
        "28-digit decimal keeps every digit",
        "SELECT CAST('12345678901234567890.12345678' AS NUMBER(28,8)) FROM DUAL",
        "12345678901234567890.12345678",
    )
    .await;
    expect_text(
        &mut report,
        &client,
        "Unicode text",
        "SELECT 'Text \u{2014} 세금 \u{20ac}' FROM DUAL",
        "Text \u{2014} 세금 \u{20ac}",
    )
    .await;
    match execute_query(&client, "SELECT CAST(NULL AS VARCHAR2(10)), 'NULL' FROM DUAL").await {
        Ok(result) => report.check(
            "NULL is distinct from the text 'NULL'",
            result.rows.first().is_some_and(|r| r.len() == 2 && r[0].is_null() && r[1].as_str() == Some("NULL")),
        ),
        Err(message) => drop(report.record::<()>("NULL is distinct from the text 'NULL'", Err(message))),
    }
    let dates = "SELECT DATE '2024-02-29', TIMESTAMP '2024-02-29 13:14:15.123456' FROM DUAL";
    match execute_query(&client, dates).await {
        Ok(result) => {
            let text = result.rows.first().map(|r| r.iter().map(ToString::to_string).collect::<String>());
            report.check(
                "date and timestamp",
                text.is_some_and(|t| t.matches("2024-02-29").count() == 2 && t.contains("13:14:15.123456")),
            );
        }
        Err(message) => drop(report.record::<()>("date and timestamp", Err(message))),
    }
    expect_text(
        &mut report,
        &client,
        "DATE keeps its time",
        "SELECT TO_DATE('2024-02-29 13:14:15', 'YYYY-MM-DD HH24:MI:SS') FROM DUAL",
        "2024-02-29 13:14:15",
    )
    .await;
    let limited = execute_query_with_options(
        &client,
        "SELECT LEVEL FROM DUAL CONNECT BY LEVEL <= 1000",
        &[],
        Some(100),
        Some(Duration::from_secs(10)),
        None,
    )
    .await;
    if let Some(result) = report.record("row-limited query", limited) {
        report.check("row limit is honoured", result.rows.len() == 100);
        report.check("a cut result is marked as cut", result.truncated);
    }
    let wide = (1..=40).map(|i| format!("LEVEL AS C{i}")).collect::<Vec<_>>().join(", ");
    let wide = format!("SELECT {wide} FROM DUAL CONNECT BY LEVEL <= 10000");
    if let Some(result) = report.record("10000 rows of 40 columns", execute_query(&client, &wide).await) {
        let last = result.rows.last().and_then(|r| r[39].as_str().map(str::to_string));
        report.check("wide result is complete", result.rows.len() == 10_000 && last.as_deref() == Some("10000"));
    }

    for (step, limit, expected) in [("without a limit", None, 12_000), ("with a limit", Some(500), 500)] {
        let mut streamed = 0;
        let sql = "SELECT LEVEL FROM DUAL CONNECT BY LEVEL <= 12000";
        let result = stream_first_result_set(&client, sql, limit, None, |item| {
            streamed += usize::from(matches!(item, TiberoStreamItem::Row(_)));
            Ok(())
        })
        .await;
        report.record(&format!("stream {step}"), result);
        report.check(&format!("stream {step} delivers every row"), streamed == expected);
    }

    check_shapes(&mut report, &client).await;
    check_metadata_of_results(&mut report, &client).await;
    check_large_values(&mut report, &client).await;
    check_transaction(&mut report, &client).await;
    check_recovery(&mut report, &config).await;
    report.record("first pool still works", test_connection(&client).await);

    report.record("list schemas", list_schemas(&client).await.map(drop));
    let schema = client.default_schema.clone();
    report.record("list tables", list_tables(&client, &schema, None).await.map(drop));
    report.record("list objects", list_objects(&client, &schema).await.map(drop));
    // Tibero lists neither DUAL nor its own views in ALL_TAB_COLUMNS, so this needs a real
    // table. Its name stays in the process and no row of it is read.
    let sample = execute_query(&client, "SELECT OWNER, TABLE_NAME FROM ALL_TAB_COLUMNS WHERE ROWNUM = 1").await;
    if let Some(sample) = report.record("find a visible table", sample) {
        match sample.rows.first().map(|r| (r[0].as_str(), r[1].as_str())) {
            Some((Some(owner), Some(table))) => {
                let columns = report.record("read its columns", get_columns(&client, owner, table).await);
                report.check("it has a column", columns.is_some_and(|c| !c.is_empty()));
            }
            _ => println!("SKIP  read columns (the account sees no table)"),
        }
    }

    let syntax_error = execute_query(&client, "SELECT FROM WHERE").await;
    report.check("invalid SQL is reported as an error", syntax_error.is_err());
    // The guard must answer before anything reaches the server; the target does not exist either way.
    let write = execute_query(&client, "DELETE FROM THOPTERA_NO_SUCH_TABLE WHERE 1 = 0").await;
    report.check("read-only connection refuses a write", write.is_err_and(|m| m.to_lowercase().contains("read-only")));

    let token = CancellationToken::new();
    let trigger = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        trigger.cancel();
    });
    let started = Instant::now();
    let slow = "SELECT COUNT(*) FROM (SELECT LEVEL FROM DUAL CONNECT BY LEVEL <= 20000000)";
    let cancelled =
        execute_query_with_options(&client, slow, &[], Some(1), Some(Duration::from_secs(15)), Some(token)).await;
    if cancelled.is_ok() {
        println!("SKIP  cancellation (the query finished first)");
    } else {
        // This shows only that the client stopped waiting, not that the server stopped working.
        report.check("cancelled query returns control to the client", started.elapsed() < Duration::from_secs(14));
    }
    expect_text(&mut report, &client, "connection is usable after cancellation", "SELECT 2 FROM DUAL", "2").await;

    report.record("close pool", close(&client).await);
    assert_eq!(report.failed, 0, "{} read-only checks failed", report.failed);
}

#[test]
fn dotenv_values_are_taken_literally() {
    let values = parse_dotenv("# note\nexport A='x$(id)'\nB=\"p#=q\"\n\nC = plain \nD=\n");
    assert_eq!(values["A"], "x$(id)");
    assert_eq!(values["B"], "p#=q");
    assert_eq!(values["C"], "plain");
    assert_eq!(values["D"], "");
}

#[test]
fn driver_messages_are_reduced_to_a_code() {
    let message = "Tibero connect failed (code -17001, SQLSTATE 08001): scott 10.1.2.3";
    assert_eq!(vendor_code(message), "code -17001");
    assert_eq!(vendor_code("login as scott at 10.1.2.3 refused"), "no vendor code");
}

/// Needs the vendor client but no server: a listener shows that the client reads the address from the DSN file of
/// this process, also for a server that was added after the first connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires the Tibero client library"]
async fn client_reaches_every_server_in_the_process_dsn_file() {
    for _ in 0..5 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut config: ConnectionConfig = serde_json::from_value(serde_json::json!({
            "id": "offline", "name": "offline", "db_type": "tibero", "host": "127.0.0.1", "port": port,
            "username": "nobody", "password": "nothing", "database": "offline"
        }))
        .unwrap();
        config.set_tibero_settings(&client_settings());
        let attempt = tokio::spawn(async move { connect(&config, "127.0.0.1", port).await.map(drop) });
        let reached = tokio::time::timeout(Duration::from_secs(5), listener.accept()).await;
        assert!(matches!(reached, Ok(Ok(_))), "the client did not connect to the listener");
        drop(reached);
        drop(listener);
        assert!(attempt.await.unwrap().is_err());
    }
}
