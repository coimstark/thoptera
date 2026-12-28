//! Windows, tabs, panes, keys and settings.
use std::path::Path;

use gpui_kit::{MouseButton, Pixels, Point, Role};
use prism_ui::prelude::*;

use crate::Scenario;
use crate::queries::write;
use crate::rentals::{TREE, open};
use crate::screen::{Screen, expect};
use crate::shop::Shop;

const EDITOR: &str = "SQL editor, run, cancel, snippets";
const WINDOW: &str = "Workspace: tabs, panes, keys, settings";

pub const SCENARIOS: &[Scenario] = &[
    Scenario { name: "query::unsaved_text_is_not_closed_by_accident", feature: EDITOR, run: unsaved },
    Scenario { name: "query::a_saved_query_is_opened_again", feature: EDITOR, run: saved },
    Scenario { name: "query::a_saved_query_has_one_name_and_one_text", feature: EDITOR, run: saved_again },
    Scenario { name: "query::a_statement_is_formatted_and_that_undone", feature: EDITOR, run: format },
    Scenario { name: "query::a_snippet_is_kept_and_used", feature: EDITOR, run: snippet },
    Scenario { name: "workspace::a_restart_brings_the_tabs_back", feature: WINDOW, run: restart },
    Scenario { name: "workspace::connecting_does_not_take_the_front", feature: WINDOW, run: connecting },
    Scenario { name: "workspace::commands_and_tables_are_found_by_name", feature: WINDOW, run: palette },
    Scenario { name: "workspace::nothing_is_cut_off_in_a_small_window", feature: WINDOW, run: small },
    Scenario { name: "workspace::settings_are_kept", feature: WINDOW, run: settings },
    Scenario { name: "workspace::tabs_are_changed_with_keys", feature: WINDOW, run: tabs },
    Scenario { name: "workspace::two_documents_are_seen_at_once", feature: WINDOW, run: split },
    Scenario {
        name: "assistant::it_takes_the_question_and_says_what_is_missing",
        feature: "AI assistant",
        run: assistant,
    },
    Scenario { name: "plugins::the_window_opens_and_closes", feature: "Plugins", run: plugins },
];

const DRAFT: &str = "select 'draft' as a";

fn unsaved(folder: &Path) {
    let mut app = Shop::new(folder).query();
    write(&mut app, DRAFT);
    app.press("main-w");
    app.wait_for_part("SQL that is not saved");
    app.click("Cancel");
    app.wait_until_gone("Discard and Close");
    expect("the text", app.sql(), DRAFT);
    app.press("main-w");
    app.click("Discard and Close");
    app.wait_until_gone("Query 1.sql");
    // The example of a new query is nobody's work, and neither is an empty one.
    for empty in [false, true] {
        app.press("main-n");
        app.wait_for("Query 1.sql");
        if empty {
            app.replace_text("");
        }
        app.press("main-w");
        app.wait_until_gone("Query 1.sql");
    }
}

fn saved(folder: &Path) {
    let (_server, mut app) = open(folder, "CREATE TABLE harbours (id int PRIMARY KEY)");
    app.wait_for("harbours");
    app.press("main-n");
    write(&mut app, DRAFT);
    app.press("main-s");
    app.fill("Name:", "Drafts of today");
    app.press("enter");
    app.wait_for_message("Saved Drafts of today");
    app.press("main-w"); // Nothing is lost, so nothing is asked.
    app.wait_until_gone("Drafts of today");
    drop(app);
    let mut app = Screen::start();
    app.double_click("Outdoor shop");
    app.wait_for("harbours");
    app.click_control(Role::Button, "Query");
    app.double_click("Drafts of today");
    app.until("the statement", |app| (app.sql() == DRAFT).then_some(()));
}

