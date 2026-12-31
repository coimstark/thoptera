//! Writing statements, running them, stopping them and finding them again.
use std::path::Path;

use gpui_kit::{Pixels, Point, Role};
use prism_ui::prelude::*;

use crate::Scenario;
use crate::rentals::{TREE, open};
use crate::screen::{Screen, expect};
use crate::shop::Shop;

const fn scenario(name: &'static str, run: fn(&Path)) -> Scenario {
    Scenario { name, feature: "SQL editor, run, cancel, snippets", run }
}

pub const SCENARIOS: &[Scenario] = &[
    Scenario { name: "parameters::a_saved_query_becomes_a_form", feature: "Parameterized queries", run: form },
    scenario("query::a_mistake_is_shown_and_corrected", a_mistake_is_shown_and_corrected),
    scenario("query::only_the_statement_at_the_cursor_runs", only_the_statement_at_the_cursor_runs),
    scenario("query::a_batch_stops_at_its_mistake", a_batch_stops_at_its_mistake),
    scenario("query::a_long_statement_is_stopped", a_long_statement_is_stopped),
    scenario("query::stopping_one_leaves_the_others", stopping_one_leaves_the_others),
    scenario("query::the_history_brings_a_statement_back", the_history_brings_a_statement_back),
    scenario("query::a_result_is_copied", a_result_is_copied),
    Scenario { name: "query::a_plan_is_shown", feature: "Explain", run: a_plan_is_shown },
    Scenario { name: "query::a_transaction_is_taken_back_and_kept", feature: "Manual transactions", run: transaction },
    Scenario { name: "query::a_schema_decides_which_table_is_meant", feature: "Object tree", run: schemas },
    scenario("query::a_wrong_name_is_marked_and_mended", a_wrong_name_is_marked_and_mended),
    scenario("query::a_name_leads_to_its_table_and_uses", a_name_leads_to_its_table_and_uses),
    scenario("completion::schemas_of_a_server_are_told_apart", completion_with_schemas),
];

pub fn write(app: &mut Screen, sql: &str) {
    app.replace_text(sql);
    app.press("escape");
}

/// Where results are, under the text.
pub fn below(at: Point<Pixels>) -> bool {
    at.y > px(500.)
}

fn a_mistake_is_shown_and_corrected(folder: &Path) {
    let mut app = Shop::new(folder).query();
    write(&mut app, "select nam from products");
    app.press("main-enter");
    app.wait_for_part("no such column");
    app.click("Query 1.sql");
    write(&mut app, "select name from products");
    app.press("main-enter");
    app.wait_for_at("Two-person tent", below);
}

fn a_wrong_name_is_marked_and_mended(folder: &Path) {
    let mut app = Shop::new(folder).query();
    write(&mut app, "select nam from products where price > 1");
    app.wait_for("products has no column called nam.");
    app.press("home");
    for _ in 0..8 {
        app.press("right");
    }
    app.press("alt-enter");
    app.wait_for("Change to name");
    app.press("enter");
    app.until("the right name", |app| (app.sql() == "select name from products where price > 1").then_some(()));
    app.wait_until_gone("products has no column called nam.");
    app.press("main-enter");
    app.wait_for_at("Two-person tent", below);
    // What the shop does not have at all is said too, and a condition that is never true.
    write(&mut app, "select * from produts;\nselect name from products where price = null");
    app.wait_for("main has no table or view called produts.");
    app.wait_for("and 1 more");
}

fn a_name_leads_to_its_table_and_uses(folder: &Path) {
    let mut app = Shop::new(folder).query();
    write(&mut app, "select name from products");
    app.press("shift-f12");
    app.wait_for_part("found");
    app.wait_for("Find in Database");
    app.click("Query 1.sql");
    app.wait_for("select name from products");
    app.press("f12");
    // The table opens beside the query.
    app.wait_for("Two-person tent");
}

fn only_the_statement_at_the_cursor_runs(folder: &Path) {
    let mut app = Shop::new(folder).query();
    write(&mut app, "select 'first' as a;\nselect 'second' as b;\nselect 'third' as c");
    app.press("up");
    app.press("main-enter");
    app.wait_for_at("second", below);
    expect("the others", (app.sees("first"), app.sees("third")), (false, false));
}

