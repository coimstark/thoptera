//! The same work on other servers than PostgreSQL. What passes on one says nothing about another,
//! so each has a scenario of its own. Those named `container::` need Docker.
use std::path::Path;

use dbx_core::models::connection::DatabaseType;
use gpui_kit::{MouseButton, Pixels, Point, Role};
use prism_ui::prelude::*;
use thoptera_desktop::app::default_connection_config;

use crate::Scenario;
use crate::mongodb;
use crate::mysql::{self, Server};
use crate::queries::{below, write};
use crate::rentals::{TREE, save_as};
use crate::screen::{Screen, expect};

const EDITS: &str = "Data grid: edit, insert, delete, paste";
const EDITOR: &str = "SQL editor, run, cancel, snippets";
const DESIGNER: &str = "Table designer";

pub const SCENARIOS: &[Scenario] = &[
    Scenario { name: "mariadb::rows_are_edited", feature: EDITS, run: |folder| rows(&Server::mariadb(folder)) },
    Scenario { name: "mariadb::sql_is_written_and_run", feature: EDITOR, run: |folder| sql(&Server::mariadb(folder)) },
    Scenario { name: "mariadb::a_table_is_changed", feature: DESIGNER, run: |folder| design(&Server::mariadb(folder)) },
    Scenario { name: "container::mysql_rows_are_edited", feature: EDITS, run: |_| rows(&Server::mysql()) },
    Scenario { name: "container::mysql_sql_is_written_and_run", feature: EDITOR, run: |_| sql(&Server::mysql()) },
    Scenario { name: "container::mysql_a_table_is_changed", feature: DESIGNER, run: |_| design(&Server::mysql()) },
    Scenario { name: "container::mongodb_documents_are_changed", feature: "MongoDB documents", run: documents },
    Scenario {
        name: "container::mongodb_is_summed_up_and_indexed",
        feature: "MongoDB aggregation and indexes",
        run: collection,
    },
];

/// Two databases with the same table. The largest number does not fit into a signed one.
const GOODS: &str = r#"
    CREATE DATABASE shop; CREATE DATABASE archive;
    CREATE TABLE shop.goods (id bigint unsigned PRIMARY KEY, name varchar(60) NOT NULL, kind enum('tent','tarp'),
        price decimal(10,2), sold datetime(6), active tinyint(1), extra json, photo varbinary(16), note text);
    INSERT INTO shop.goods VALUES
        (1, 'Two-person tent', 'tent', 249, '2026-05-01 10:20:30.123456', 1, '{"colour": "moss"}', x'00ff10', 'last year'),
        (2, 'Tarp', 'tarp', 60, NULL, 0, NULL, NULL, NULL),
        (18446744073709551615, 'The largest', NULL, 0.1, '1999-12-31 00:00:00', NULL, '[]', '', '');
    CREATE TABLE archive.goods (id int PRIMARY KEY, name varchar(60)); INSERT INTO archive.goods VALUES (1, 'of the archive')"#;

fn open(server: &Server) -> Screen {
    server.ask(GOODS);
    let mut connection = default_connection_config(DatabaseType::Mysql, "Shop");
    connection.port = server.port;
    connection.username = mysql::USER.into();
    connection.password = mysql::PASSWORD.into();
    save_as(connection);
    let mut app = Screen::start();
    app.double_click("Shop");
    app.wait_for("archive");
    app
}

fn in_tree(at: Point<Pixels>) -> bool {
    at.x < px(TREE)
}

/// Where the table is in the tree. The app opens the first database by itself, others are opened here.
fn table(app: &mut Screen, database: &str) -> Point<Pixels> {
    if database != "archive" {
        app.double_click(database);
        app.until("the tables of both", |app| (app.count_at("goods", in_tree) == 2).then_some(()));
    }
    let database = app.still(database, in_tree);
    app.still("goods", |at| in_tree(at) && at.y > database.y)
}

