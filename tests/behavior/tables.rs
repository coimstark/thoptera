//! Objects, table structures and rows in a SQLite file.
use std::path::Path;

use gpui_kit::{MouseButton, Pixels, Point, Role};
use prism_ui::prelude::*;

use crate::rentals::TREE;
use crate::screen::{Screen, expect};
use crate::shop::Shop;
use crate::{Random, Scenario};

const OBJECTS: &str = "Objects list and actions";
const PAGES: &str = "Data grid: paging, sort, filter";
const EDITS: &str = "Data grid: edit, insert, delete, paste";

pub const SCENARIOS: &[Scenario] = &[
    Scenario { name: "objects::what_others_changed_is_read_again", feature: "Object tree", run: refresh },
    Scenario { name: "objects::a_table_is_renamed", feature: OBJECTS, run: rename },
    Scenario { name: "objects::a_table_is_copied_emptied_and_deleted", feature: OBJECTS, run: copy_empty_delete },
    Scenario { name: "objects::the_tree_is_searched", feature: "Object tree", run: search },
    Scenario { name: "designer::a_column_and_an_index_are_added", feature: "Table designer", run: design },
    Scenario { name: "grid::rows_are_sorted_and_paged", feature: PAGES, run: sort_and_page },
    Scenario { name: "grid::a_draft_is_kept_until_it_is_decided", feature: EDITS, run: draft },
    Scenario { name: "grid::cells_are_copied_and_pasted_with_keys", feature: EDITS, run: copy_and_paste },
    Scenario { name: "grid::a_range_is_added_up_copied_and_turned", feature: EDITS, run: ranges },
    Scenario { name: "grid::tables_opened_in_a_hurry_stay_apart", feature: PAGES, run: hurry },
    Scenario { name: "grid::text_and_bytes_are_told_apart", feature: EDITS, run: text_and_bytes },
    Scenario { name: "grid::any_text_arrives_as_it_was_typed", feature: EDITS, run: any_text },
];

const TABLES: &str =
    "select group_concat(name) from (select name from sqlite_master where type = 'table' order by name)";

/// The list in the middle, not the tree on the left.
fn list(at: Point<Pixels>) -> bool {
    at.x > px(TREE - 23.) && at.x < px(700.)
}

fn menu_of(app: &mut Screen, object: &str) {
    let at = app.still(object, list);
    app.press_mouse(at, MouseButton::Right, 1);
}

fn rename(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.open();
    app.click("Objects");
    menu_of(&mut app, "customers");
    app.choose("Rename…");
    app.fill("Name:", "orders"); // There is one.
    app.click_control(Role::Button, "Rename");
    app.wait_for_message("orders");
    expect("the tables", shop.ask(TABLES), "customers,order_items,orders,products");
    app.wait_for_no_messages();
    menu_of(&mut app, "customers");
    app.choose("Rename…");
    app.fill("Name:", "buyers");
    app.press("enter");
    app.wait_for_message("Renamed");
    app.wait_for_at("buyers", list);
    app.wait_for_at("buyers", |at| !list(at)); // The tree knows it too.
    expect("the tables", shop.ask(TABLES), "buyers,order_items,orders,products");
}

fn copy_empty_delete(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.open();
    app.click("Objects");
    menu_of(&mut app, "customers");
    app.choose("Duplicate with Data…");
    app.fill("Name:", "customers_copy");
    app.press("enter");
    app.wait_for_at("customers_copy", list);
    shop.wait_for("select count(*) from customers_copy", "8");

    app.wait_for_no_messages();
    menu_of(&mut app, "customers_copy");
    app.choose("Empty Table…");
    app.click("Cancel");
    app.settle();
    expect("after Cancel", shop.ask("select count(*) from customers_copy"), "8");
    menu_of(&mut app, "customers_copy");
    app.choose("Empty Table…");
    app.click_control(Role::Button, "Empty");
    shop.wait_for("select count(*) from customers_copy", "0");

    app.wait_for_no_messages();
    menu_of(&mut app, "customers_copy");
    app.choose("Delete…");
    app.click_control(Role::Button, "Drop");
    app.wait_until_gone("customers_copy");
    expect("the tables", shop.ask(TABLES), "customers,order_items,orders,products");
    expect("the first one", shop.ask("select count(*) from customers"), "8");
}