fn a_batch_stops_at_its_mistake(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.query();
    write(
        &mut app,
        "insert into customers values (90, 'Kite', 'Porto', '2024-01-01');\ninsert into nowhere values (1);\ninsert into customers values (91, 'Late', 'Porto', '2024-01-01')",
    );
    app.press("main-shift-enter");
    app.wait_for_part("no such table");
    expect("the rows", shop.ask("select count(*) from customers where id >= 90"), "1");
}

fn a_long_statement_is_stopped(folder: &Path) {
    let (server, mut app) = open(folder, "CREATE TABLE harbours (id int PRIMARY KEY)");
    app.wait_for("harbours");
    app.press("main-n");
    write(&mut app, "select pg_sleep(60)");
    app.press("main-enter");
    let running = "select count(*) from pg_stat_activity where query = 'select pg_sleep(60)' and state = 'active'";
    server.wait_for(running, "1");
    app.wait_for("Stop");
    app.press("main-.");
    server.wait_for(running, "0");
    app.wait_until_gone("Stop");
    write(&mut app, "select 40 + 2 as answer");
    app.press("main-enter");
    app.wait_for("42");
}

fn stopping_one_leaves_the_others(folder: &Path) {
    let (server, mut app) = open(folder, "CREATE TABLE harbours (id int PRIMARY KEY)");
    app.wait_for("harbours");
    let running = |sql: &str| {
        let sql = sql.replace('\'', "''");
        format!("select count(*) from pg_stat_activity where query = '{sql}' and state = 'active'")
    };
    let [first, second] = ["select pg_sleep(3), 'arrived' as a", "select pg_sleep(60)"];
    for sql in [first, second] {
        app.press("main-n");
        write(&mut app, sql);
        app.press("main-enter");
        server.wait_for(&running(sql), "1");
    }
    app.press("main-.");
    server.wait_for(&running(second), "0");
    expect("the first is running", server.ask(&running(first)), "1");
    app.click("Query 1.sql");
    app.wait_for_at("arrived", below);
    // Closing a query that runs asks first, and then stops it.
    app.click("Query 2.sql");
    app.press("main-enter");
    server.wait_for(&running(second), "1");
    write(&mut app, "");
    app.press("main-w");
    app.wait_for_part("still running");
    app.click("Cancel");
    server.wait_for(&running(second), "1");
    app.press("main-w");
    app.click("Discard and Close");
    server.wait_for(&running(second), "0");
}

fn the_history_brings_a_statement_back(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.query();
    write(&mut app, "select 'remember me' as a");
    app.press("main-enter");
    app.wait_for_at("remember me", below);
    write(&mut app, "select 1");
    app.press("main-enter");
    app.click_control(gpui_kit::Role::Tab, "History");
    app.click("select 'remember me' as a");
    app.until("the statement in an editor", |app| (app.sql() == "select 'remember me' as a").then_some(()));
    app.press("main-enter");
    app.wait_for_at("remember me", below);
    app.click("Clear History…");
    app.click("Cancel");
    app.sees("select 1");
    app.click("Clear History…");
    app.click_control(gpui_kit::Role::Button, "Clear");
    app.wait_for("No recent queries");
}

fn a_result_is_copied(folder: &Path) {
    let mut app = Shop::new(folder).query();
    write(&mut app, "select 7 as nr, 'a \"b\", c' as text");
    app.press("main-enter");
    app.wait_for("Result (1)");
    app.click("Copy As");
    app.choose("CSV");
    app.wait_for_message("Copied as CSV");
    expect("the clipboard", app.clipboard().unwrap_or_default().trim(), "\"nr\",\"text\"\n\"7\",\"a \"\"b\"\", c\"");
}

fn a_plan_is_shown(folder: &Path) {
    let mut app = Shop::new(folder).query();
    write(&mut app, "select * from orders where customer_id = 2");
    app.press("main-e");
    app.wait_for_part("SCAN");
}

