//! A PostgreSQL server that lives for one test.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct Server {
    bin: PathBuf,
    data: PathBuf,
    pub port: u16,
}

impl Server {
    pub fn start(folder: &Path) -> Self {
        let bin = programs().expect("PostgreSQL's server programs: set THOPTERA_TEST_PG_BIN to their folder");
        let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).expect("a port").port();
        let server = Self { bin, data: folder.join("postgres"), port };
        let data = server.data.to_string_lossy().into_owned();
        server.run("initdb", &["-D", &data, "-U", "postgres", "-A", "trust", "--encoding=UTF8", "--no-sync"]);
        let options = format!("-p {port} -h 127.0.0.1 -c unix_socket_directories= -F");
        server.run("pg_ctl", &["-D", &data, "-w", "-l", &format!("{data}.log"), "-o", &options, "start"]);
        server
    }

    fn run(&self, program: &str, arguments: &[&str]) {
        let status = Command::new(self.bin.join(program)).args(arguments).stdout(Stdio::null()).status();
        assert!(status.expect(program).success(), "{program} failed");
    }

    /// Asks the server without the app. Values are separated by `|`, rows by lines.
    #[track_caller]
    pub fn ask(&self, sql: &str) -> String {
        self.ask_in("postgres", sql)
    }

    #[track_caller]
    pub fn ask_in(&self, database: &str, sql: &str) -> String {
        let port = self.port.to_string();
        let output = Command::new(self.bin.join("psql"))
            .args(["-h", "127.0.0.1", "-p", &port, "-U", "postgres", "-d", database])
            .args(["-XAtq", "-v", "ON_ERROR_STOP=1", "-c", sql])
            .output()
            .expect("psql");
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    /// Somebody else at work on the same server.
    pub fn start_statement(&self, sql: &str) -> std::process::Child {
        Command::new(self.bin.join("psql"))
            .args(["-h", "127.0.0.1", "-p", &self.port.to_string(), "-U", "postgres", "-d", "postgres"])
            .args(["-XAtq", "-c", sql])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("psql")
    }

    /// The app writes on its own threads.
    #[track_caller]
    pub fn wait_for(&self, sql: &str, answer: &str) {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let now = self.ask(sql);
            if now == answer {
                return;
            }
            if Instant::now() > end {
                crate::screen::fail(sql, answer, &now);
            }
        }
    }

    /// The server goes away in the middle of the work.
    pub fn stop(&self) {
        let data = self.data.to_string_lossy().into_owned();
        let _ = Command::new(self.bin.join("pg_ctl")).args(["-D", &data, "-m", "immediate", "stop"]).output();
    }

    pub fn start_again(&self) {
        let data = self.data.to_string_lossy().into_owned();
        let options = format!("-p {} -h 127.0.0.1 -c unix_socket_directories= -F", self.port);
        self.run("pg_ctl", &["-D", &data, "-w", "-l", &format!("{data}.log"), "-o", &options, "start"]);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The named folder, the bundle of DBngin, or where Linux and Homebrew keep the programs.
fn programs() -> Option<PathBuf> {
    let mut folders: Vec<PathBuf> = std::env::var_os("THOPTERA_TEST_PG_BIN").map(PathBuf::from).into_iter().collect();
    for root in ["/Users/Shared/DBngin/postgresql", "/usr/lib/postgresql", "/opt/homebrew/opt"] {
        let versions = std::fs::read_dir(root).into_iter().flatten().flatten();
        folders.extend(versions.map(|version| version.path().join("bin")));
    }
    folders.into_iter().find(|folder| ["initdb", "pg_ctl", "psql"].iter().all(|name| folder.join(name).exists()))
}
