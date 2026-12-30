//! Work that takes minutes: a large table, a long result and many hours in one window. These measure
//! and do not judge how fast something is; what they demand is that the app stays right.
//!
//! `cargo nextest run --test behavior --profile long` runs them one after another. The numbers belong
//! to a development build that draws without a display, so they show how something grows and what is
//! slower than the rest, not how fast the released app is.
use std::path::Path;

use gpui_kit::{Role, point, px};

use crate::Scenario;
use crate::rentals::TREE;
use crate::screen::{Screen, expect, measure_memory, timed};
use crate::sessions;
use crate::shop::Shop;

const WINDOW: &str = "Workspace: tabs, panes, keys, settings";

pub const SCENARIOS: &[Scenario] = &[
    Scenario { name: "long::a_million_rows", feature: "Data grid: paging, sort, filter", run: rows },
    Scenario { name: "long::a_long_result", feature: "SQL editor, run, cancel, snippets", run: result },
    Scenario { name: "long::hours_in_one_window", feature: WINDOW, run: sessions::long },
    Scenario { name: "long::tabs_come_and_go", feature: WINDOW, run: tabs },
    Scenario { name: "long::closed_tabs_are_given_back", feature: WINDOW, run: closed_tabs },
];

const MILLION: &str = "
    CREATE TABLE readings (id INTEGER PRIMARY KEY, station TEXT, value REAL, note TEXT);
    WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000000)
    INSERT INTO readings SELECT i, 'station ' || (i % 977), (i * 7919 % 100003) / 10.0, 'reading no. ' || i FROM n;";

fn in_grid(at: gpui_kit::Point<gpui_kit::Pixels>) -> bool {
    at.x > px(TREE) && at.y > px(112.)
}

fn rows(folder: &Path) {
    let shop = Shop::new(folder);
    shop.change(MILLION);
    let mut app = shop.open();
    let app = &mut app;
    measure_memory("memory, the app is open");
    let table = app.wait_for_at("readings", |at| at.x < px(TREE));
    timed("the table opens", || {
        app.double_click_at(table);
        app.wait_for("reading no. 1");
    });
    measure_memory("memory, a page is loaded");
    for _ in 0..40 {
        timed("scrolling by ten rows", || app.scroll(point(px(800.), px(400.)), -10.));
    }
    let first = |app: &mut Screen, id: &str| app.wait_for_at(id, in_grid);
    timed("the last page", || {
        app.click_control(Role::Button, "Last page (counts the rows)");
        // Without a scroll position left from the first page.
        first(app, &format!("{}", 1_000_000 - 1000 + 1));
    });
    timed("the first page again", || {
        app.click_control(Role::Button, "First page");
        first(app, "reading no. 1");
    });
    timed("sorted without an index", || {
        app.click_control(Role::Button, "Sort by value");
        app.until("the largest or the smallest value first", |app| {
            (app.sees("10000.2") || app.sees("0.1")).then_some(())
        });
    });
    measure_memory("memory, after sorting");
}

fn result(folder: &Path) {
    let shop = Shop::new(folder);
    shop.change(MILLION);
    let mut app = shop.query();
    let app = &mut app;
    app.type_text("select * from readings");
    app.press("escape");
    measure_memory("memory, before");
    for _ in 0..5 {
        timed("2000 rows of a million", || {
            app.press("main-enter");
            app.wait_for("Result (2000)");
            app.until("the statement to end", |app| (!app.sees("Stop")).then_some(()));
        });
        measure_memory("memory, after a run");
    }
    for _ in 0..40 {
        timed("scrolling by ten rows", || app.scroll(point(px(800.), px(700.)), -10.));
    }
    for letter in " where station = 'station 5' and value > 100".chars() {
        // The caret is where the text ended.
        timed("one letter with a result below", || app.type_text(&letter.to_string()));
    }
    expect("the text", app.sql(), "select * from readings where station = 'station 5' and value > 100".to_owned());
}

/// Shows how memory goes while tables and queries come and go.
fn tabs(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.open();
    let app = &mut app;
    let tables = ["products", "customers", "orders", "order_items"];
    for _ in 0..12 {
        for table in tables {
            let entry = app.wait_for_at(table, |at| at.x < px(TREE));
            timed("a table opens", || {
                app.double_click_at(entry);
                app.wait_for(&format!("{table}@main (outdoor-shop.db)"));
            });
        }
        for n in 0..6 {
            timed("a query opens, runs and closes", || {
                app.press("main-n");
                app.press("main-a");
                app.type_text(&format!("select {n} + 100 as sum"));
                app.press("escape");
                app.press("main-enter");
                app.wait_for(&format!("10{n}"));
                app.press("main-a");
                app.press("backspace");
                app.press("main-w");
            });
            app.settle();
            if app.sees("Discard and Close") {
                app.click("Discard and Close");
                app.wait_until_gone("Discard and Close");
            }
        }
        measure_memory("memory after a round");
    }
}

/// Every list of suggestions that opened once stayed in memory until the app was quit: about 50 KB
/// each, some 250 KB for each tab here. See vendor/gpui-component/THOPTERA.md.
fn closed_tabs(folder: &Path) {
    let mut app = Shop::new(folder).open();
    let one = |app: &mut Screen, n: usize| {
        app.press("main-n");
        app.press("main-a");
        app.type_text("sel");
        app.wait_for_suggestion("SELECT");
        app.press("enter");
        app.type_text(&format!(" {n} + 1000 as total fr"));
        app.wait_for_suggestion("FROM");
        app.press("enter");
        app.type_text(" prod");
        app.wait_for_suggestion("products");
        app.press("enter");
        app.type_text(" limit 1");
        app.press("escape");
        app.press("main-enter");
        app.wait_for(&format!("{}", n + 1000));
        app.press("main-w");
        app.settle();
        if app.sees("Discard and Close") {
            app.click("Discard and Close");
            app.wait_until_gone("Discard and Close");
        }
    };
    // Caches, fonts and the history of the first tabs are kept on purpose.
    for n in 0..80 {
        one(&mut app, n);
    }
    let before = measure_memory("memory after 80 tabs");
    app.gives_back(160, |app| {
        for n in 80..240 {
            one(app, n);
            if (n + 1) % 40 == 0 {
                measure_memory("memory after 40 more tabs");
            }
        }
    });
    if let (Some(before), Some(after)) = (before, measure_memory("memory after 240 tabs")) {
        // The defect left 40 MB here.
        assert!(after - before < 15., "160 closed tabs left {:.0} MB", after - before);
    }
}
