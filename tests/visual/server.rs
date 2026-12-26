//! The app itself on a PostgreSQL server that lives for this test, operated with mouse and keyboard.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use gpui_kit::{MouseButton, point};
use prism_ui::prelude::*;
use thoptera_desktop::app::{AppServices, default_connection_config, save_connection};
use thoptera_desktop::workspace::ThopteraWorkspace;

use crate::shop::Screen;

struct Server {
    bin: PathBuf,
    data: PathBuf,
    port: u16,
}

impl Server {
    fn start(folder: &Path) -> Option<Self> {
        let bin = std::env::var_os("THOPTERA_TEST_PG_BIN").map(PathBuf::from).or_else(|| {
            let bundled = std::fs::read_dir("/Users/Shared/DBngin/postgresql").ok()?;
            bundled.flatten().map(|version| version.path().join("bin")).find(|bin| bin.join("initdb").exists())
        })?;
        let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).expect("a port").port();
        let server = Self { bin, data: folder.join("postgres"), port };
        let data = server.data.to_string_lossy().into_owned();
        server.run("initdb", &["-D", &data, "-U", "postgres", "-A", "trust", "--encoding=UTF8", "--no-sync"]);
        let options = format!("-p {port} -h 127.0.0.1 -c unix_socket_directories= -F");
        server.run("pg_ctl", &["-D", &data, "-w", "-l", &format!("{data}.log"), "-o", &options, "start"]);
        Some(server)
    }

    fn run(&self, program: &str, arguments: &[&str]) {
        let status = Command::new(self.bin.join(program)).args(arguments).stdout(Stdio::null()).status();
        assert!(status.expect(program).success(), "{program} failed");
    }

    /// Asks the server without the app.
    fn ask(&self, sql: &str) -> String {
        let port = self.port.to_string();
        let output = Command::new(self.bin.join("psql"))
            .args(["-h", "127.0.0.1", "-p", &port, "-U", "postgres", "-XAtq", "-v", "ON_ERROR_STOP=1", "-c", sql])
            .output()
            .expect("psql");
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let data = self.data.to_string_lossy().into_owned();
        let _ = Command::new(self.bin.join("pg_ctl")).args(["-D", &data, "-m", "immediate", "stop"]).output();
    }
}

pub fn operate(folder: &Path) {
    let Some(server) = Server::start(folder) else {
        println!("NOT RUN: the app on a PostgreSQL server. No server found; set THOPTERA_TEST_PG_BIN.");
        return;
    };
    server.ask(
        "CREATE TABLE tents (id int PRIMARY KEY, name text NOT NULL, price numeric(10,2) NOT NULL,
             CONSTRAINT price_ok CHECK (price > 0));
         INSERT INTO tents VALUES (1, 'Two-person tent', 249), (2, 'Tarp', 60)",
    );
    let runtime = thoptera_desktop::tasks::DbRuntime::new().expect("runtime");
    let services = AppServices::open_real(&runtime).expect("the test profile");
    let mut connection =
        default_connection_config(dbx_core::models::connection::DatabaseType::Postgres, "Outdoor shop");
    connection.port = server.port;
    connection.username = "postgres".into();
    connection.database = Some("postgres".into());
    runtime.block_on(save_connection(services.app_state().expect("a profile"), connection)).expect("save");

    let mut app = Screen::show(ColorMode::Light, ThopteraWorkspace::new);
    app.double_click("Outdoor shop");
    let table = app.wait_for("tents");
    app.press_mouse(table, MouseButton::Right, 1);
    app.click_at(table + point(px(40.), px(36.))); // "Design Table", the second item of the menu.
    app.click("Constraints");
    app.wait_for("price_ok");
    checks(&mut app, &server);
}

/// The window is 1440 wide, and a check's buttons and fields have no text to look for.
const EDIT: f32 = 1393.;
const DROP: f32 = 1416.;
const CONDITION: f32 = 900.;
const ROW: f32 = 29.;

fn checks(app: &mut Screen, server: &Server) {
    let stored = || {
        server.ask(
            "SELECT string_agg(conname || ' ' || pg_get_constraintdef(oid), '; ' ORDER BY conname)
             FROM pg_constraint WHERE conrelid = 'tents'::regclass AND contype = 'c'",
        )
    };
    let write = |app: &mut Screen, condition: &str| {
        let last = app.wait_for("tents_price_not_null");
        app.click_at(point(px(CONDITION), last.y + px(ROW)));
        app.press("cmd-a");
        app.type_text(condition);
    };

    app.click("Add Check");
    write(app, "length(name) > 2");
    app.click("Save (1)");
    app.wait_for("chk_tents_1");
    assert_eq!(stored(), "chk_tents_1 CHECK ((length(name) > 2)); price_ok CHECK ((price > (0)::numeric))");

    let row = app.wait_for("price_ok");
    app.click_at(point(px(EDIT), row.y));
    write(app, "price >= 10");
    app.click("Save (1)");
    app.click("Apply DDL");
    app.wait_for("CHECK (price >= 10::numeric)");
    assert_eq!(stored(), "chk_tents_1 CHECK ((length(name) > 2)); price_ok CHECK ((price >= (10)::numeric))");

    while app.messages() > 0 {} // The messages about the changes before go away by themselves.
    // The tarp costs 60, so the server refuses this. The check must stay as it was.
    let row = app.wait_for("price_ok");
    app.click_at(point(px(EDIT), row.y));
    write(app, "price > 100");
    app.click("Save (1)");
    app.click("Apply DDL");
    let end = Instant::now() + Duration::from_secs(20);
    while app.messages() == 0 {
        assert!(Instant::now() < end, "the refusal was not shown");
        std::thread::sleep(Duration::from_millis(20));
    }
    app.save("check-refused");
    assert_eq!(stored(), "chk_tents_1 CHECK ((length(name) > 2)); price_ok CHECK ((price >= (10)::numeric))");

    // Undo the draft, then drop the other check.
    let last = app.wait_for("tents_price_not_null");
    app.click_at(point(px(DROP), last.y + px(ROW)));
    let row = app.wait_for("chk_tents_1");
    app.click_at(point(px(DROP), row.y));
    while app.messages() > 0 {} // A message covers the button until it goes away.
    app.click("Save (1)");
    app.click("Apply DDL");
    app.wait_for("CHECK (price >= 10::numeric)");
    let end = Instant::now() + Duration::from_secs(20);
    while stored() != "price_ok CHECK ((price >= (10)::numeric))" {
        assert!(Instant::now() < end, "the check was not dropped: {}", stored());
        std::thread::sleep(Duration::from_millis(50));
    }
}