fn search(folder: &Path) {
    let mut app = Shop::new(folder).open();
    let tree = |at: Point<Pixels>| at.x < px(TREE - 23.) && at.y > px(160.);
    app.wait_for_at("customers", tree);
    app.click_control(Role::TextInput, "Search");
    app.type_text("item");
    app.until("only one table", |app| {
        let names: Vec<_> =
            app.frame().iter().filter(|f| tree(f.bounds.center())).map(|f| f.text.to_string()).collect();
        (names.contains(&"order_items".into()) && !names.contains(&"customers".into())).then_some(())
    });
    app.replace_text("");
    app.wait_for_at("customers", tree);
}

fn design(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.open();
    let table = app.still("customers", |at| at.x < px(TREE));
    app.press_mouse(table, MouseButton::Right, 1);
    app.choose("Design Table");
    app.wait_for("Add Field");
    app.click("Add Field");
    app.click_control(Role::Tab, "SQL Preview");
    app.until("the statement", |app| app.sql().contains("ADD COLUMN").then_some(()));
    app.click_control(Role::Button, "Refresh Structure");
    app.wait_for("customers: changes that are not saved");
    app.click("Cancel");
    app.settle();
    app.click("Save (1)");
    let columns = "select count(*) from pragma_table_info('customers')";
    shop.wait_for(columns, "5");
    app.click_control(Role::Tab, "Indexes");
    app.click("Add Index");
    app.wait_for_part("needs at least one column");
    app.click_control(Role::TextInput, "Columns");
    app.type_text("city");
    app.click("Save (1)");
    shop.wait_for("select count(*) from pragma_index_list('customers')", "1");
}

/// The rows of a column, from the top.
fn column(app: &mut Screen, title: &str) -> Vec<String> {
    cells(app, title).into_iter().map(|(_, text)| text).collect()
}

fn cells(app: &mut Screen, title: &str) -> Vec<(Point<Pixels>, String)> {
    let x = app.wait_for(title);
    let left =
        app.frame().iter().find(|f| f.text.as_ref() == title && f.bounds.center() == x).expect("it").bounds.left();
    let facts = app.frame();
    let mut cells: Vec<_> = facts
        .iter()
        .filter(|f| {
            (f.bounds.left() - left).abs() < px(14.) && f.bounds.top() > x.y + px(20.) && f.bounds.top() < px(830.)
        })
        .map(|f| (f.bounds.center(), f.text.to_string()))
        .collect();
    cells.sort_by(|a, b| a.0.y.partial_cmp(&b.0.y).expect("a number"));
    cells
}

fn sort_and_page(folder: &Path) {
    let shop = Shop::new(folder);
    shop.change(
        "insert into customers values (42, 'Founder', 'Porto', '1999-01-01');
         with recursive n(i) as (select 100 union all select i + 1 from n where i < 2599)
         insert into customers select i, 'Buyer ' || i, 'Porto', '2025-01-01' from n",
    );
    let mut app = shop.open();
    app.double_click("customers");
    app.wait_for("Alder & Finch");
    let first = |app: &mut Screen, name: &str| {
        app.click_control(Role::Button, "Sort by joined");
        app.until(&format!("{name} first"), |app| column(app, "name").first().is_some_and(|n| n == name).then_some(()));
    };
    first(&mut app, "Lantern Society"); // Whoever joined last, then whoever joined first, then the order of the table.
    first(&mut app, "Founder");
    first(&mut app, "Alder & Finch");

    app.click_control(Role::Button, "Next page");
    app.wait_for("Buyer 1091");
    app.click_control(Role::Button, "Last page (counts the rows)");
    app.wait_for("Buyer 2091");
    app.click_control(Role::Button, "First page");
    app.wait_for("Alder & Finch");
}

