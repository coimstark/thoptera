//! What Thoptera writes to a real Tibero server, on objects made for the test only.
//!
//! `DBX_TIBERO_ENV_FILE` names the connection file. `TIBERO_TEST_WRITES=1` says that objects may be
//! created on that server. `THOPTERA_TEST_INVENTORY` names a file that lists every object before it
//! exists. A run removes its objects also after a failure, and `tibero_cleans_up_an_interrupted_run`
//! removes those of a run that was killed. A name alone is never a reason to drop anything.

use super::*;
use serde_json::Value;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use thoptera_desktop::app::save_session;
use thoptera_desktop::persistence::{SavedTab, WorkspaceSession};

mod checks;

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

/// Leads `cfg` through this process. While `cut` says so, there is no network.
pub async fn through_a_proxy(
    cfg: &mut ConnectionConfig,
    cut: impl Fn() -> bool + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("proxy");
    let server = (std::mem::replace(&mut cfg.host, "127.0.0.1".into()), cfg.port);
    cfg.port = listener.local_addr().expect("address").port();
    tokio::spawn(async move {
        let mut passing = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let Ok((mut client, _)) = accepted else { continue };
                    let server = server.clone();
                    passing.spawn(async move {
                        if let Ok(mut server) = tokio::net::TcpStream::connect(server).await {
                            let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                        }
                    });
                }
                () = tokio::time::sleep(Duration::from_millis(100)) => {}
            }
            if cut() {
                passing.abort_all();
            }
        }
    })
}

fn inventory() -> PathBuf {
    let allowed = std::env::var("TIBERO_TEST_WRITES");
    assert_eq!(allowed.as_deref(), Ok("1"), "set TIBERO_TEST_WRITES=1 only where you may create objects");
    PathBuf::from(std::env::var_os("THOPTERA_TEST_INVENTORY").expect("THOPTERA_TEST_INVENTORY must name a file"))
}

struct Entry {
    kind: String,
    name: String,
    id: Option<i64>,
}

/// The connection under test, and a second one that looks at the results and cleans up.
pub struct Site {
    state: Arc<AppState>,
    cfg: ConnectionConfig,
    reader: ConnectionConfig,
    database: String,
    schema: String,
    cut: Arc<AtomicBool>,
    dir: PathBuf,
    file: PathBuf,
    run: String,
}

impl Site {
    async fn open(dir: &Path) -> Self {
        let file = inventory();
        let state = open_test_state(dir).await;
        let cut = Arc::new(AtomicBool::new(false));
        let reader = tibero_config("Reader");
        let mut cfg = tibero_config("Writer");
        let flag = cut.clone();
        through_a_proxy(&mut cfg, move || flag.load(Ordering::Relaxed)).await;
        let database = cfg.database.clone().unwrap_or_default();
        for cfg in [&cfg, &reader] {
            connect_connection(state.clone(), cfg.clone()).await.unwrap_or_else(|_| panic!("connect"));
        }
        let schemas = list_schemas(state.clone(), cfg.id.clone(), database.clone()).await;
        let schemas = schemas.unwrap_or_else(|_| panic!("schemas"));
        let schema = home_schema(&cfg, &schemas).cloned().unwrap_or_else(|| panic!("the login has a schema"));
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64;
        let run = format!("{:08X}", (now ^ u64::from(std::process::id()) << 20) as u32);
        Self { state, cfg, reader, database, schema, cut, dir: dir.to_path_buf(), file, run }
    }

    /// The name of an object of this run. At most 11 characters are left for `suffix`.
    fn name(&self, suffix: &str) -> String {
        let name = format!("COIM_TEST_{}_{suffix}", self.run);
        assert!(name.len() <= 30, "{suffix} is too long");
        name
    }

    /// What the second connection sees, as text.
    async fn seen(&self, sql: &str) -> Vec<Vec<String>> {
        self.look(sql).await.unwrap_or_else(|error| panic!("{sql}: {error}"))
    }

    async fn look(&self, sql: &str) -> Result<Vec<Vec<String>>, String> {
        let (state, id, database) = (self.state.clone(), self.reader.id.clone(), self.database.clone());
        let read = execute_sql(state, id, database, None, sql.into(), None, CancellationToken::new()).await?;
        Ok(read.rows.iter().map(|row| row.iter().map(cell_text).collect()).collect())
    }

    async fn one(&self, sql: &str) -> String {
        self.seen(sql).await.remove(0).remove(0)
    }

    /// Runs a script in the SQL editor of the connection under test.
    async fn run(&self, sql: &str) {
        assert_eq!(failed_statement(&run_all(&self.state, &self.cfg, &self.database, sql).await), None, "{sql}");
    }

