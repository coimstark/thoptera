//! The whole way from a connection to a changed row without a mouse.
use std::path::Path;

use gpui_kit::Role;
use gpui_kit::test::ElementSnapshot;
use prism_ui::prelude::*;

use crate::Scenario;
use crate::postgres::Server;
use crate::rentals::{TREE, save};
use crate::screen::{Screen, expect};
use crate::shop::Shop;

pub const SCENARIOS: &[Scenario] = &[
    Scenario { name: "keyboard::from_the_connection_to_a_saved_cell", feature: "Object tree", run: tree },
    Scenario { name: "keyboard::objects_are_chosen_and_opened", feature: "Objects list and actions", run: objects },
];

fn rows(app: &mut Screen, role: Role) -> Vec<ElementSnapshot> {
    app.elements().into_iter().filter(|e| e.role() == Some(role) && e.visible()).collect()
}

fn chosen(app: &mut Screen, role: Role) -> Vec<String> {
    let rows = rows(app, role).into_iter().filter(|e| e.selected() == Some(true));
    rows.filter_map(|e| e.label().map(str::to_owned)).collect()
}

/// Goes down until the row with this name is the chosen one.
fn go_to(app: &mut Screen, name: &str) {
    app.until(&format!("the row {name:?} below"), |app| {
        let there = chosen(app, Role::TreeItem) == [name];
        if !there {
            app.press("down");
        }
        there.then_some(())
    });
}

fn in_tree(app: &mut Screen, name: &str) -> bool {
    rows(app, Role::TreeItem).iter().any(|row| row.label() == Some(name))
}

fn tree(folder: &Path) {
    let server = Server::start(folder);
    server.ask(
        "CREATE TABLE harbours (id int PRIMARY KEY, name text); INSERT INTO harbours VALUES (1, 'Koper'), (2, 'Piran');
         CREATE TABLE berths (id int PRIMARY KEY)",
    );
    save(&server, "Harbour office");
    let mut app = Screen::start();
    let app = &mut app;
    app.wait_for("Harbour office");
    app.press("main-shift-e");
    go_to(app, "Harbour office");
    app.press("enter");
    app.wait_for("harbours");
    app.settle();
    go_to(app, "harbours");
    // To the left goes out to what it is in, and closes that. To the right opens it again.
    app.press("left");
    app.press("left");
    app.until("the tables to be closed", |app| (!in_tree(app, "harbours")).then_some(()));
    app.press("right");
    app.until("the tables to be open", |app| in_tree(app, "harbours").then_some(()));
    go_to(app, "harbours");
    app.press("enter");
    app.wait_for("Piran");
    // The keyboard is in the rows now.
    app.settle();
    app.press("down");
    app.press("right");
    app.press("enter");
    app.replace_text("Izola");
    app.press("enter");
    app.press("main-s");
    server.wait_for("select count(*) from harbours where id = 2 and name = 'Izola'", "1");
    // And back to the tree, which knows where it was.
    app.press("main-shift-e");
    app.press("up");
    app.press("enter");
    app.wait_until_gone("Izola");
}

fn objects(folder: &Path) {
    let shop = Shop::new(folder);
    let many: String = (0..80).map(|i| format!("create table shelf_{i:02} (id integer);")).collect();
    shop.change(&many);
    let mut app = shop.open();
    let app = &mut app;
    app.click("Objects");
    app.click_where("customers", |at| at.x > px(TREE));
    app.press("down");
    expect("one down", chosen(app, Role::ListItem), ["order_items"]);
    app.press("shift-down");
    app.press("shift-down");
    expect("a range", chosen(app, Role::ListItem), ["order_items", "orders", "products"]);
    app.press("end");
    expect("the last", chosen(app, Role::ListItem), ["shelf_79"]); // It came into view.
    app.press("pageup");
    expect("a page up", chosen(app, Role::ListItem), ["shelf_64"]);
    app.press("home");
    expect("the first", chosen(app, Role::ListItem), ["customers"]);
    app.press("enter");
    app.wait_for("Alder & Finch");
}
