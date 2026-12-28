//! Redis, accounts, locks and saved passwords.
use std::path::Path;

use dbx_core::models::connection::DatabaseType;
use gpui_kit::Role;
use thoptera_desktop::app::default_connection_config;

use crate::postgres::Server;
use crate::rentals::{open, save_as};
use crate::screen::{Screen, expect};
use crate::{Scenario, redis};

const SESSIONS: &str = "Server sessions, locks, settings";

pub const SCENARIOS: &[Scenario] = &[
    Scenario { name: "redis::a_value_is_changed_and_gets_a_time", feature: "Redis", run: value },
    Scenario { name: "redis::the_fields_of_a_hash_are_changed", feature: "Redis", run: hash },
    Scenario { name: "redis::every_kind_of_key_is_changed", feature: "Redis", run: kinds },
    Scenario { name: "redis::others_change_and_remove_keys", feature: "Redis", run: others },
    Scenario { name: "redis::a_key_is_renamed_and_deleted", feature: "Redis", run: key },
    Scenario { name: "users::an_account_is_created_and_deleted", feature: "Users and privileges", run: account },
    Scenario { name: "sessions::a_lock_names_who_holds_it", feature: SESSIONS, run: lock },
    Scenario {
        name: "secrets::a_master_password_is_asked_after_a_restart",
        feature: "Credential storage",
        run: master,
    },
];

fn counters() -> (redis::Server, Screen) {
    let server = redis::Server::start();
    server.ask(&["set", "visitors", "41"]);
    server.ask(&["hset", "tent", "name", "Tarp", "price", "60"]);
    let mut app = connect(&server);
    app.wait_for("visitors");
    (server, app)
}

fn connect(server: &redis::Server) -> Screen {
    let mut connection = default_connection_config(DatabaseType::Redis, "Counters");
    connection.port = server.port;
    save_as(connection);
    let mut app = Screen::start();
    app.double_click("Counters");
    app
}

fn value(_: &Path) {
    let (server, mut app) = counters();
    app.click("visitors");
    app.until("the value", |app| (app.sql() == "41").then_some(()));
    app.click_control(Role::MultilineTextInput, "");
    app.replace_text("42 ☂");
    expect("before it is saved", server.ask(&["get", "visitors"]), "41");
    app.click("Save Value");
    server.wait_for(&["get", "visitors"], "42 ☂");
    app.wait_for_message("Redis key saved");
    // What the app itself wrote is not somebody else's change.
    app.wait_for_no_messages();
    app.click_control(Role::MultilineTextInput, "");
    app.replace_text("43 ☂");
    app.click("Save Value");
    server.wait_for(&["get", "visitors"], "43 ☂");
    app.wait_for_message("Redis key saved");
    app.click_control(Role::MultilineTextInput, "");
    app.replace_text("not yet");
    app.click("tent");
    app.wait_for("visitors: a changed value that is not saved");
    app.click("Cancel");
    app.settle();
    expect("the text in work", app.sql(), "not yet");
    app.replace_text("43 ☂"); // As it was, so nothing is lost.
    app.click_control(Role::TextInput, "TTL sec (-1 persist)");
    app.replace_text("600");
    app.click("Set TTL");
    app.until("the time", |_| server.ask(&["ttl", "visitors"]).starts_with(['5', '6']).then_some(()));
    app.click_control(Role::TextInput, "TTL sec (-1 persist)");
    for wrong in ["soon", "0"] {
        app.replace_text(wrong);
        app.click("Set TTL");
        app.wait_for_message("Enter the TTL in whole seconds");
        app.wait_for_no_messages();
        expect("a time that is none", server.ask(&["ttl", "visitors"]).starts_with(['5', '6']), true);
        app.click_control(Role::TextInput, "TTL sec (-1 persist)");
    }
    app.replace_text("-1");
    app.click("Set TTL");
    server.wait_for(&["ttl", "visitors"], "-1");
}

fn hash(_: &Path) {
    let (server, mut app) = counters();
    app.click("tent");
    app.wait_for("Tarp");
    app.click_control(Role::TextInput, "Field");
    app.type_text("colour");
    app.click_control(Role::TextInput, "Value");
    app.type_text("moss");
    app.click("HSET");
    server.wait_for(&["hget", "tent", "colour"], "moss");
    app.wait_for("moss");
}