    async fn refused(&self, sql: &str) -> String {
        refusal(&self.state, &self.cfg, &self.database, sql).await.unwrap_or_else(|| panic!("accepted: {sql}"))
    }

    fn write(&self, line: &str) {
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&self.file).expect("inventory");
        writeln!(file, "{line}").and_then(|()| file.sync_all()).expect("inventory");
    }

    async fn find(&self, name: &str) -> Result<Option<i64>, String> {
        let sql = format!("SELECT OBJECT_ID FROM USER_OBJECTS WHERE OBJECT_NAME = '{name}' ORDER BY OBJECT_ID");
        Ok(self.look(&sql).await?.first().and_then(|row| row[0].parse().ok()))
    }

    /// Announces an object that the application creates next.
    async fn announce(&self, kind: &str, suffix: &str) -> String {
        let name = self.name(suffix);
        assert_eq!(self.find(&name).await, Ok(None), "the name is in use, nothing was created");
        self.write(&format!("{kind} {name}"));
        name
    }

    /// Remembers the number of an object, so that cleaning up recognises it.
    async fn confirm(&self, kind: &str, name: &str) {
        let id = self.find(name).await.expect("catalog").unwrap_or_else(|| panic!("{name} was not created"));
        self.write(&format!("{kind} {name} {id}"));
    }

    /// Creates an object with the SQL editor. `$` in `sql` stands for its name.
    async fn create(&self, kind: &str, suffix: &str, sql: &str) -> String {
        let name = self.announce(kind, suffix).await;
        self.run(&sql.replace('$', &name)).await;
        self.confirm(kind, &name).await;
        name
    }

    /// The numbers of all objects of the login. Compared before and after a run.
    async fn objects(&self) -> Vec<String> {
        let rows = self.seen("SELECT OBJECT_ID FROM USER_OBJECTS WHERE OBJECT_ID IS NOT NULL").await;
        rows.into_iter().flatten().collect()
    }

    /// Drops exactly the objects of the inventory and asks the catalog afterwards. Returns how many are left.
    async fn clean(&self) -> usize {
        let text = match std::fs::read_to_string(&self.file) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return 0,
            text => text.expect("inventory"),
        };
        let mut entries: Vec<Entry> = Vec::new();
        for line in text.lines() {
            let words: Vec<_> = line.split(' ').collect();
            let [kind, name, id @ ..] = &words[..] else { continue };
            let id = id.first().and_then(|id| id.parse().ok());
            match entries.iter_mut().find(|entry| entry.name == *name) {
                // Announced again after it was dropped.
                Some(entry) => entry.id = id,
                None => entries.push(Entry { kind: kind.to_string(), name: name.to_string(), id }),
            }
        }
        // The newest first. What went away with its table is not found any more.
        for Entry { kind, name, id } in entries.iter().rev() {
            let found = self.find(name).await.expect("catalog");
            if found.is_none() || id.is_some() && *id != found {
                continue;
            }
            let more = if kind == "TABLE" { " CASCADE CONSTRAINTS PURGE" } else { "" };
            // A transaction of a lost connection can hold the table for a moment.
            for _ in 0..10 {
                if self.look(&format!("DROP {kind} {name}{more}")).await.is_ok() {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
        let mut left = 0;
        for Entry { kind, name, .. } in &entries {
            if self.find(name).await.expect("catalog").is_some() {
                println!("LEFT  {kind} {name}");
                left += 1;
            }
        }
        println!("cleaned up: {} names created, {left} left", entries.len());
        if left == 0 {
            std::fs::remove_file(&self.file).expect("inventory");
        }
        left
    }
}

/// Nothing that names the server, the login or its schema may reach the output.
fn without_names(cfg: &ConnectionConfig) -> impl Fn(String) -> String + Send + Sync + 'static {
    let names = [&cfg.password, &cfg.host, &cfg.username, cfg.database.as_ref().expect("database")];
    let mut names: Vec<String> = names.into_iter().filter(|name| !name.is_empty()).cloned().collect();
    names.push(cfg.username.to_uppercase());
    move |text| names.iter().fold(text, |text, name| text.replace(name.as_str(), "<hidden>"))
}

/// Runs `work` with the site, and keeps names out of what a failure prints.
fn on_tibero<F: Future<Output = ()> + Send + 'static>(work: impl FnOnce(Site) -> F + Send + 'static) {
    ensure_dialects_registered();
    let hide = without_names(&tibero_config("Names"));
    std::panic::set_hook(Box::new(move |panic| eprintln!("{}", hide(panic.to_string()))));
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path().to_path_buf();
    let rt = DbRuntime::new().expect("DbRuntime");
    let task = rt.handle().spawn(async move { work(Site::open(&dir).await).await });
    assert!(rt.block_on(task).is_ok(), "see above");
}