/// What was typed is not in the table yet, is not lost by accident, and goes away when told to.
fn draft(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.open();
    let name = "select name from products where id = 1";
    app.double_click("Two-person tent");
    app.replace_text("Three-person tent");
    app.press("escape"); // A second thought before Enter leaves the cell as it was.
    app.wait_for("Two-person tent");
    app.double_click("Two-person tent");
    app.replace_text("Three-person tent");
    app.press("enter");
    app.wait_for("1 staged change(s)");
    app.press("main-w");
    app.wait_for("Discard and Close");
    app.click("Cancel");
    app.wait_until_gone("Discard and Close");
    app.wait_for("Three-person tent");
    expect("the table", shop.ask(name), "Two-person tent");
    app.click("Discard");
    app.wait_for("Two-person tent");
    app.double_click("Two-person tent");
    app.replace_text("Four-person tent");
    app.press("enter");
    app.press("main-s");
    shop.wait_for(name, "Four-person tent");
    app.wait_until_gone("1 staged change(s)");
}

fn copy_and_paste(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.open();
    app.click("Foam mat");
    app.press("main-c");
    app.press("down");
    app.press("main-v");
    app.wait_for("1 staged change(s)");
    app.press("main-s");
    shop.wait_for("select name from products where id = 4", "Foam mat");
}

fn ranges(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.open();
    app.click("132");
    app.press("shift-down");
    app.press("shift-down");
    app.wait_for_part("3 cells · Sum 518 · Average 172.666667 · Min 76 · Max 310");
    app.click_control(Role::Button, "Copy the selection or the page as…");
    app.choose("List of Values for SQL");
    app.wait_for_message("Copied as List of Values for SQL");
    expect("the list", app.clipboard().unwrap_or_default(), "(132, 76, 310)");

    // Both columns, with a value that is NULL and one that is not saved yet.
    app.double_click("Wool socks");
    app.replace_text("Wool | socks");
    app.press("enter");
    app.click("Wool | socks");
    app.press("shift-down");
    app.click_control(Role::Button, "Copy the selection or the page as…");
    app.choose("Markdown");
    app.wait_for_message("Copied as Markdown");
    let markdown = app.clipboard().unwrap_or_default();
    expect("the pending value", markdown.contains("Wool \\| socks") && markdown.contains("Trekking poles"), true);

    app.click_control(Role::Button, "Show Rows as Columns");
    app.wait_for("Row 1");
    app.click_control(Role::Button, "Show Rows as Columns");
    app.wait_until_gone("Row 1");

    // The arrangement of the columns stays when the table is opened again.
    app.click("Discard");
    app.right_click("Shelter");
    app.choose("Hide category");
    app.wait_until_gone("Shelter");
    app.press("main-w");
    app.wait_until_gone("Two-person tent");
    let table = app.wait_for_at("products", |at| at.x < px(TREE));
    app.double_click_at(table);
    app.wait_for("Two-person tent");
    expect("the hidden column", app.sees("Shelter"), false);
    expect("the file", shop.ask("select name from products where id = 8"), "Wool socks");
}

/// Three tables before the first has arrived: every tab shows its own rows.
fn hurry(folder: &Path) {
    let mut app = Shop::new(folder).open();
    app.settle();
    let at: Vec<_> = ["customers", "orders", "order_items"].map(|t| app.wait_for_at(t, |at| at.x < px(TREE))).into();
    for position in at {
        app.press_mouse(position, MouseButton::Left, 1);
        app.press_mouse(position, MouseButton::Left, 2);
    }
    app.wait_for("quantity");
    expect("another table", (app.sees("Alder & Finch"), app.sees("customer_id")), (false, false));
    app.press("main-shift-[");
    app.wait_for("customer_id");
    app.press("main-shift-[");
    app.wait_for("Alder & Finch");
    expect("another table", app.sees("quantity"), false);
}

