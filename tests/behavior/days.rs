//! Whole stretches of work, as people have them: several steps that build on each other, with the
//! mistakes and interruptions that belong to them. What the database holds is asked without the app.
use std::path::Path;

use gpui_kit::{MouseButton, Pixels, Point, Role, point};
use prism_ui::prelude::*;

use crate::Scenario;
use crate::postgres::Server;
use crate::queries::{below, write};
use crate::rentals::{TREE, open, save};
use crate::screen::{Screen, expect};

const GRID: &str = "Data grid: paging, sort, filter";
const EDITS: &str = "Data grid: edit, insert, delete, paste";
const EDITOR: &str = "SQL editor, run, cancel, snippets";

pub const SCENARIOS: &[Scenario] = &[
    Scenario { name: "day::an_analyst_follows_a_question", feature: GRID, run: investigation },
    Scenario { name: "day::a_developer_writes_and_corrects_sql", feature: EDITOR, run: development },
    Scenario { name: "day::two_environments_stay_apart", feature: "Connections, URI parsing, test", run: environments },
    Scenario { name: "day::a_price_list_is_brought_up_to_date", feature: EDITS, run: price_list },
    Scenario { name: "day::work_is_interrupted_and_goes_on", feature: EDITOR, run: interruptions },
];

/// A harbour office: who is berthed where, and what was paid.
const HARBOUR: &str = "
    CREATE SCHEMA billing;
    CREATE TABLE boats (id int PRIMARY KEY, name text NOT NULL, flag text, length_m numeric(5,2) NOT NULL);
    INSERT INTO boats SELECT i, 'Boat ' || i, (ARRAY['SI','HR','IT',NULL])[1 + i % 4], 6 + i % 9 FROM generate_series(1, 400) i;
    INSERT INTO boats VALUES (900, 'Zlata ribica', 'SI', 11.5);
    CREATE TABLE billing.invoices (nr int PRIMARY KEY, boat_id int NOT NULL REFERENCES boats, issued date NOT NULL,
        amount numeric(10,2) NOT NULL CHECK (amount > 0), paid boolean NOT NULL);
    CREATE INDEX invoices_by_boat ON billing.invoices (boat_id);
    INSERT INTO billing.invoices SELECT i, 1 + i % 400, date '2026-01-01' + i % 300, 10 + i % 90, i % 7 <> 0
        FROM generate_series(1, 2500) i;
    INSERT INTO billing.invoices VALUES (9001, 900, '2026-11-30', 777.70, false), (9002, 900, '2026-12-01', 888.80, false);";

fn in_tree(at: Point<Pixels>) -> bool {
    at.x < px(TREE)
}

fn beside_the_tree(at: Point<Pixels>) -> bool {
    at.x > px(TREE)
}

