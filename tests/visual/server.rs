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
        self.ask_in("postgres", sql)
    }

    fn ask_in(&self, database: &str, sql: &str) -> String {
        let port = self.port.to_string();
        let output = Command::new(self.bin.join("psql"))
            .args([
                "-h",
                "127.0.0.1",
                "-p",
                &port,
                "-U",
                "postgres",
                "-d",
                database,
                "-XAtq",
                "-v",
                "ON_ERROR_STOP=1",
                "-c",
                sql,
            ])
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
        "CREATE TABLE tents (id int PRIMARY KEY, name text NOT NULL, price numeric(10,2) NOT NULL, note text,
             CONSTRAINT price_ok CHECK (price > 0));
         INSERT INTO tents VALUES (1, 'Two-person tent', 249, 'last year'), (2, 'Tarp', 60, NULL);
         CREATE TABLE rentals (nr int PRIMARY KEY, tent_id int NOT NULL REFERENCES tents, days int NOT NULL);
         INSERT INTO rentals VALUES (501, 2, 77), (502, 2, 14)",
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
    triggers(&mut app, &server);
    app.double_click("tents");
    app.wait_for("Tarp");
    rows(&mut app, &server);
    // Now there are the tents 2 and 3, and two rentals of the second.
    app.double_click("rentals");
    app.wait_for("77");
    filter_and_follow(&mut app);
    build_query(&mut app);
    build_union(&mut app);
    column_privileges(&mut app, &server);
    foreign_key(&mut app, &server);
    transfer(&mut app, &server);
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
    wait_for_message(app);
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

/// Adds a trigger as text, and changes it into one that the server refuses.
fn triggers(app: &mut Screen, server: &Server) {
    server.ask("CREATE FUNCTION note() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'");
    let stored =
        || server.ask("SELECT string_agg(pg_get_triggerdef(oid), '; ') FROM pg_trigger WHERE NOT tgisinternal");
    let write = |app: &mut Screen, label: &str, sql: &str| {
        let row = app.wait_for(label);
        app.click_at(row + point(px(200.), px(80.)));
        app.press("cmd-a");
        app.type_text(sql);
    };
    let definition = |function: &str| {
        format!("CREATE TRIGGER noted BEFORE UPDATE OF price ON public.tents FOR EACH ROW EXECUTE FUNCTION {function}")
    };
    let expected = definition("note()");

    while app.messages() > 0 {}
    app.click("Triggers");
    app.click("Add Trigger");
    write(app, "New trigger", &expected);
    app.click("Save (2)");
    app.wait_for("BEFORE UPDATE");
    assert_eq!(stored(), expected);

    while app.messages() > 0 {}
    let row = app.wait_for("noted");
    app.click_at(point(px(EDIT), row.y));
    write(app, "noted", &definition("missing()"));
    app.click("Save (3)");
    app.click("Apply DDL");
    wait_for_message(app);
    app.save("trigger-refused");
    assert_eq!(stored(), expected, "the old trigger must stay");

    while app.messages() > 0 {}
    let row = app.wait_for("noted");
    app.click_at(point(px(DROP), row.y)); // Undo the draft, then drop the trigger.
    let row = app.wait_for("BEFORE UPDATE");
    app.click_at(point(px(DROP), row.y));
    app.click("Save (1)");
    app.click("Apply DDL");
    app.wait_for("No triggers");
    assert_eq!(stored(), "");
    server.ask("DROP FUNCTION note()");
    while app.messages() > 0 {}
}

