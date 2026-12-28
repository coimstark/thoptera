//! A MongoDB server that lives for one test, in a container.
use std::time::{Duration, Instant};

use crate::container::Container;

pub struct Server {
    container: Container,
    pub port: u16,
}

impl Server {
    pub fn start() -> Self {
        let container = Container::start("mongo:8.0", 27017, &[], &["--bind_ip_all"]);
        let port = container.port;
        let server = Self { container, port };
        let end = Instant::now() + Duration::from_secs(60);
        while let Err(said) = server.try_ask("db.runCommand({ping: 1}).ok") {
            assert!(Instant::now() < end, "the server does not answer: {said}");
        }
        server
    }

    fn try_ask(&self, script: &str) -> Result<String, String> {
        let output = self.container.command("mongosh").args(["--quiet", "shop", "--eval", script]).output();
        let output = output.expect("mongosh");
        let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
        if output.status.success() { Ok(said(&output.stdout)) } else { Err(said(&output.stderr)) }
    }

    /// Asks the server without the app: what the last expression says in the database `shop`.
    #[track_caller]
    pub fn ask(&self, script: &str) -> String {
        self.try_ask(script).unwrap_or_else(|said| panic!("{script}: {said}"))
    }

    #[track_caller]
    pub fn wait_for(&self, script: &str, answer: &str) {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let now = self.ask(script);
            if now == answer {
                return;
            }
            if Instant::now() > end {
                crate::screen::fail(script, answer, &now);
            }
        }
    }
}
