//! What a person finds out about a database they do not know: search, profiles and what follows.
use std::path::Path;

use gpui_kit::Role;
use thoptera_desktop::features::tools::{OpenTool, ToolKind};

use crate::Scenario;
use crate::queries::write;
use crate::screen::expect;
use crate::shop::Shop;

const SEARCH: &str = "Search in databases";
const PROFILE: &str = "Data profiling";

pub const SCENARIOS: &[Scenario] = &[
    Scenario { name: "search::names_columns_and_values_lead_to_their_place", feature: SEARCH, run: search },
    Scenario { name: "profile::a_table_and_a_result_are_described", feature: PROFILE, run: profile },
];

fn search(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.open();
    app.run(OpenTool(ToolKind::Search));
    app.wait_for("Double-click a result to go there.");
    app.type_text("customer");
    app.press("enter");
    app.wait_for("2 found");
    app.wait_for("customer_id INTEGER");

    // Values are only read where a person names the tables.
    app.click_control(Role::Switch, "Values");
    app.click("Find");
    app.wait_for_part("Name the tables whose values");
    app.click_control(Role::Switch, "Columns");
    app.fill("Tables to read", "cust*, orders");
    app.fill("Find", "kite");
    app.press("enter");
    app.wait_for("1 found");
    app.double_click("name = Paper Kite School");
    // The table opens with the condition that finds the row.
    app.wait_for("Porto");
    expect("another customer", app.sees("Quiet Trails"), false);
}

fn profile(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.open();
    app.run(OpenTool(ToolKind::Profile));
    app.wait_for("Reads the first rows and counts them here.");
    app.click("Analyze");
    app.wait_for("Exact: all 12 rows were read");
    // The prices, added up without the database.
    app.wait_for("1220.8");
    app.fill("Rows to read", "5");
    app.click("Analyze");
    app.wait_for_part("Sampled: the first 5 rows");
    app.wait_for("648.15");
    app.click_control(Role::Switch, "All rows, counted by the database");
    app.fill("Columns", "price, category");
    app.click("Analyze");
    app.wait_for("Exact: all 12 rows, counted by the database");
    app.click("category");
    app.wait_for("3 · 25.0 %");
    expect("a column that was left out", app.sees("weight_g"), false);

    app.press("main-n");
    app.press("main-a");
    write(&mut app, "select city, joined from customers where id < 4");
    app.press("main-enter");
    app.wait_for("Result (1)");
    app.run(OpenTool(ToolKind::Profile));
    app.wait_for("The 3 rows of the result");
    app.wait_for("2024-03-11");
}
