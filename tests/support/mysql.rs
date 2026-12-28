//! A MariaDB or MySQL server that lives for one test.
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::container::Container;

enum Runs {
    Program(Child, PathBuf),
    Container(Container),
}

pub struct Server {
    runs: Runs,
    pub port: u16,
}

/// The account of every such server.
pub const USER: &str = "root";
pub const PASSWORD: &str = "synthetic";

fn program(names: &[&str]) -> PathBuf {
    let dirs = std::env::var_os("THOPTERA_TEST_MYSQL_BIN")
        .map(PathBuf::from)
        .into_iter()
        .chain(["/usr/sbin", "/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from));
    let mut found = dirs.flat_map(|dir| names.iter().map(move |name| dir.join(name))).filter(|path| path.is_file());
    found.next().unwrap_or_else(|| panic!("{names:?}: set THOPTERA_TEST_MYSQL_BIN to the folder of MariaDB's programs"))
}

impl Server {
    pub fn mariadb(folder: &Path) -> Self {
        let server = program(&["mariadbd"]);
        let base = format!("--basedir={}", server.ancestors().nth(2).expect("installation directory").display());
        let data = format!("--datadir={}", folder.join("mariadb").display());
        // A server that starts deletes the temporary tables it finds here, of other servers too.
        let tmp = folder.join("mariadb-tmp");
        std::fs::create_dir_all(&tmp).expect("temporary folder");
        let tmp = format!("--tmpdir={}", tmp.display());
        let installed = Command::new(program(&["mariadb-install-db", "../scripts/mariadb-install-db"]))
            .args(["--no-defaults", "--auth-root-authentication-method=normal", &base, &data, &tmp])
            .output()
            .expect("run mariadb-install-db");
        assert!(installed.status.success(), "{}", String::from_utf8_lossy(&installed.stderr));
        let first = folder.join("first.sql");
        std::fs::write(&first, format!("ALTER USER 'root'@'localhost' IDENTIFIED BY '{PASSWORD}';\n")).expect("write");
        let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).expect("a port").port();
        let process = Command::new(server)
            .args(["--no-defaults", &base, &data, &tmp, "--bind-address=127.0.0.1", "--character-set-server=utf8mb4"])
            .args([format!("--port={port}"), format!("--socket={}", folder.join("m.sock").display())])
            .arg(format!("--init-file={}", first.display()))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start mariadbd");
        Self { runs: Runs::Program(process, program(&["mariadb"])), port }.ready()
    }

    pub fn mysql() -> Self {
        let password = format!("--env=MYSQL_ROOT_PASSWORD={PASSWORD}");
        let container = Container::start("mysql:8.4", 3306, &[&password], &[]);
        let port = container.port;
        Self { runs: Runs::Container(container), port }.ready()
    }

    fn ready(self) -> Self {
        let end = Instant::now() + Duration::from_secs(90);
        while let Err(said) = self.try_ask("SELECT 1") {
            assert!(Instant::now() < end, "the server does not answer: {said}");
            std::thread::sleep(Duration::from_millis(50));
        }
        self
    }

    fn client(&self) -> Command {
        let mut client = match &self.runs {
            Runs::Program(_, client) => Command::new(client),
            Runs::Container(container) => container.command("mysql"),
        };
        // Inside of a container it listens at its usual port. A socket would answer too early there.
        let port = if matches!(self.runs, Runs::Container(_)) { 3306 } else { self.port };
        client.args(["--no-defaults", "--protocol=TCP", "-h127.0.0.1", &format!("-P{port}"), &format!("-u{USER}")]);
        client.args([&format!("-p{PASSWORD}"), "--default-character-set=utf8mb4", "-N", "-r", "-B"]);
        client
    }

    fn try_ask(&self, sql: &str) -> Result<String, String> {
        let output = self.client().args(["-e", sql]).output().expect("the client");
        let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
        if output.status.success() { Ok(said(&output.stdout)) } else { Err(said(&output.stderr)) }
    }

    /// Asks the server without the app. Values are separated by tabs, rows by lines.
    #[track_caller]
    pub fn ask(&self, sql: &str) -> String {
        self.try_ask(sql).unwrap_or_else(|said| panic!("{sql}: {said}"))
    }

    /// The app writes on its own threads.
    #[track_caller]
    pub fn wait_for(&self, sql: &str, answer: &str) {
        let end = Instant::now() + Duration::from_secs(15);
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
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Runs::Program(process, _) = &mut self.runs {
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}