/// A list, a set, a sorted set and a stream. Each gets something, and loses something.
fn kinds(_: &Path) {
    let server = redis::Server::start();
    server.ask(&["rpush", "queue", "first", "second"]);
    server.ask(&["sadd", "colours", "moss", "sand"]);
    server.ask(&["zadd", "ranks", "1.5", "Mira", "2", "Jure"]);
    server.ask(&["xadd", "log", "*", "event", "start"]);
    let mut app = connect(&server);
    let app = &mut app;
    let put = |app: &mut Screen, hint: &str, text: &str| {
        app.click_control(Role::TextInput, hint);
        app.replace_text(text);
    };
    app.click("queue");
    app.wait_for("second");
    put(app, "List item value", "zeroth ☂");
    app.click("LPUSH");
    server.wait_for(&["lindex", "queue", "0"], "zeroth ☂");
    app.wait_for("zeroth ☂");
    put(app, "List item value", "last one");
    app.click("RPUSH");
    server.wait_for(&["lindex", "queue", "-1"], "last one");

    app.click("colours");
    app.wait_for("moss");
    put(app, "Set member", "rust red");
    app.click("SADD");
    server.wait_for(&["sismember", "colours", "rust red"], "1");

    app.click("ranks");
    app.wait_for("Mira");
    put(app, "Score (e.g. 1.0)", "much");
    put(app, "Member", "Ana");
    app.click("ZADD");
    app.wait_for_message("The score must be a number");
    expect("without a number", server.ask(&["zscore", "ranks", "Ana"]), "");
    put(app, "Score (e.g. 1.0)", "-0.25");
    app.click("ZADD");
    server.wait_for(&["zscore", "ranks", "Ana"], "-0.25");

    app.click("log");
    app.wait_for_part("start");
    put(app, "event=login user=104", "event=stop by=Mira");
    app.click("XADD *");
    server.wait_for(&["xlen", "log"], "2");
}

/// Another program works on the same keys. Nothing is put back that it removed.
fn others(_: &Path) {
    let (server, mut app) = counters();
    let app = &mut app;
    server.ask(&["-n", "3", "set", "elsewhere", "1"]);
    app.click("visitors");
    app.until("the value", |app| (app.sql() == "41").then_some(()));
    app.click_control(Role::MultilineTextInput, "");
    app.replace_text("42");
    server.ask(&["set", "visitors", "77"]);
    app.click("Save Value");
    app.wait_for_message("Another program changed or deleted this key");
    expect("what the other program wrote", server.ask(&["get", "visitors"]), "77");
    expect("the text in work", app.sql(), "42");
    app.wait_for_no_messages();
    server.ask(&["del", "visitors"]);
    app.click("Save Value");
    app.wait_for_message("Another program changed or deleted this key");
    expect("a key that was deleted", server.ask(&["exists", "visitors"]), "0");
    app.wait_for_no_messages();

    // Of a very long value only the beginning is read, so it must not be saved in its place.
    server.ask(&["eval", "return redis.call('set', 'long', string.rep('a', 70000))", "0"]);
    app.press("main-r");
    app.click("long");
    app.click("Discard and Open");
    app.wait_for_part("It cannot be saved from here");
    app.click("Save Value");
    app.settle();
    expect("a value shown in part", server.ask(&["strlen", "long"]), "70000");

    // A database of the tree is opened with a double-click, and has its own keys.
    app.press("main-r");
    app.double_click("db3");
    app.wait_for("elsewhere");
    app.wait_until_gone("tent");
}