/// SQLite keeps text and bytes in one column, and the grid shows these two alike.
fn text_and_bytes(folder: &Path) {
    let shop = Shop::new(folder);
    shop.change("create table marks (id blob primary key, note text not null)");
    shop.change("insert into marks values (x'00ab', 'bytes'), ('0x00ab', 'text')");
    let mut app = shop.open();
    let table = app.wait_for_at("marks", |at| at.x < px(TREE));
    app.double_click_at(table);
    app.wait_for("bytes");
    app.double_click("text");
    app.replace_text("changed text");
    app.press("enter");
    app.press("main-s");
    let marks = "select typeof(id), note from marks order by typeof(id)";
    shop.wait_for(marks, "blob,bytes;text,changed text");
    app.wait_until_gone("1 staged change(s)");
    app.double_click("bytes");
    app.replace_text("changed bytes");
    app.press("enter");
    app.press("main-s");
    shop.wait_for(marks, "blob,changed bytes;text,changed text");
}

/// Changes, kept or thrown away in any order, against a list that says what the table must hold.
fn any_text(folder: &Path) {
    const TEXTS: &[&str] = &[
        "O'Brien",
        "x'); drop table products; --",
        "100 % \"quoted\"",
        "back\\slash",
        "雨傘 ☂ 👩‍👩‍👧",
        "  two  spaces  ",
        "null",
        "NULL",
        "-0012.50",
        "=1+1",
        "é",
    ];
    let mut random = Random::seeded();
    let shop = Shop::new(folder);
    let names = "select name from products order by id";
    let mut saved: Vec<String> = shop.ask(names).split(';').map(str::to_owned).collect();
    let mut shown = saved.clone();
    let mut app = shop.open();
    app.wait_for(&saved[0]);
    for _ in 0..40 {
        match random.below(5) {
            0 if shown != saved => {
                app.click("Discard");
                shown = saved.clone();
                app.wait_until_gone("Commit");
            }
            1 if shown != saved => {
                app.press("main-s");
                saved = shown.clone();
                app.until("the end of saving", |app| {
                    (!app.texts().iter().any(|t| t.ends_with("staged change(s)"))).then_some(())
                });
            }
            _ => {
                let row = random.below(shown.len());
                let text = *random.pick(TEXTS);
                let at = cells(&mut app, "name")[row].0;
                app.double_click_at(at);
                app.replace_text(text);
                app.press("enter");
                shown[row] = text.to_owned();
            }
        }
        expect("the column", column(&mut app, "name"), shown.clone());
        // Rows are parted here by a letter that no text has.
        let stored = shop.ask("select group_concat(name, '|') from (select name from products order by id)");
        expect("the table", stored, saved.join("|"));
    }
}

/// Somebody else creates and drops things. The tree says so after it was asked to look again.
fn refresh(folder: &Path) {
    let (server, mut app) = crate::rentals::open(
        folder,
        "CREATE TABLE harbours (id int PRIMARY KEY); CREATE SCHEMA annex;
         CREATE TABLE annex.berths (id int PRIMARY KEY); CREATE TABLE annex.piers (id int PRIMARY KEY)",
    );
    let app = &mut app;
    let in_tree = |at: Point<Pixels>| at.x < px(TREE);
    app.wait_for("harbours");
    app.click_where("annex", in_tree);
    app.wait_for_at("berths", in_tree);
    server.ask("DROP TABLE annex.berths; CREATE TABLE annex.cranes (id int)");
    server.ask("CREATE DATABASE winter");
    app.press("main-r");
    app.wait_for_at("cranes", in_tree);
    app.wait_for_at("winter", in_tree);
    app.wait_until_gone("berths");
    app.wait_for_at("harbours", in_tree);

    // The same after a change of one's own.
    let piers = app.still("piers", in_tree);
    app.press_mouse(piers, MouseButton::Right, 1);
    app.choose("Delete…");
    app.wait_for_part("piers");
    app.press("enter");
    server.wait_for("select count(*) from pg_tables where tablename = 'piers'", "0");
    app.until("no piers", |app| (app.count_at("piers", in_tree) == 0).then_some(()));

    // Without the server, what was known stays.
    server.stop();
    app.wait_for_no_messages();
    app.press("main-r");
    app.wait_for_message("");
    app.wait_for_at("cranes", in_tree);
    app.wait_for_at("winter", in_tree);
}