/// Reads values that are easily bent on the way, and writes some that are easily refused.
fn rows(server: &Server) {
    let mut app = open(server);
    let app = &mut app;
    let goods = table(app, "shop");
    app.double_click_at(goods);
    app.wait_for("Two-person tent");
    for value in ["18446744073709551615", "249.00", "2026-05-01 10:20:30.123456", "0.10"] {
        app.wait_for(value);
    }
    let commit = |app: &mut Screen| {
        app.press("main-s");
        app.wait_until_gone("Discard");
    };
    app.double_click("Tarp");
    let odd = r"O'Neill \ ☂ %_ `x`";
    app.replace_text(odd);
    app.press("enter");
    app.right_click("last year");
    app.choose("Set to NULL");
    commit(app);
    expect("the name", server.ask("SELECT name FROM shop.goods WHERE id = 2"), odd);
    expect("the note", server.ask("SELECT id FROM shop.goods WHERE note IS NULL ORDER BY id"), "1\n2");

    // A row that is found by a number beyond the signed ones, and only this row.
    app.double_click("The largest");
    app.replace_text("Still the largest");
    app.press("enter");
    commit(app);
    expect("the names", server.ask("SELECT count(*) FROM shop.goods WHERE name = 'Still the largest'"), "1");
    expect(
        "what was not touched",
        server.ask("SELECT sold, hex(photo), extra, active, price FROM shop.goods WHERE id = 1"),
        "2026-05-01 10:20:30.123456\t00FF10\t{\"colour\": \"moss\"}\t1\t249.00",
    );

    // The server knows two kinds only.
    app.double_click("tarp");
    app.replace_text("boat");
    app.press("enter");
    app.press("main-s");
    app.wait_for_message("kind");
    app.wait_for("1 staged change(s)");
    expect("the kind", server.ask("SELECT kind FROM shop.goods WHERE id = 2"), "tarp");
    app.double_click("boat");
    app.replace_text("tent");
    app.press("enter");
    commit(app);
    expect("the kind", server.ask("SELECT kind FROM shop.goods WHERE id = 2"), "tent");

    app.click("Two-person tent");
    app.click_control(Role::Button, "Delete Selected Records");
    commit(app);
    expect("the rows", server.ask("SELECT id FROM shop.goods ORDER BY id"), "2\n18446744073709551615");

    // The other database has the same name for something else.
    let goods = table(app, "archive");
    app.double_click_at(goods);
    app.wait_for("of the archive");
    app.double_click("of the archive");
    app.replace_text("moved");
    app.press("enter");
    commit(app);
    expect("the archive", server.ask("SELECT name FROM archive.goods"), "moved");
    expect("the shop", server.ask("SELECT count(*) FROM shop.goods WHERE name = 'moved'"), "0");
}

/// Several statements, a mistake, a transaction that is taken back, and one that is kept.
fn sql(server: &Server) {
    let mut app = open(server);
    let app = &mut app;
    let goods = table(app, "shop");
    app.click_at(goods);
    app.press("main-n");
    write(app, "select `name`, price * 2 as `double` from goods where id = 2; -- it's one\nselect 'a\\';b' as odd;");
    app.press("main-shift-enter");
    app.wait_for_at("Result 2 (1)", below);
    write(app, "select nme from goods");
    app.press("main-enter");
    app.wait_for_part("nme");
    write(app, "select name, price * 2 as `double` from goods where id = 2");
    app.press("main-enter");
    app.wait_for_at("120.00", below);

    for (end, left) in [("Rollback", "60.00"), ("Commit", "61.50")] {
        app.click("Tx");
        app.wait_for("In Tx");
        write(app, "update goods set price = price + 1.5 where id = 2");
        app.press("main-enter");
        app.wait_for_part("Result (0)");
        expect("before the end", server.ask("SELECT price FROM shop.goods WHERE id = 2"), "60.00");
        app.click(end);
        app.wait_until_gone("In Tx");
        server.wait_for("SELECT price FROM shop.goods WHERE id = 2", left);
    }

    // It takes too long, and is stopped on the server too.
    write(app, "select sleep(50), 'too late' as answer");
    app.press("main-enter");
    app.wait_for("Stop");
    let running = "SELECT count(*) FROM information_schema.processlist WHERE info LIKE 'select sleep(50)%'";
    server.wait_for(running, "1");
    app.press("main-.");
    server.wait_for(running, "0");
    app.wait_until_gone("Stop");

    // While this query is in front, the next one is about what was chosen in the tree.
    let goods = app.still("goods", in_tree);
    app.press_mouse(goods, MouseButton::Right, 1);
    app.choose("New Query on Table");
    app.press("main-enter");
    app.wait_for_at("of the archive", below);
    app.press("main-shift-[");
    app.click_where("goods", in_tree);
    app.press("main-n");
    write(app, "select concat('in ', database()) as here");
    app.press("main-enter");
    app.wait_for_at("in archive", below);
    app.press("main-shift-[");
    app.press("main-shift-[");
    write(app, "select concat('in ', database()) as here");
    app.press("main-enter");
    app.wait_for_at("in shop", below);
}