/// Finds the schema and the table, looks at it from all sides, follows a row to where it came from,
/// asks a question of several tables, gets it wrong once, and takes the answer along.
fn investigation(folder: &Path) {
    let (_server, mut app) = open(folder, HARBOUR);
    let app = &mut app;
    app.wait_for("boats");
    app.double_click("billing");
    app.click_control(Role::TextInput, "Search");
    app.type_text("invoce"); // Mistyped, seen, corrected.
    app.press("backspace");
    app.press("backspace");
    app.type_text("ices");
    app.click_where("invoices", in_tree);
    app.double_click("invoices");
    app.wait_for("amount");
    app.click("Struct");
    app.wait_for("boat_id");
    app.click("Index");
    app.wait_for("invoices_by_boat");
    app.click("Data");
    app.wait_for("amount");

    // The dearest first.
    app.click_control(Role::Button, "Sort by amount");
    app.wait_for("888.80");
    let amount = app.still("888.80", beside_the_tree);
    let boat = point(app.wait_for("boat_id").x, amount.y);
    app.press_mouse(boat, MouseButton::Right, 1);
    app.choose("Show Only This Value");
    app.wait_until_gone("99.00");
    let amount = app.still("777.70", beside_the_tree); // The condition is above the rows now.
    app.press_mouse(point(boat.x, amount.y), MouseButton::Right, 1);
    app.choose("Open Referenced Row in boats");
    app.wait_for("Zlata ribica");
    app.wait_until_gone("Boat 1");

    app.press("main-n");
    app.replace_text("select b.name, count(*) as open_bills, sum(i.amout) as owed\nfrom boats b\njoin billing.invoices i on i.boat_id = b.id\nwhere not i.paid\ngroup by b.name\norder by owed desc\nlimit 5");
    app.press("escape");
    app.press("main-enter");
    app.wait_for_part("amout");
    app.press("main-a");
    app.put_on_clipboard("select b.name, count(*) as open_bills, sum(i.amount) as owed\r\nfrom boats b\r\n\tjoin billing.invoices i on i.boat_id = b.id\r\nwhere not i.paid\r\ngroup by b.name\r\norder by owed desc\r\nlimit 5\r\n");
    app.press("main-v");
    app.press("main-enter");
    app.wait_for_at("1666.50", below);
    app.wait_for_at("Zlata ribica", below);
    app.click("Export");
    app.choose("Copy Result as CSV");
    app.wait_for_message("Copied result as CSV");
    let taken = app.clipboard().unwrap_or_default();
    expect("the answer", taken.lines().nth(1), Some("\"Zlata ribica\",\"2\",\"1666.50\""));

    // The table that was filtered is still filtered, and the question is still written down.
    app.click_where("invoices@postgres.billing (Outdoor shop)", |_| true);
    app.wait_for("777.70");
    expect("another boat", app.sees("99.00"), false);
}

/// Several queries at once: pasted, run in parts, refused, corrected, formatted, undone, kept.
fn development(folder: &Path) {
    let (server, mut app) = open(folder, HARBOUR);
    app.wait_for("boats");
    app.press("main-n");
    // From another program: Windows line ends, a tab, a comment with a semicolon, a dollar quote.
    let pasted = "-- one; two\r\nselect 'a;b' as first;\r\n\r\nselect\t$$it's; fine$$ as second;\r\nselect count(*) as third from boats;";
    app.press("main-a");
    app.put_on_clipboard(pasted);
    app.press("main-v");
    app.press("main-shift-enter");
    app.wait_for_at("Result 3 (1)", below);
    app.press("main-enter"); // The keyboard is at the end, in the third.
    app.wait_for_at("401", below);
    app.press(if cfg!(target_os = "macos") { "cmd-up" } else { "ctrl-home" });
    app.press("main-enter");
    app.wait_for_at("a;b", below);

    // Only what is selected, although it is a part of a statement.
    app.press(if cfg!(target_os = "macos") { "cmd-down" } else { "ctrl-end" });
    for _ in 0..("select count(*) as third from boats;".len()) {
        app.press("shift-left");
    }
    app.press("main-enter");
    app.wait_for_at("401", below);

    app.press("main-n");
    write(&mut app, "update boats set flag = 'XX' were id = 1");
    app.press("main-enter");
    app.click("Execute SQL"); // It has no condition, so it asks. The person does not see why.
    app.wait_for_part("syntax error");
    expect("the boat", server.ask("select flag from boats where id = 1"), "HR");
    write(&mut app, "update boats set flag = 'XX' where id = 1");
    app.press("main-enter");
    server.wait_for("select flag from boats where id = 1", "XX");
    app.press("main-enter"); // Twice does no harm here, and is told twice.
    server.wait_for("select count(*) from boats where flag = 'XX'", "1");

    app.press("main-n");
    let long = "select id,name from boats where flag is null and length_m>8 order by id limit 3";
    write(&mut app, long);
    app.press("main-shift-l");
    let formatted = app.until("lines", |app| Some(app.sql()).filter(|sql| sql.contains('\n')));
    app.press("main-z");
    expect("undone", app.sql(), long);
    app.press("main-shift-z");
    expect("done again", app.sql(), formatted.clone());
    app.press("main-enter");
    app.wait_for_at("Result (3)", below);
    app.press("main-s");
    app.fill("Name:", "Long boats without a flag");
    app.press("enter");
    app.wait_for_message("Saved Long boats");

    // The other queries kept their text and their results.
    app.press("main-shift-[");
    expect("the second", app.sql(), "update boats set flag = 'XX' where id = 1");
    app.press("main-shift-[");
    app.wait_for_at("401", below);
    expect("the first", app.sql(), pasted);

    // The day ends. What was saved is in the list, what was not is still in its tab.
    drop(app);
    let mut app = Screen::start();
    app.click("Query 2.sql");
    expect("the second", app.sql(), "update boats set flag = 'XX' where id = 1");
    app.click("Long boats without a flag");
    expect("the third", app.sql(), formatted.as_str());
    app.press("main-w"); // It was saved, so nothing is asked.
    app.wait_until_gone("Long boats without a flag");
    app.double_click("Outdoor shop");
    app.wait_for("boats");
    app.click_control(Role::Button, "Query");
    app.double_click("Long boats without a flag");
    app.until("the saved text", |app| (app.sql() == formatted).then_some(()));
    app.press("main-enter");
    app.wait_for_at("Result (3)", below);
}