fn saved_again(folder: &Path) {
    let (_server, mut app) = open(folder, "CREATE TABLE harbours (id int PRIMARY KEY)");
    app.wait_for("harbours");
    let above = |at: Point<Pixels>| at.x > px(TREE) && at.y < px(120.0);
    let listed = |at: Point<Pixels>| at.x > px(TREE) && at.y > px(120.0);
    app.press("main-n");
    write(&mut app, DRAFT);
    app.press("main-s");
    app.press("escape"); // Not now.
    app.wait_until_gone("Save Query");
    app.press("main-w");
    app.click("Cancel"); // Then it is not saved, and closing says so.
    app.press("main-s");
    app.fill("Name:", "Fleet");
    app.press("enter");
    app.wait_for_message("Saved Fleet");
    app.wait_for_no_messages();
    // Nobody is asked for the name again, and there is still one of it.
    write(&mut app, "select 'better' as a");
    app.press("main-s");
    app.wait_for_message("Saved Fleet");
    app.press("main-n");
    app.wait_for_at("Query 1.sql", above);
    write(&mut app, "select 'other' as a");
    app.press("main-s");
    app.fill("Name:", "fleet");
    app.press("enter");
    app.wait_for("There is already a query named fleet.");
    app.fill("Name:", "Crew");
    app.press("enter");
    app.wait_for_message("Saved Crew");
    app.wait_until_gone("Save Query");
    app.click_control(Role::Button, "Query");
    app.wait_for_at("Crew", listed);
    expect("queries named Fleet", app.count_at("Fleet", listed), 1);
    // One that is open is shown, not opened twice.
    let row = app.still("Fleet", listed);
    app.double_click_at(row);
    app.until("the better text", |app| (app.sql() == "select 'better' as a").then_some(()));
    expect("tabs named Fleet", app.count_at("Fleet", above), 1);

    app.click_control(Role::Button, "Query");
    let row = app.still("Fleet", listed);
    app.press_mouse(row, MouseButton::Right, 1);
    app.choose("Rename…");
    app.fill("Name:", "Whole fleet");
    app.press("enter");
    app.wait_for_at("Whole fleet", listed);
    app.wait_for_at("Whole fleet", above);
    let row = app.still("Whole fleet", listed);
    app.press_mouse(row, MouseButton::Right, 1);
    app.choose("Delete…");
    app.wait_for_part("cannot be undone");
    app.click_control(Role::Button, "Delete");
    app.until("the list without it", |app| (app.count_at("Whole fleet", listed) == 0).then_some(()));
    app.wait_for_at("Crew", listed);
    // Its text is in the open tab and nowhere else now.
    let tab = app.still("Whole fleet", above);
    app.click_at(tab);
    app.press("main-w");
    app.wait_for_part("SQL that is not saved");
}

fn format(folder: &Path) {
    let mut app = Shop::new(folder).query();
    let sql = "select id, name from products where price > 10";
    write(&mut app, sql);
    app.click("Format");
    app.until("lines", |app| app.sql().contains("FROM products\n").then_some(()));
    app.press("main-z");
    expect("after undoing", app.sql(), sql);
}

fn snippet(folder: &Path) {
    let (_server, mut app) = open(folder, "CREATE TABLE harbours (id int PRIMARY KEY)");
    app.wait_for("harbours");
    app.press("main-n");
    write(&mut app, DRAFT);
    app.press("main-alt-i");
    app.click_control(Role::Tab, "Snippets");
    app.click("Save Query as Snippet…");
    app.fill("Name:", "My draft");
    app.press("enter");
    app.wait_for("My draft");
    drop(app);
    let mut app = Screen::start();
    app.click("Query 1.sql");
    app.replace_text("");
    if app.elements().iter().all(|e| e.label() != Some("Snippets")) {
        app.press("main-alt-i"); // The pane was open before, which is no part of this.
    }
    app.click_control(Role::Tab, "Snippets");
    app.click("My draft");
    app.until("the snippet", |app| app.sql().contains(DRAFT).then_some(()));
}

fn restart(folder: &Path) {
    let (_server, mut app) =
        open(folder, "CREATE TABLE harbours (id int PRIMARY KEY, name text); INSERT INTO harbours VALUES (1, 'Koper')");
    app.double_click("harbours");
    app.wait_for("Koper");
    app.press("main-n");
    write(&mut app, DRAFT);
    drop(app);
    let mut app = Screen::start();
    app.click("Query 1.sql");
    expect("the text", app.sql(), DRAFT);
    app.press("main-w");
    app.wait_for_part("SQL that is not saved"); // Also after a restart.
    app.click("Cancel");
    // The table that came back fills as soon as its connection is open, without being opened again.
    app.click("harbours@postgres.public (Outdoor shop)");
    app.wait_for("Connect and Load");
    app.double_click("Outdoor shop");
    app.wait_for_message("Connected");
    app.click("harbours@postgres.public (Outdoor shop)");
    app.wait_for("Koper");
    // To choose the connection does not fold what is under it.
    let table = app.still("harbours", |at| at.x < px(TREE));
    app.click_where("Outdoor shop", |at| at.x < px(TREE));
    expect("the tree", app.still("harbours", |at| at.x < px(TREE)), table);
}