/// A column and an index are added to a table that keeps what it holds.
fn design(server: &Server) {
    let mut app = open(server);
    let app = &mut app;
    let entry = table(app, "shop");
    app.press_mouse(entry, MouseButton::Right, 1);
    app.choose("Design Table");
    app.wait_for("Add Field");
    app.click("Add Field");
    app.click_control(Role::Tab, "SQL Preview");
    app.until("the statement", |app| app.sql().contains("ADD COLUMN").then_some(()));
    expect("not yet", server.ask(COLUMNS), "9");
    app.click("Save (1)");
    server.wait_for(COLUMNS, "10");
    app.click_control(Role::Tab, "Indexes");
    app.click("Add Index");
    app.click_control(Role::TextInput, "Columns");
    app.type_text("name");
    app.click("Save (1)");
    server.wait_for(
        "SELECT group_concat(column_name) FROM information_schema.statistics WHERE table_schema = 'shop' AND index_name <> 'PRIMARY'",
        "name",
    );
    expect(
        "the rows",
        server.ask("SELECT id, name FROM shop.goods WHERE kind IS NULL"),
        "18446744073709551615\tThe largest",
    );
}

const COLUMNS: &str =
    "SELECT count(*) FROM information_schema.columns WHERE table_schema = 'shop' AND table_name = 'goods'";

/// The app, connected to the server.
fn orders(server: &mongodb::Server) -> Screen {
    let mut connection = default_connection_config(DatabaseType::MongoDb, "Orders");
    connection.port = server.port;
    save_as(connection);
    let mut app = Screen::start();
    app.double_click("Orders");
    app
}