fn key(_: &Path) {
    let (server, mut app) = counters();
    // Read as Base64, which is how the engine wants its keys, this name would be another key.
    for (name, value) in [("guest123", "7"), ("visitors", "0")] {
        app.click_control(Role::Button, "New Key");
        app.type_text(name);
        app.click_control(Role::TextInput, "Initial value or field=value");
        app.replace_text(value);
        app.click("Create Key");
        app.wait_for_message(if name == "guest123" { "Key created" } else { "exists already" });
    }
    server.wait_for(&["get", "guest123"], "7");
    expect("a key that was there", server.ask(&["get", "visitors"]), "41");
    // The server takes its time. Until it answers there is nothing to do, least of all to the key before.
    server.ask(&["client", "pause", "700"]);
    app.click("visitors");
    app.click_control(Role::Button, "Key actions");
    app.choose("Rename Key…");
    app.fill("New name:", "guests");
    app.press("enter");
    server.wait_for(&["get", "guests"], "41");
    expect("the old name", server.ask(&["exists", "visitors"]), "0");
    app.wait_for_message("Key renamed"); // The key stays open, under its new name.
    app.click_control(Role::Button, "Key actions");
    app.choose("Delete Key…");
    app.wait_for_part("\"guests\"");
    app.click("Cancel");
    app.settle();
    expect("after a second thought", server.ask(&["exists", "guests"]), "1");
    app.click_control(Role::Button, "Key actions");
    app.choose("Delete Key…");
    app.press("enter");
    server.wait_for(&["exists", "guests"], "0");
    app.wait_until_gone("guests");
    expect("another key", server.ask(&["hget", "tent", "name"]), "Tarp");
}

fn account(folder: &Path) {
    let (server, mut app) = open(folder, "CREATE TABLE harbours (id int PRIMARY KEY)");
    app.wait_for("harbours");
    let clerks = "select count(*) from pg_roles where rolname = 'clerk'";
    app.click("User");
    app.click("New User…");
    app.fill("Name:", "clerk");
    app.fill("Password:", "an invented one");
    app.press("enter");
    server.wait_for(clerks, "1");
    app.click("clerk");
    app.click("Delete…");
    app.click_control(Role::Button, "Cancel");
    app.settle();
    expect("after Cancel", server.ask(clerks), "1");
    app.click("Delete…");
    app.click_control(Role::Button, "Delete");
    server.wait_for(clerks, "0");
    app.wait_until_gone("clerk");
}

fn lock(folder: &Path) {
    let (server, mut app) = open(folder, "CREATE TABLE harbours (id int PRIMARY KEY)");
    app.wait_for("harbours");
    let mut holder = server.start_statement("begin; lock table harbours; select pg_sleep(50)");
    server.wait_for("select count(*) from pg_locks where relation = 'harbours'::regclass and granted", "1");
    let mut waiter = server.start_statement("select id from harbours");
    server.wait_for("select count(*) from pg_locks where relation = 'harbours'::regclass and not granted", "1");
    app.click("User");
    app.click_control(Role::Tab, "Locks");
    app.wait_for("select id from harbours");
    server.ask("select pg_terminate_backend(pid) from pg_stat_activity where query like '%pg_sleep(50)' and pid <> pg_backend_pid()");
    let _ = (holder.wait(), waiter.wait());
    app.click("Refresh");
    app.wait_until_gone("select id from harbours");
}

/// The server accepts everybody, so only the question of the app is seen here.
fn master(folder: &Path) {
    let server = Server::start(folder);
    let mut connection = default_connection_config(DatabaseType::Postgres, "Harbour office");
    connection.port = server.port;
    connection.username = "postgres".into();
    connection.password = "an invented one".into();
    connection.database = Some("postgres".into());
    save_as(connection);

    let mut app = Screen::start();
    app.wait_for("Harbour office");
    app.press("main-,");
    app.click("Safety & MCP");
    app.click("Set Master Password…");
    app.fill("New password:", "correct horse");
    app.fill("Repeat it:", "correct house");
    app.click_control(Role::Button, "Save");
    app.wait_for_part("not the same");
    app.fill("Repeat it:", "correct horse");
    app.click_control(Role::Button, "Save");
    app.wait_for_message("The master password is set");
    drop(app);

    let mut app = Screen::start();
    app.wait_for("Harbour office");
    app.settle();
    expect("a question at the start", app.sees("Unlock"), false);
    app.double_click("Harbour office");
    app.wait_for("Unlock");
    app.type_text("wrong");
    app.press("enter");
    app.wait_for_part("That was not the master password");
    app.replace_text("correct horse");
    app.press("enter");
    app.wait_for_message("Connected");
}
