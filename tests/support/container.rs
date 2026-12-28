//! A server in a container that is removed when the test ends.
use std::process::Command;

pub struct Container {
    id: String,
    pub port: u16,
}

impl Container {
    /// Starts `image` with its `port` published on a free port of this computer. Pull the image first.
    pub fn start(image: &str, port: u16, options: &[&str], arguments: &[&str]) -> Self {
        let local = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).expect("a port").port();
        let started = Command::new("docker")
            .args(["run", "--detach", "--pull=never", "--publish", &format!("127.0.0.1:{local}:{port}")])
            .args(options)
            .arg(image)
            .args(arguments)
            .output()
            .expect("run docker");
        assert!(started.status.success(), "{image}: {}", String::from_utf8_lossy(&started.stderr));
        Self { id: String::from_utf8_lossy(&started.stdout).trim().to_owned(), port: local }
    }

    pub fn command(&self, program: &str) -> Command {
        let mut command = Command::new("docker");
        command.args(["exec", &self.id, program]);
        command
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "--force", "--volumes", &self.id]).output();
    }
}