/// Adds up what every customer spent, with a mistake first, and gives the collection an index.
fn collection(_: &Path) {
    let server = mongodb::Server::start();
    server.ask(
        "db.orders.insertMany([{ who: 'Mira', total: 10 }, { who: 'Jure', total: 7 }, { who: 'Mira', total: 5 }])",
    );
    let app = &mut orders(&server);
    app.wait_for_at("orders", in_tree);
    app.double_click("orders");
    app.wait_for_part("\"Jure\"");
    app.click_control(Role::Tab, "Aggregate");
    let run = |app: &mut Screen, pipeline: &str| {
        app.click_control(Role::MultilineTextInput, "");
        app.press("main-a");
        app.put_on_clipboard(pipeline);
        app.press("main-v");
        app.click("Run");
    };
    run(app, r#"[{"$gruop": {"_id": "$who"}}]"#);
    app.wait_for_part("$gruop'");
    let sums = |then: &str| format!(r#"[{{"$group": {{"_id": "$who", "sum": {{"$sum": "$total"}}}}}}{then}]"#);
    run(app, &sums(r#", {"$sort": {"_id": -1}}"#));
    app.until("the sum", |app| {
        let texts = app.elements().into_iter().filter(|e| e.role() == Some(Role::MultilineTextInput));
        texts.into_iter().any(|e| e.value().is_some_and(|text| text.contains("\"sum\": 15"))).then_some(())
    });
    // A pipeline can write too. That is asked about.
    run(app, &sums(r#", {"$out": "sums"}"#));
    app.click_where("Cancel", |_| true);
    app.wait_until_gone("Cancel");
    expect("after Cancel", server.ask("db.getCollectionNames().join()"), "orders");

    app.click_control(Role::Tab, "Indexes & Stats");
    app.wait_for("New Index on orders");
    let field = |app: &mut Screen, hint: &str, text: &str| {
        app.click_control(Role::TextInput, hint);
        app.replace_text(text);
    };
    field(app, "Keys JSON (e.g. {\"customer\":1,\"at\":-1})", "{\"who\": 1}");
    field(app, "Name (optional)", "by_customer");
    app.click("Unique");
    app.click("Create Index");
    app.wait_for_message("duplicate key"); // Mira has two orders.
    expect("a refused index", server.ask("db.orders.getIndexes().length"), "1");
    app.click("Unique");
    app.click("Create Index");
    server.wait_for("db.orders.getIndexes().map(i => i.name + (i.unique ? '!' : '')).join()", "_id_,by_customer");
    app.wait_for("by_customer");
    app.wait_for_no_messages();
    app.click("Delete…");
    app.click_where("Cancel", |_| true);
    app.settle();
    expect("after a second thought", server.ask("db.orders.getIndexes().length"), "2");
    app.click("Delete…");
    app.wait_for_part("Queries that use it become slower");
    app.press("enter");
    server.wait_for("db.orders.getIndexes().length", "1");
}

/// Finds orders, changes one that somebody else changes too, adds one and deletes one.
fn documents(_: &Path) {
    let server = mongodb::Server::start();
    server.ask(
        "db.orders.insertMany([
            { _id: 1, who: 'Mira', paid: true, total: Decimal128('249.00'), at: ISODate('2026-05-01T10:20:30.123Z'),
              lines: [{ sku: 'tent-2', count: Long('1') }] },
            { _id: 2, who: 'Jure', paid: false, total: Decimal128('60.50'), lines: [], note: null },
            { _id: 3, who: 'Zoë ☂', paid: false, total: 12, lines: [{ sku: 'peg', count: 40 }] }]);
         db.boats.insertOne({ _id: 1 })",
    );
    let app = &mut orders(&server);
    // The server has several databases. Its own ones are not where somebody wants to go.
    app.wait_for_at("admin", in_tree);
    app.wait_for_at("orders", in_tree);
    app.double_click("orders");
    app.wait_for_part("\"Mira\"");
    let find = |app: &mut Screen, filter: &str| {
        app.click_control(Role::TextInput, "Filter JSON (e.g. {\"status\":\"paid\"})");
        app.replace_text(filter);
        app.click("Find");
    };
    find(app, "{\"paid\": fals");
    app.wait_for_part("Invalid");
    find(app, "{\"paid\": false}");
    app.wait_for("1–2 of 2");
    expect("a paid one", app.texts().iter().any(|text| text.contains("\"Mira\"")), false);
    find(app, "{\"lines.sku\": \"tent-2\"}");
    app.wait_for("1–1 of 1");

    // One value is changed. The others keep their value and their type.
    let edit = |app: &mut Screen, from: &str, to: &str| {
        app.click("Edit");
        let shown = app.until("the document", |app| Some(app.sql()).filter(|text| text.contains(from)));
        app.click_control(Role::MultilineTextInput, "");
        app.press("main-a");
        app.put_on_clipboard(&shown.replace(from, to));
        app.press("main-v");
    };
    edit(app, "\"Mira\"", "\"Mira ☂ \\\"B\\\"\"");
    app.click_where("boats", |at| at.x > px(TREE)); // By mistake: the text stays.
    app.wait_for_message("still being edited");
    app.click("Save");
    app.wait_for_message("Document saved");
    let types = "const d = db.orders.findOne({_id: 1}); [d.who, d.total._bsontype, d.total.toString(), d.at.toISOString(), d.lines[0].count.constructor.name].join('|')";
    expect("the order", server.ask(types), "Mira ☂ \"B\"|Decimal128|249.00|2026-05-01T10:20:30.123Z|Long");

    // Somebody else was faster.
    app.wait_for_no_messages();
    edit(app, "\"Mira", "\"Not Mira");
    server.ask("db.orders.updateOne({_id: 1}, {$set: {paid: 'later'}})");
    app.click("Save");
    app.wait_for_message("");
    expect("the order", server.ask("db.orders.findOne({_id: 1}).who"), "Mira ☂ \"B\"");
    app.until("the text that was typed", |app| app.sql().contains("Not Mira").then_some(()));
    app.click("Cancel");

    app.wait_for_no_messages();
    app.click_control(Role::Tab, "Insert JSON");
    for (text, said) in [("{ \"_id\": 1 }", "duplicate"), ("{ \"_id\": 4, \"who\": \"Ana\" }", "")] {
        app.click_control(Role::MultilineTextInput, "");
        app.replace_text(text);
        app.click("Insert Document");
        app.wait_for_message(said);
        app.wait_for_no_messages();
    }
    server.wait_for("db.orders.findOne({_id: 4}).who", "Ana");

    app.click_control(Role::Tab, "Documents");
    find(app, "{\"who\": \"Ana\"}");
    app.wait_for("1–1 of 1");
    app.click("Delete…");
    app.click_where("Cancel", |_| true);
    app.settle();
    expect("after a second thought", server.ask("db.orders.countDocuments()"), "4");
    app.click("Delete…");
    app.wait_for_part("cannot be undone");
    app.press("enter");
    server.wait_for("db.orders.countDocuments()", "3");
    expect("another order", server.ask("db.orders.countDocuments({_id: 1})"), "1");

    // The same collection of another database.
    server.ask("db.getSiblingDB('old').orders.insertOne({_id: 1, who: 'of the old one'})");
    app.wait_for_no_messages();
    app.press("main-r");
    app.wait_for_at("old", in_tree);
    app.double_click("old");
    app.wait_for("Docs · old");
    app.wait_until_gone("boats");
    app.click_control(Role::TextInput, "Filter JSON (e.g. {\"status\":\"paid\"})");
    app.replace_text("{}");
    let orders = app.still("orders", in_tree);
    app.double_click_at(orders);
    app.wait_for_part("of the old one");
}