/// Two transactions: the first is taken back, the second kept. Another session sees only that one.
fn transaction(folder: &Path) {
    let (server, mut app) = open(folder, "CREATE TABLE harbours (id int PRIMARY KEY)");
    app.wait_for("harbours");
    app.press("main-n");
    for (id, end, expected) in [(1, "Rollback", ""), (2, "Commit", "2")] {
        app.click("Tx");
        app.wait_for("In Tx");
        write(&mut app, &format!("insert into harbours values ({id})"));
        app.press("main-enter");
        app.wait_for_part("Result (0)");
        expect("before the end", server.ask("select id from harbours"), "");
        app.click(end);
        app.wait_until_gone("In Tx");
        server.wait_for("select id from harbours", expected);
    }
}

/// The same name in two schemas. Each window must stay with the schema it was opened from.
fn schemas(folder: &Path) {
    let (server, mut app) = open(
        folder,
        "CREATE TABLE stock (id int PRIMARY KEY, name text); INSERT INTO stock VALUES (1, 'of public');
         CREATE SCHEMA annex; CREATE TABLE annex.stock (id int PRIMARY KEY, name text);
         INSERT INTO annex.stock VALUES (1, 'of annex')",
    );
    // The connection opens the usual schema, not the first of the alphabet.
    app.double_click("stock");
    app.wait_for("of public");
    app.double_click("annex");
    let tables = |app: &mut Screen| -> Vec<Point<Pixels>> {
        let facts = app.frame();
        let tables = facts.iter().filter(|f| f.text.as_ref() == "stock").map(|f| f.bounds.center());
        tables.filter(|at| at.x < px(TREE)).collect()
    };
    app.until("the table of both schemas", |app| (tables(app).len() == 2).then_some(()));
    app.settle();
    let of_annex = tables(&mut app)[0]; // The tree is in the order of the alphabet.
    app.double_click_at(of_annex);
    app.wait_for("of annex");
    let cell = app.still("of annex", |_| true);
    app.double_click_at(cell);
    app.replace_text("moved");
    app.press("enter");
    app.click("Commit");
    server.wait_for("select name from annex.stock", "moved");
    expect("the other table", server.ask("select name from public.stock"), "of public");
}

fn completion_with_schemas(folder: &Path) {
    let (_server, mut app) = open(
        folder,
        "CREATE TABLE stock (id int PRIMARY KEY, name text);
         CREATE SCHEMA annex; CREATE TABLE annex.shelves (nr int PRIMARY KEY, \"Width\" int)",
    );
    app.wait_for("stock");
    app.press("main-n");
    app.replace_text("select * from ann");
    app.wait_for_suggestion("annex");
    app.press("enter");
    app.type_text(".");
    app.wait_for_suggestion("shelves");
    app.press("tab");
    app.type_text(" s where s.wi");
    app.wait_for_suggestion("Width");
    app.press("enter");
    expect("the statement", app.sql(), "select * from annex.shelves s where s.\"Width\"");
}

/// Somebody writes a report with parameters, and somebody who reads no SQL uses it the next day.
fn form(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.query();
    write(&mut app, "select name, price from products where price < :top_price and category = :category order by id");
    app.wait_for("Parameters");
    app.press("main-enter");
    app.wait_for_message("A value is missing or wrong"); // The price is a number, and there is none.
    app.wait_for_no_messages();
    app.fill("top price", "a lot");
    app.press("main-enter");
    app.wait_for_part("enter a number");
    app.wait_for_no_messages();
    app.fill("top price", "80.5");
    // Neither the end of a text nor a comment for the database.
    app.fill("category", "x' or 1=1 --");
    app.click("Run");
    app.wait_for("Result (0)");
    app.fill("category", "Kitchen");
    app.click("Run");
    app.wait_for_at("Gas stove", below);
    app.click("Save Values…");
    app.fill("Name:", "Cheap kitchen");
    app.press("enter");
    app.wait_until_gone("Save Values");
    app.click_control(Role::MultilineTextInput, "");
    app.press("main-s");
    app.fill("Name:", "Goods by price");
    app.press("enter");
    app.wait_for_message("Saved Goods by price");
    app.press("main-w");
    app.wait_until_gone("Goods by price");

    app.click_control(Role::Button, "Query");
    app.double_click("Goods by price");
    app.wait_for("Parameters");
    app.click("Hide SQL");
    app.wait_for("Show SQL");
    app.click("Saved values");
    app.choose("Cheap kitchen");
    app.click("Run");
    app.wait_for_at("Gas stove", below);
}
