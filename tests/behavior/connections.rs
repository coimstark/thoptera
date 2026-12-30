//! Adding, changing and losing connections, and what a restart keeps.
use std::path::Path;

use gpui_kit::{MouseButton, Role, px};

use crate::Scenario;
use crate::postgres::Server;
use crate::queries::write;
use crate::rentals::{TREE, open, save};
use crate::screen::{Screen, expect};

const fn scenario(name: &'static str, run: fn(&Path)) -> Scenario {
    Scenario { name, feature: "Connections, URI parsing, test", run }
}

pub const SCENARIOS: &[Scenario] = &[
    scenario("connections::a_server_is_added_by_hand_and_kept", a_server_is_added_by_hand_and_kept),
    scenario("connections::an_address_is_pasted", an_address_is_pasted),
    scenario("connections::wrong_input_is_refused_and_corrected", wrong_input_is_refused_and_corrected),
    scenario("connections::a_server_that_is_down_is_tried_again", a_server_that_is_down_is_tried_again),
    scenario("connections::a_lost_server_comes_back", a_lost_server_comes_back),
    scenario("connections::one_is_closed_and_opened_again", one_is_closed_and_opened_again),
    scenario("connections::a_silent_server_is_given_up", a_silent_server_is_given_up),
    scenario("connections::one_is_renamed_copied_and_deleted", one_is_renamed_copied_and_deleted),
    scenario("connections::read_only_means_read_only", read_only_means_read_only),
];

fn new_connection(app: &mut Screen, kind: &str) {
    app.press("main-shift-n");
    app.wait_for("Select a connection type");
    app.type_text(kind);
    app.double_click(kind);
    app.wait_for("Connection Name:");
}

fn a_server_is_added_by_hand_and_kept(folder: &Path) {
    let server = Server::start(folder);
    server.ask("CREATE TABLE harbours (id int PRIMARY KEY, name text); INSERT INTO harbours VALUES (1, 'Koper')");
    let mut app = Screen::start();
    new_connection(&mut app, "PostgreSQL");
    app.fill("Connection Name:", "Harbour office");
    app.fill("Host:", "127.0.0.1");
    app.fill("Port:", &server.port.to_string());
    app.fill("User Name:", "postgres");
    app.fill("Default Database:", "postgres");
    app.click("Test Connection");
    app.wait_for_part("Connection successful");
    app.click("Connect");
    app.double_click("harbours");
    app.wait_for("Koper");
    drop(app);

    let mut app = Screen::start();
    app.double_click("Harbour office");
    app.wait_for("harbours");
}

fn an_address_is_pasted(folder: &Path) {
    let server = Server::start(folder);
    server.ask("CREATE TABLE harbours (id int PRIMARY KEY)");
    let mut app = Screen::start();
    app.press("main-shift-n");
    app.click("New Connection with URI");
    app.put_on_clipboard(&format!("postgres://postgres@127.0.0.1:{}/postgres", server.port));
    app.press("main-v");
    app.click("Parse");
    app.fill("Connection Name:", "Pasted");
    app.click("Connect");
    app.wait_for("harbours");
}

fn wrong_input_is_refused_and_corrected(folder: &Path) {
    let server = Server::start(folder);
    server.ask("CREATE TABLE harbours (id int PRIMARY KEY)");
    let mut app = Screen::start();
    new_connection(&mut app, "PostgreSQL");
    app.fill("Connection Name:", "Harbour office");
    app.fill("Host:", "127.0.0.1");
    app.fill("User Name:", "postgres");
    app.fill("Default Database:", "postgres");
    app.fill("Port:", "70000");
    app.click("Connect");
    app.wait_for_part("ort");
    app.wait_for("Connection Name:"); // The form is still there, with everything in it.
    app.fill("Port:", &server.port.to_string());
    app.click("Connect");
    app.wait_for("harbours");
}

fn a_server_that_is_down_is_tried_again(folder: &Path) {
    let server = Server::start(folder);
    server.ask("CREATE TABLE harbours (id int PRIMARY KEY)");
    save(&server, "Harbour office");
    server.stop();
    let mut app = Screen::start();
    app.double_click("Harbour office");
    app.wait_for_message("Connection failed");
    app.wait_for_no_messages();
    server.start_again();
    app.double_click("Harbour office");
    app.wait_for("harbours");
}

/// The server restarts while a query is open. The next run must work, or say why not, and then work.
fn a_lost_server_comes_back(folder: &Path) {
    let (server, mut app) = open(folder, "CREATE TABLE harbours (id int PRIMARY KEY)");
    app.wait_for("harbours");
    app.press("main-n");
    app.replace_text("select 40 + 2 as answer");
    app.press("escape");
    app.press("main-enter");
    app.wait_for("42");
    server.stop();
    app.press("main-enter");
    app.wait_for_part("failed");
    app.wait_until_gone("42");
    server.start_again();
    app.press("main-enter");
    app.wait_for("42");
}