/// Somebody opens a query and writes while the server still answers.
fn connecting(folder: &Path) {
    let (_server, mut app) = open(folder, "CREATE TABLE harbours (id int PRIMARY KEY)");
    app.press("main-n");
    app.replace_text(DRAFT);
    app.wait_for_message("Connected");
    app.settle();
    expect("the text", app.sql(), DRAFT);
    app.type_text(", 2 as b");
    expect("the text", app.sql(), "select 'draft' as a, 2 as b");
}

fn palette(folder: &Path) {
    let mut app = Shop::new(folder).open();
    app.press("main-p");
    app.type_text("cust");
    app.settle();
    app.press("enter");
    app.wait_for("Alder & Finch");
    app.press("main-k");
    app.type_text("new query");
    app.settle();
    app.press("enter");
    app.wait_for("Query 1.sql");
    app.press("main-k");
    app.wait_for_part("results");
    app.type_text("zzzz");
    app.press("escape");
    app.press("escape");
    app.until("the palette to close", |app| (!app.texts().iter().any(|t| t.ends_with("results"))).then_some(()));
    app.replace_text("select 1"); // The keyboard is back where it was.
    expect("the text", app.sql(), "select 1");
}

/// Every control that can be seen has to be inside the window.
fn small(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.type_text("select 1");
    app.press("escape");
    for (width, height) in [(1024., 700.), (900., 600.), (1440., 900.)] {
        app.resize(width, height);
        for name in ["Run", "Save", "Query 1.sql", "Result"] {
            let facts = app.frame();
            let fact = facts.iter().find(|f| f.text.as_ref() == name);
            let inside = fact.is_some_and(|f| f.bounds.right() <= px(width) && f.bounds.bottom() <= px(height));
            assert!(inside, "{name} at {width} x {height}: {:?}", fact.map(|f| f.bounds));
        }
    }
    app.press("main-b");
    app.wait_until_gone("Views");
    app.press("main-b");
    app.wait_for("Views");
}

fn settings(folder: &Path) {
    let (_server, mut app) = open(folder, "CREATE TABLE harbours (id int PRIMARY KEY)");
    app.wait_for("harbours");
    app.press("main-,");
    app.click_control(Role::RadioButton, "Dark");
    app.settle();
    app.click("Done");
    app.settle();
    drop(app);
    let mut app = Screen::start();
    app.press("main-,");
    app.until("the dark look", |app| {
        let dark = app.elements().into_iter().find(|e| e.label() == Some("Dark"));
        dark.is_some_and(|e| e.selected() == Some(true)).then_some(())
    });
}

fn split(folder: &Path) {
    let mut app = Shop::new(folder).query();
    write(&mut app, DRAFT);
    app.double_click("customers");
    app.wait_for("Alder & Finch");
    app.press("main-\\");
    app.wait_for("Format"); // The query is beside the table.
    app.wait_for("Alder & Finch");
    app.press("main-\\");
    app.wait_until_gone("Format");
    app.wait_for("Alder & Finch");
}

fn tabs(folder: &Path) {
    let mut app = Shop::new(folder).open();
    for text in ["select 1", "select 2", "select 3"] {
        app.press("main-n");
        app.replace_text(text);
        app.press("escape");
    }
    app.press("main-shift-[");
    expect("one back", app.sql(), "select 2");
    app.type_text("0"); // The keyboard goes along.
    expect("one back", app.sql(), "select 20");
    app.press("main-shift-]");
    expect("forward", app.sql(), "select 3");
    app.press("main-w");
    app.click("Discard and Close");
    app.until("the one beside it", |app| (app.sql() == "select 20").then_some(()));
}

fn assistant(folder: &Path) {
    let mut app = Shop::new(folder).open();
    app.press("main-j");
    app.type_text("how many customers are there?");
    let question = app.elements().into_iter().find(|e| e.role() == Some(Role::MultilineTextInput)).expect("a field");
    expect("the question", question.value().unwrap_or_default().to_string(), "how many customers are there?");
    app.click_control(Role::Button, "Ask");
    app.wait_for("how many customers are there?");
    // The answer has formatted text, which only a picture shows. That it came is seen by the button.
    app.wait_for_control(Role::Button, "Ask");
    app.press("main-j");
    app.wait_until_gone("Database Assistant");
}

fn plugins(folder: &Path) {
    let mut app = Shop::new(folder).open();
    app.click("Others");
    app.choose("Plugins & Extensions…");
    app.wait_for_part("Installed (0)");
    app.click("Done");
    app.wait_for("Two-person tent");
}