/// The same tables on a test server and on the one that counts, open side by side.
fn environments(folder: &Path) {
    let servers = ["test", "live"].map(|name| {
        let folder = folder.join(name);
        std::fs::create_dir(&folder).expect("a folder");
        let server = Server::start(&folder);
        server.ask(&format!(
            "CREATE TABLE prices (id int PRIMARY KEY, name text); INSERT INTO prices VALUES (1, 'public of {name}');
             CREATE SCHEMA old; CREATE TABLE old.prices (id int PRIMARY KEY, name text);
             INSERT INTO old.prices VALUES (1, 'old of {name}')"
        ));
        save(&server, &format!("Harbour {name}"));
        server
    });
    let [test, live] = &servers;
    let mut app = Screen::start();
    let app = &mut app;
    for name in ["test", "live"] {
        app.double_click(&format!("Harbour {name}"));
        app.wait_for_message(&format!("Connected to Harbour {name}"));
        app.wait_for_no_messages();
        // Both servers have it, and both trees are open.
        let server = app.still(&format!("Harbour {name}"), in_tree);
        let table = app.still("prices", |at| in_tree(at) && at.y > server.y);
        app.double_click_at(table);
        app.wait_for(&format!("public of {name}"));
        app.press("main-n");
        write(app, "select name || '!' as whose from prices");
        app.press("main-enter");
        app.wait_for_at(&format!("public of {name}!"), below);
    }
    let query_of = |app: &mut Screen, name: &str| {
        app.click(if name == "test" { "Query 1.sql" } else { "Query 2.sql" });
        app.wait_for_at(&format!("public of {name}!"), below);
        let whose = format!("Harbour {name}");
        app.until(&format!("a tab of {whose}"), |app| app.is_in(&whose, "postgres").then_some(()));
    };
    // Back and forth: every query shows its own answer, and says whose it is.
    for name in ["test", "live", "test", "test", "live", "test"] {
        query_of(app, name);
        let other = if name == "test" { "live" } else { "test" };
        expect("of the other server", app.sees(&format!("public of {other}!")), false);
    }
    // A change belongs to the server of its tab, not to the one that was used last.
    write(app, "update prices set name = 'changed here'");
    app.press("main-enter");
    app.click("Execute SQL");
    test.wait_for("select name from prices", "changed here");
    expect("the other server", live.ask("select name from prices"), "public of live");
    expect("the other schema", test.ask("select name from old.prices"), "old of test");

    // A transaction on one, a look at the other, and back to take it back.
    app.click("Tx");
    app.wait_for("In Tx");
    write(app, "update prices set name = 'only for now'");
    app.press("main-enter");
    app.click("Execute SQL");
    app.wait_for_part("Result (0)");
    query_of(app, "live");
    expect("a transaction here", app.sees("In Tx"), false);
    write(app, "update prices set name = 'changed there'");
    app.press("main-enter");
    app.click("Execute SQL");
    live.wait_for("select name from prices", "changed there");
    app.click("Query 1.sql");
    app.wait_for("In Tx");
    app.click("Rollback");
    app.wait_until_gone("In Tx");
    expect("after taking it back", test.ask("select name from prices"), "changed here");
    expect("the other server", live.ask("select name from prices"), "changed there");
}