#[test]
#[ignore = "writes to a Tibero server; see tests/tibero/mod.rs"]
fn tibero_writes() {
    let file = inventory();
    assert!(!file.exists(), "run tibero_cleans_up_an_interrupted_run first");
    let only = std::env::var("THOPTERA_TEST_ONLY").unwrap_or_default();
    on_tibero(async move |site| {
        println!("run {}", site.run);
        let before = site.objects().await;
        let site = Arc::new(site);
        let mut failed = Vec::new();
        for (name, check) in checks::all(&site) {
            if !name.contains(&only) {
                continue;
            }
            let started = Instant::now();
            // A task of its own: the objects are removed even if it fails.
            let passed = tokio::spawn(check).await.is_ok();
            site.cut.store(false, Ordering::Relaxed);
            println!("{} {name} ({:.1?})", if passed { "PASS " } else { "FAIL " }, started.elapsed());
            if !passed {
                failed.push(name);
            }
        }
        let left = site.clean().await;
        let new = site.objects().await.into_iter().filter(|id| !before.contains(id)).count();
        println!("new objects in the catalog: {new}");
        assert!(left == 0 && new == 0, "objects are left on the server");
        assert!(failed.is_empty(), "{failed:?}");
    });
}

#[test]
#[ignore = "writes to a Tibero server; see tests/tibero/mod.rs"]
fn tibero_cleans_up_an_interrupted_run() {
    on_tibero(async |site| assert_eq!(site.clean().await, 0));
}

/// Prepares a table and a profile for the running application, and says afterwards what was saved there.
///
/// `THOPTERA_LIVE_DIR` is a directory made by `scripts/test-app-macos.sh`. The connection leads through
/// this process, so the application shows no real address. A file `end` in the directory ends the test.
#[test]
#[ignore = "writes to a Tibero server; see tests/tibero/mod.rs"]
fn tibero_in_the_window() {
    let file = inventory();
    assert!(!file.exists(), "run tibero_cleans_up_an_interrupted_run first");
    let dir = PathBuf::from(std::env::var_os("THOPTERA_LIVE_DIR").expect("THOPTERA_LIVE_DIR"));
    assert!(dir.join(".thoptera-test").exists());
    on_tibero(async move |site| {
        let site = Arc::new(site);
        let shown = site.clone();
        let work = tokio::spawn(async move {
            let site = shown;
            let columns = "ID NUMBER PRIMARY KEY, NAME VARCHAR2(40), AMOUNT NUMBER(12,3), AT DATE";
            let table = site.create("TABLE", "WIN", &format!("CREATE TABLE $ ({columns})")).await;
            for id in 1..=3 {
                site.run(&format!("INSERT INTO {table} VALUES ({id}, 'row {id}', {id}.125, DATE '2024-02-2{id}')"))
                    .await;
            }
            let state = profile_state(&dir.join("profile")).await;
            let cfg = ConnectionConfig { name: "Tibero (live)".into(), ..site.cfg.clone() };
            save_connection(state.clone(), cfg.clone()).await.expect("save");
            // Only the test's own table is on the screen, not the objects of the schema.
            let tab = |kind: &str, sql: Option<String>| SavedTab {
                kind: kind.into(),
                title: "Test".into(),
                connection_id: Some(cfg.id.clone()),
                database: cfg.database.clone(),
                schema: Some(site.schema.clone()),
                table: sql.is_none().then(|| table.clone()),
                sql,
                unsaved: false,
                saved_id: None,
            };
            let insert = format!("INSERT INTO {table} VALUES (9, 'from the editor', 9.5, SYSDATE)");
            let session = WorkspaceSession {
                sidebar_collapsed: true,
                active_connection_id: Some(cfg.id.clone()),
                active_database: cfg.database.clone(),
                tabs: vec![tab("grid", None), tab("query", Some(insert))],
                ..WorkspaceSession::default()
            };
            save_session(state, &session).await.expect("session");
            std::fs::write(dir.join("ready"), &table).expect("ready");
            while !dir.join("end").exists() {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            for row in site
                .seen(&format!(
                    "SELECT ID, NAME, TO_CHAR(AMOUNT), TO_CHAR(AT, 'YYYY-MM-DD HH24:MI:SS') FROM {table} ORDER BY ID"
                ))
                .await
            {
                println!("{}", row.join(" | "));
            }
        });
        let passed = work.await.is_ok();
        assert!(site.clean().await == 0 && passed);
    });
}
