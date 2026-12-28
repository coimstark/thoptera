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
    let mut connection = default_connection_config(DatabaseType::Redis, "Counters");
    connection.port = server.port;
    save_as(connection);
    let mut app = Screen::start();
    app.double_click("Counters");
    app.wait_for("visitors");
    (server, app)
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
    app.click_control(Role::TextInput, "TTL sec (-1 persist)");
    app.replace_text("600");
    app.click("Set TTL");
    app.until("the time", |_| server.ask(&["ttl", "visitors"]).starts_with(['5', '6']).then_some(()));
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