#[track_caller]
fn wait_for_message(app: &mut Screen) {
    let end = Instant::now() + Duration::from_secs(20);
    while app.messages() == 0 {
        if Instant::now() > end {
            app.save("no-message");
            panic!("no message was shown, see no-message.png");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The buttons under the grid have icons only.
const ADD_ROW: (f32, f32) = (261., 861.);
const DELETE_ROW: (f32, f32) = (283., 861.);
const GRID_ROW: f32 = 22.;

/// Edits rows in the grid. The table accepts prices from 10.
fn rows(app: &mut Screen, server: &Server) {
    let stored = || server.ask("SELECT string_agg(t::text, ' ' ORDER BY id) FROM tents t");
    let wait_for_rows = |app: &mut Screen, expected: &str| {
        let end = Instant::now() + Duration::from_secs(20);
        while stored() != expected {
            assert!(Instant::now() < end, "stored: {}, expected: {expected}", stored());
            app.frame();
            std::thread::sleep(Duration::from_millis(20));
        }
        // The grid can be edited again when it was told, and has loaded the rows anew.
        wait_for_message(app);
        while app.messages() > 0 {}
        app.wait_for("Big tarp's");
    };
    let edit = |app: &mut Screen, cell: &str, value: &str| {
        app.double_click(cell);
        app.press("cmd-a");
        app.type_text(value);
        app.press("enter");
    };

    edit(app, "Tarp", "Big tarp's");
    assert!(stored().contains("(2,Tarp,60.00,)"), "an edit was written before it was committed");
    app.click("Commit");
    wait_for_rows(app, "(1,\"Two-person tent\",249.00,\"last year\") (2,\"Big tarp's\",60.00,)");

    edit(app, "60.00", "5");
    app.click("Commit");
    wait_for_message(app);
    app.save("edit-refused");
    assert!(stored().contains(",60.00,"));
    app.wait_for("5"); // What was typed is still there to be corrected.
    while app.messages() > 0 {}
    app.click("Discard");
    app.wait_for("60.00");

    // "Set to NULL", the second item of the menu.
    let note = app.wait_for("last year");
    app.press_mouse(note, MouseButton::Right, 1);
    app.save("cell-menu");
    app.click_at(note + point(px(40.), px(36.)));
    app.click("Commit");
    wait_for_rows(app, "(1,\"Two-person tent\",249.00,) (2,\"Big tarp's\",60.00,)");

    app.click_at(point(px(ADD_ROW.0), px(ADD_ROW.1)));
    app.wait_for("Commit");
    for (column, value) in [("# INT", "3"), ("T TEXT", "Hammock"), ("# DEC", "45.5")] {
        let cell = point(app.wait_for(column).x, app.wait_for("Big tarp's").y + px(GRID_ROW));
        app.click_at(cell);
        app.press_mouse(cell, MouseButton::Left, 2);
        app.press("cmd-a");
        app.type_text(value);
        app.press("enter");
    }
    app.save("row-added");
    app.click("Commit");
    wait_for_rows(app, "(1,\"Two-person tent\",249.00,) (2,\"Big tarp's\",60.00,) (3,Hammock,45.50,)");

    app.click("Two-person tent");
    app.click_at(point(px(DELETE_ROW.0), px(DELETE_ROW.1)));
    app.save("row-deleted");
    app.click("Commit");
    wait_for_rows(app, "(2,\"Big tarp's\",60.00,) (3,Hammock,45.50,)");
}

/// Narrows the rentals by a value, then goes along the foreign key to the tent.
fn filter_and_follow(app: &mut Screen) {
    let days = app.wait_for("77");
    app.press_mouse(days, MouseButton::Right, 1);
    app.click_at(days + point(px(40.), px(67.))); // "Show Only This Value"
    app.wait_until_gone("14");
    app.save("filtered");

    let tent = point(app.wait_for("tent_id").x, app.wait_for("77").y);
    app.press_mouse(tent, MouseButton::Right, 1);
    app.save("reference-menu");
    app.click_at(tent + point(px(40.), px(14.))); // "Open Referenced Row in tents"
    app.wait_for("Big tarp's");
    app.wait_until_gone("Hammock");
    app.save("referenced-row");
}

/// Where the tree ends, and the builder's list of tables.
const TREE: f32 = 248.;
const TABLES: f32 = 449.;

/// Joins two tables in the query builder, and runs what it wrote.
fn build_query(app: &mut Screen) {
    app.click("New Query");
    app.press("cmd-a");
    app.press("backspace");
    app.click("Builder");
    // The names are in the tree on the left as well, and in the pane on the right.
    for table in ["rentals", "tents"] {
        let entry = app.wait_for_at(table, |at| (px(TREE)..px(TABLES)).contains(&at.x));
        app.click_at(entry);
        app.press_mouse(entry, MouseButton::Left, 2);
    }
    // The box before a column, on the first card and on the second.
    for (column, card) in [("days", 0.), ("name", 240.)] {
        let row = app.wait_for_at(column, |at| at.x > px(TABLES + card));
        app.click_at(point(px(TABLES + card + 34.), row.y));
    }
    app.save("builder");
    app.click("Insert into Editor");
    app.click("Run");
    app.wait_for("Result (2)");
    app.wait_for("77");
    app.wait_for("14");
    app.wait_for("Big tarp's");
    app.save("builder-result");
}

/// The days of the rentals and the numbers of the tents, in one list.
fn build_union(app: &mut Screen) {
    app.click("New Query");
    app.press("cmd-a");
    app.press("backspace");
    app.click("Builder");
    let show = |app: &mut Screen, table: &str, column: &str| {
        let entry = app.wait_for_at(table, |at| (px(TREE)..px(TABLES)).contains(&at.x));
        app.click_at(entry);
        app.press_mouse(entry, MouseButton::Left, 2);
        let row = app.wait_for_at(column, |at| at.x > px(TABLES));
        app.click_at(point(px(TABLES + 34.), row.y));
    };
    show(app, "rentals", "days");
    app.click("Union");
    show(app, "tents", "id");
    app.wait_for("SELECT 2");
    app.save("builder-union");
    app.click("Insert into Editor");
    app.click("Run");
    app.wait_for("Result (4)");
}

/// Lets an account read one column, and looks at the server.
fn column_privileges(app: &mut Screen, server: &Server) {
    server.ask("CREATE ROLE clerk LOGIN");
    app.click("User");
    app.click("clerk");
    app.click("Column Privileges…");
    app.press("tab");
    app.type_text("tents");
    app.save("column-privileges-ask");
    app.click("Show");
    app.wait_for("clerk on public.tents");
    let privilege = app.wait_for("SELECT");
    let column = app.wait_for_at("price", |at| at.x > px(TREE));
    app.click_at(point(privilege.x, column.y));
    app.save("column-privileges");
    app.click("Apply…");
    app.click("Apply");
    wait_for_message(app);
    app.save("column-privileges-applied");
    let has = "SELECT string_agg(attname, ' ') FROM pg_attribute WHERE attrelid = 'tents'::regclass
               AND attnum > 0 AND has_column_privilege('clerk', attrelid, attnum, 'SELECT')";
    assert_eq!(server.ask(has), "price");
    while app.messages() > 0 {}
    server.ask("DROP OWNED BY clerk; DROP ROLE clerk");
}

/// Adds a foreign key: first one the rows refuse, then a correct one.
fn foreign_key(app: &mut Screen, server: &Server) {
    let stored = || {
        server.ask(
            "SELECT string_agg(conname || ' ' || pg_get_constraintdef(oid), '; ' ORDER BY conname)
             FROM pg_constraint WHERE conrelid = 'rentals'::regclass AND contype = 'f'",
        )
    };
    let table = app.wait_for_at("rentals", |at| at.x < px(TREE));
    app.press_mouse(table, MouseButton::Right, 1);
    app.click_at(table + point(px(40.), px(36.))); // "Design Table"
    app.click("Foreign Keys");
    app.wait_for("rentals_tent_id_fkey");
    app.click("Add Foreign Key");
    // The fields of the new key, under the row of the existing one.
    let fill = |app: &mut Screen, x: f32, value: &str| {
        let row = app.wait_for("rentals_tent_id_fkey");
        app.click_at(point(px(x), row.y + px(31.)));
        app.press("cmd-a");
        app.type_text(value);
    };
    fill(app, 500., "nr"); // There is no tent 501.
    fill(app, 718., "tents");
    fill(app, 835., "id");
    // The existing key says the same, one row higher.
    let row = app.wait_for("rentals_tent_id_fkey");
    let action = app.wait_for_at("ON DELETE NO ACTION", |at| at.y > row.y + px(10.));
    app.click_at(action);
    app.wait_for("ON DELETE CASCADE");
    while app.messages() > 0 {}
    app.click("Save (1)");
    wait_for_message(app);
    app.save("key-refused");
    assert_eq!(stored(), "rentals_tent_id_fkey FOREIGN KEY (tent_id) REFERENCES tents(id)");

    while app.messages() > 0 {}
    fill(app, 500., "tent_id");
    app.click("Save (1)");
    app.wait_for("fk_rentals_1");
    app.save("key-added");
    assert_eq!(
        stored(),
        "fk_rentals_1 FOREIGN KEY (tent_id) REFERENCES tents(id) ON DELETE CASCADE; \
         rentals_tent_id_fkey FOREIGN KEY (tent_id) REFERENCES tents(id)"
    );
}

/// Copies a table to another database, with one column under another name and one left out.
fn transfer(app: &mut Screen, server: &Server) {
    server.ask("CREATE DATABASE annex");
    while app.messages() > 0 {}
    app.click("Transfer");
    let from = app.wait_for("From");
    app.click_at(point(px(660.), from.y - px(28.)));
    app.press("down");
    app.press("enter");
    for (x, value) in [(648., "annex"), (784., "public")] {
        app.click_at(point(px(x), from.y));
        app.press("cmd-a");
        app.type_text(value);
    }
    app.click("Choose Tables\u{2026}");
    let table = app.wait_for_at("rentals", |at| at.x > px(TREE) && at.x < px(TABLES) && at.y > from.y);
    app.click_at(table);
    app.click("Map Columns\u{2026}");
    app.wait_for("Target column");
    for (column, name) in [("days", Some("length_days")), ("tent_id", None)] {
        let row = app.wait_for_at(column, |at| at.x > px(TREE) && at.y > from.y);
        app.click_at(point(px(760.), row.y));
        app.press("cmd-a");
        match name {
            Some(name) => app.type_text(name),
            None => app.press("backspace"),
        }
    }
    app.save("transfer-map");
    app.click("Run Transfer");
    app.wait_for("Copied 2 rows in 1 table.");
    app.save("transfer-done");
    let copied = "SELECT string_agg(r::text, ' ' ORDER BY nr) FROM rentals r";
    assert_eq!(server.ask_in("annex", copied), "(501,77) (502,14)");
    let columns = "SELECT string_agg(attname, ' ' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'rentals'::regclass AND attnum > 0";
    assert_eq!(server.ask_in("annex", columns), "nr length_days");
}
