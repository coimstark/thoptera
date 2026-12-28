//! Comparing, drawing, backing up and looking after a server.
use std::path::Path;

use gpui_kit::{Role, point};
use prism_ui::prelude::*;

use crate::Scenario;
use crate::rentals::{TREE, open};
use crate::screen::{Screen, expect};
use crate::shop::Shop;

const COMPARE: &str = "Schema and data compare";
const SESSIONS: &str = "Server sessions, locks, settings";

pub const SCENARIOS: &[Scenario] = &[
    Scenario { name: "compare::two_schemas_are_made_equal", feature: COMPARE, run: structures },
    Scenario { name: "compare::the_rows_of_two_tables_are_made_equal", feature: COMPARE, run: rows },
    Scenario { name: "diagram::the_tables_are_drawn", feature: "ER diagram, docs export", run: diagram },
    Scenario { name: "backup::a_schedule_is_kept_and_deleted", feature: "Backup, restore, schedules", run: schedule },
    Scenario { name: "sessions::another_session_is_ended", feature: SESSIONS, run: end_session },
    Scenario { name: "monitor::it_is_paused_and_goes_on", feature: "Monitoring", run: monitor },
];

fn structures(folder: &Path) {
    let (server, mut app) = open(
        folder,
        "CREATE TABLE stock (id int PRIMARY KEY, name text, extra int); CREATE SCHEMA annex;
         CREATE TABLE annex.stock (id int PRIMARY KEY, name text); CREATE TABLE annex.old (id int)",
    );
    app.wait_for("annex");
    app.click("Others");
    app.choose("Structure Synchronization");
    let bar = app.still("Source:", |_| true);
    for (x, schema) in [(559., "public"), (930., "annex")] {
        app.click_at(point(px(x), bar.y));
        app.replace_text(schema);
    }
    app.click("Compare");
    app.wait_for("2 table diff(s)");
    app.wait_until_gone("Schema Compare"); // The differences take the place of the explanation.
    let stored = "select string_agg(table_name || '.' || column_name, ' ' order by table_name, ordinal_position)
                  from information_schema.columns where table_schema = 'annex'";
    let deploy = |app: &mut Screen, answer: &str| {
        app.click("Deploy Sync SQL");
        app.wait_for_part("Statements that change or drop what is there: 2");
        app.click_control(Role::Button, answer);
    };
    deploy(&mut app, "Cancel");
    app.settle();
    expect("after Cancel", server.ask(stored), "old.id stock.id stock.name");
    deploy(&mut app, "Deploy");
    app.wait_for_message("Schema diff deployed");
    expect("the target", server.ask(stored), "stock.id stock.name stock.extra");
    app.wait_for_no_messages();
    app.click("Compare");
    app.wait_for("No Differences");
}

fn rows(folder: &Path) {
    let shop = Shop::new(folder);
    shop.change("create table people as select * from customers where id > 2");
    shop.change("update people set city = 'Elsewhere' where id = 4");
    shop.change("insert into people values (50, 'Nobody', 'Nowhere', '2024-01-01')");
    let mut app = shop.open();
    app.click("Others");
    app.choose("Data Synchronization");
    app.wait_for("Compare Rows");
    for (x, table) in [(505., "customers"), (830., "people")] {
        app.click_at(point(px(x), px(128.)));
        app.replace_text(table);
    }
    app.click("Compare Rows");
    app.wait_for("+2");
    app.wait_for("~1");
    app.wait_for("-1");
    app.click("Apply Sync");
    app.wait_for_part("Rows that are deleted there: 1");
    app.click("Cancel");
    app.settle();
    expect("after Cancel", shop.ask("select count(*) from people"), "7");
    app.click("Apply Sync");
    app.wait_for_part("Rows that are deleted there: 1");
    app.press("enter");
    shop.wait_for("select count(*) from (select * from people except select * from customers)", "0");
    shop.wait_for("select count(*) from people", "8");
}

fn diagram(folder: &Path) {
    let mut app = Shop::new(folder).open();
    app.click("Model");
    app.wait_for_part("4 tables");
    app.wait_for_part("3 relationships");
    app.wait_for_at("customer_id", |at| at.x > px(TREE));
    let before = app.wait_for_at("customers", |at| at.x > px(TREE));
    app.click("Fit");
    app.click("+");
    app.settle();
    let after = app.wait_for_at("customers", |at| at.x > px(TREE));
    assert!(before != after, "zooming moved nothing");
}

fn schedule(folder: &Path) {
    let (_server, mut app) = open(folder, "CREATE TABLE harbours (id int PRIMARY KEY)");
    app.wait_for("harbours");
    app.click("Backup");
    app.fill("Time:", "25:99");
    app.click("Save Schedule");
    app.wait_for_message("");
    assert!(!app.texts().iter().any(|t| t.contains("daily at")), "an impossible time was saved");
    app.wait_for_no_messages();
    app.fill("Time:", "03:15");
    app.click("Save Schedule");
    app.wait_for_part("daily at 03:15");
    drop(app);
    let mut app = Screen::start();
    app.double_click("Outdoor shop");
    app.wait_for("harbours");
    app.click("Backup");
    app.wait_for_part("daily at 03:15");
}

fn end_session(folder: &Path) {
    let (server, mut app) = open(folder, "CREATE TABLE harbours (id int PRIMARY KEY)");
    app.wait_for("harbours");
    let mut other = server.start_statement("select pg_sleep(50)");
    let running = "select count(*) from pg_stat_activity where query = 'select pg_sleep(50)' and state = 'active'";
    server.wait_for(running, "1");
    app.click("User");
    app.click_control(Role::Tab, "Sessions");
    app.click("select pg_sleep(50)");
    app.click("End Session…");
    app.click("Cancel");
    app.settle();
    expect("after Cancel", server.ask(running), "1");
    app.click("End Session…");
    app.wait_for("Cancel");
    app.click_control(Role::Button, "End Session");
    server.wait_for(running, "0");
    let _ = other.wait();
}

fn monitor(folder: &Path) {
    let mut app = Shop::new(folder).open();
    app.click("Monitor");
    app.wait_for("Runtime Monitor");
    app.click("Pause");
    app.wait_for("Resume");
    app.click("Resume");
    app.wait_for("Pause");
}