/// New prices come in a spreadsheet. One of them cannot be right.
fn price_list(folder: &Path) {
    let (server, mut app) = open(
        folder,
        "CREATE TABLE berths (id int PRIMARY KEY, name text NOT NULL, price numeric(8,2) CHECK (price > 0), note text);
         INSERT INTO berths SELECT i, 'Berth ' || i, i * 10, 'note ' || i FROM generate_series(1, 9) i",
    );
    let app = &mut app;
    let stored = |ids: &str| {
        server.ask(&format!("SELECT name, price, note IS NULL, note FROM berths WHERE id IN ({ids}) ORDER BY id"))
    };
    app.double_click("berths");
    app.wait_for("Berth 9");
    let committed = |app: &mut Screen| {
        app.press("main-s");
        app.wait_until_gone("Discard");
    };

    // Some rows for a colleague, with the keyboard, and some with the mouse.
    app.click("Berth 1");
    for key in ["shift-down", "shift-down", "shift-right"] {
        app.press(key);
    }
    app.press("main-c");
    expect("copied with keys", app.clipboard().as_deref(), Some("Berth 1\t10.00\nBerth 2\t20.00\nBerth 3\t30.00"));
    let (from, to) = (app.still("50.00", beside_the_tree), app.still("Berth 4", beside_the_tree));
    app.drag(from, to);
    app.press("main-c");
    expect("copied with the mouse", app.clipboard().as_deref(), Some("Berth 4\t40.00\nBerth 5\t50.00"));
    app.click("Berth 9");
    app.press("main-c");
    expect("one cell again", app.clipboard().as_deref(), Some("Berth 9"));

    // The spreadsheet says 0 for one. All or nothing: the table keeps its old prices.
    app.click("Berth 2");
    app.put_on_clipboard("Pier 2\t21.50\r\nPier 3\t0\r\nPier 4\t43\r\n");
    app.press("main-v");
    app.wait_for("6 staged change(s)");
    app.press("main-s");
    app.wait_for_message("check");
    expect(
        "after a refusal",
        stored("2,3,4"),
        "Berth 2|20.00|f|note 2\nBerth 3|30.00|f|note 3\nBerth 4|40.00|f|note 4",
    );
    app.double_click("0");
    app.replace_text("32.10");
    app.press("enter");
    committed(app);
    expect(
        "after the correction",
        stored("2,3,4"),
        "Pier 2|21.50|f|note 2\nPier 3|32.10|f|note 3\nPier 4|43.00|f|note 4",
    );

    // No note, and an empty one, are two things.
    app.right_click("note 5");
    app.choose("Set to NULL");
    app.double_click("note 6");
    app.replace_text("");
    app.press("enter");
    committed(app);
    expect("no note and an empty one", stored("5,6"), "Berth 5|50.00|t|\nBerth 6|60.00|f|");

    // Two new ones below the last, one of them twice, which the key refuses.
    app.click("9");
    app.press("down");
    app.click_control(Role::Button, "Add Record");
    app.press("escape");
    let id = app.wait_for("# INT").x;
    let row = app.wait_for("Berth 9").y + px(22.);
    app.press_mouse(point(id, row), MouseButton::Left, 1);
    app.put_on_clipboard("10\tBuoy 10\t5\t\n9\tBuoy 11\t5\t");
    app.press("main-v");
    app.press("main-s");
    app.wait_for_message("duplicate");
    expect("the rows", server.ask("SELECT count(*) FROM berths"), "9");
    app.press_mouse(point(id, row + px(22.)), MouseButton::Left, 1);
    app.press_mouse(point(id, row + px(22.)), MouseButton::Left, 2);
    app.replace_text("11");
    app.press("enter");
    committed(app);
    expect(
        "the rows",
        server.ask("SELECT string_agg(id::text, ' ' ORDER BY id) FROM berths"),
        "1 2 3 4 5 6 7 8 9 10 11",
    );

    // Three go. The first thought was a wrong one.
    app.click("Berth 1");
    app.press("shift-down");
    app.click_control(Role::Button, "Delete Selected Records");
    app.wait_for("2 staged change(s)");
    app.click("Discard");
    app.wait_until_gone("2 staged change(s)");
    app.click("Berth 7");
    app.press("shift-down");
    app.press("shift-down");
    app.click_control(Role::Button, "Delete Selected Records");
    app.wait_for("3 staged change(s)");
    committed(app);
    expect("the rows", server.ask("SELECT string_agg(id::text, ' ' ORDER BY id) FROM berths"), "1 2 3 4 5 6 10 11");

    // Somebody else was at work too.
    server.ask("UPDATE berths SET price = 99 WHERE id = 1");
    app.click("Berth 1");
    app.press("main-r");
    app.wait_for("99.00");
}