/// Closing ends the sessions on the server and takes back what is open, after asking. The text stays.
fn one_is_closed_and_opened_again(folder: &Path) {
    let (server, mut app) = open(folder, "CREATE TABLE harbours (id int PRIMARY KEY)");
    let sessions = || {
        let others = "backend_type = 'client backend' AND pid <> pg_backend_pid()";
        server.ask(&format!("SELECT count(*) FROM pg_stat_activity WHERE {others}"))
    };
    let mut tree = app.wait_for_at("Outdoor shop", |at| at.x < px(TREE));
    app.wait_for("harbours");
    app.press("main-n");
    app.replace_text("insert into harbours values (7)");
    app.press("escape");
    app.click("Tx");
    app.wait_for("In Tx");
    app.press("main-enter");
    app.wait_for_part("Result (0)");
    for verb in ["Reconnect", "Close Connection"] {
        app.press_mouse(tree, MouseButton::Right, 1);
        app.choose(verb);
        app.wait_for_part("open transaction");
        app.press("escape");
        app.wait_for("In Tx"); // Nothing is lost before the answer.
    }
    app.press_mouse(tree, MouseButton::Right, 1);
    app.choose("Reconnect");
    app.wait_for_part("open transaction");
    app.click_control(Role::Button, "Reconnect");
    app.wait_until_gone("In Tx");
    app.wait_for("harbours");
    expect("the insert was taken back", server.ask("SELECT count(*) FROM harbours"), "0");
    expect("the text", app.sql(), "insert into harbours values (7)");
    app.press("main-enter");
    app.until("the row", |_| (server.ask("SELECT count(*) FROM harbours") == "1").then_some(()));

    tree = app.wait_for_at("Outdoor shop", |at| at.x < px(TREE));
    app.press_mouse(tree, MouseButton::Right, 1);
    app.choose("Close Connection");
    app.until("no session on the server", |_| (sessions() == "0").then_some(()));
    expect("the text", app.sql(), "insert into harbours values (7)");
    // Suggestions read names, and for that the connection must not come back by itself.
    app.replace_text("select * from pg_class c where c.rel");
    app.settle();
    std::thread::sleep(std::time::Duration::from_millis(500));
    app.settle();
    expect("sessions while typing", sessions(), "0");
    app.press("escape");
    app.replace_text("select id from harbours");
    app.press("main-enter");
    app.wait_for_part("Result (1)");
}

fn one_is_renamed_copied_and_deleted(folder: &Path) {
    let server = Server::start(folder);
    save(&server, "Harbour office");
    let mut app = Screen::start();
    app.right_click("Harbour office");
    app.choose("Edit Connection…");
    app.fill("Connection Name:", "Marina");
    app.click("Save");
    app.wait_for("Marina");
    app.wait_until_gone("Harbour office");
    app.right_click("Marina");
    app.choose("Duplicate Connection");
    let copy = app.wait_for_part("Marina ");
    app.right_click(&copy);
    app.choose("Delete Connection…");
    app.click_control(Role::Button, "Delete Connection"); // It asks once.
    app.wait_until_gone(&copy);
    drop(app);

    let mut app = Screen::start();
    app.wait_for("Marina");
    expect("the copy is gone", app.sees(&copy), false);
}

fn read_only_means_read_only(folder: &Path) {
    let (server, mut app) = open(folder, "CREATE TABLE harbours (id int PRIMARY KEY); INSERT INTO harbours VALUES (7)");
    app.wait_for("harbours");
    app.right_click("Outdoor shop");
    app.choose("Edit Connection…");
    app.click("Safety");
    app.click_control(Role::Switch, "Read-Only Mode");
    app.click("Save");
    app.wait_until_gone("Connection Name:");
    app.press("main-n");
    write(&mut app, "delete from harbours");
    app.press("main-enter");
    app.wait_for_part("set to read-only");
    app.click("Cancel");
    app.wait_until_gone("Unlock 5m & Run");
    app.settle();
    expect("the row", server.ask("select id from harbours"), "7");
    // Only the one who asks for it can write, and only then.
    app.press("main-enter");
    app.click("Unlock 5m & Run");
    server.wait_for("select count(*) from harbours", "0");
}

/// Something accepts the connection and never says a word. The app stays usable meanwhile.
fn a_silent_server_is_given_up(folder: &Path) {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let server = Server::start(folder);
    server.ask("CREATE TABLE harbours (id int PRIMARY KEY)");
    save(&server, "Harbour office");
    let mut app = Screen::start();
    new_connection(&mut app, "PostgreSQL");
    app.fill("Connection Name:", "Silent");
    app.fill("Host:", "127.0.0.1");
    app.fill("Port:", &silent.local_addr().expect("a port").port().to_string());
    app.click("Test Connection");
    app.settle();
    app.press("escape");
    app.click("Cancel");
    app.wait_until_gone("Connection Name:");
    app.double_click("Harbour office");
    app.wait_for("harbours");
}