/// Long queries, impatience, and a server that goes away twice.
fn interruptions(folder: &Path) {
    let (server, mut app) = open(folder, HARBOUR);
    let app = &mut app;
    app.wait_for("boats");
    app.press("main-n");
    let slow = "select pg_sleep(60), 'too late' as answer";
    write(app, slow);
    app.press("main-enter");
    app.press("main-enter"); // Did it take the first one?
    app.wait_for_message("still running");
    app.wait_for("Stop");
    let running = "select count(*) from pg_stat_activity where query like 'select pg_sleep%' and state = 'active'";
    server.wait_for(running, "1");
    app.press("main-n"); // Something else in the meantime.
    write(app, "select 6 * 7 as answer");
    app.press("main-enter");
    app.wait_for_at("42", below);
    app.press("main-shift-[");
    expect("the slow one", app.sql(), slow);
    app.press("main-.");
    server.wait_for(running, "0");
    app.wait_until_gone("Stop");
    write(app, "select 'at once' as answer");
    app.press("main-enter"); // And again without waiting.
    app.wait_for_at("at once", below);

    // Changes are waiting in a table and in the text when the server goes away.
    app.double_click("boats");
    app.wait_for("Boat 1");
    app.double_click("Boat 1");
    app.replace_text("Galeb");
    app.press("enter");
    app.wait_for("1 staged change(s)");
    server.stop();
    app.press("main-s");
    app.wait_for_message("");
    app.wait_for("Galeb");
    app.wait_for("1 staged change(s)");
    app.wait_for_no_messages();
    app.click("Query 1.sql");
    write(app, "select name || ' is back' as answer from boats where id = 1");
    app.press("main-enter");
    app.wait_for_part("failed");
    server.start_again();
    app.press("main-enter");
    app.wait_for_at("Boat 1 is back", below); // Nothing was written behind the person's back.
    app.click_where("boats@postgres.public (Outdoor shop)", |_| true);
    app.wait_for("Galeb");
    app.press("main-s");
    server.wait_for("select name from boats where id = 1", "Galeb");

    // Away in the middle of writing: a colleague holds the row, so the change waits, and is lost.
    app.wait_until_gone("1 staged change(s)");
    let mut colleague = server.start_statement("begin; update boats set flag = 'AT' where id = 2; select pg_sleep(60)");
    server.wait_for("select count(*) from pg_stat_activity where query like '%pg_sleep(60)' and state = 'active'", "1");
    app.double_click("Boat 2");
    app.replace_text("Delfin");
    app.press("enter");
    app.press("main-s");
    server.wait_for("select count(*) from pg_stat_activity where wait_event_type = 'Lock'", "1");
    server.stop();
    let _ = colleague.wait();
    app.wait_for_message("");
    app.wait_for("1 staged change(s)");
    server.start_again();
    expect("the boat", server.ask("select name from boats where id = 2"), "Boat 2");
    app.settle();
    expect("not written again by itself", server.ask("select name from boats where id = 2"), "Boat 2");
    app.wait_for_no_messages();
    app.press("main-s");
    server.wait_for("select name from boats where id = 2", "Delfin");
}
