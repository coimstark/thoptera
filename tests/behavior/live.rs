//! Suggestions with the names of a real Tibero server. Nothing is written, no table is read and no
//! statement of the editor runs. `DBX_TIBERO_ENV_FILE` names the connection file. The report of a
//! `live::` scenario says at which line it failed, and never what was on the screen.
use std::path::Path;

use gpui_kit::px;
use tokio_util::sync::CancellationToken;

use thoptera_desktop::app::{AppServices, connect_connection, execute_sql, home_schema, list_schemas, save_connection};
use thoptera_desktop::tasks::DbRuntime;

use crate::Scenario;
use crate::rentals::TREE;
use crate::screen::Screen;
use crate::tibero::tibero_config;

pub const SCENARIOS: &[Scenario] =
    &[Scenario { name: "live::tibero_names_are_suggested", feature: "Tibero 7", run: names }];

const NAME: &str = "Live";

/// What the catalog says, asked without the app's own reading for suggestions.
struct Catalog {
    table: String,
    column: String,
    other_schema: String,
    other_table: String,
}

fn catalog() -> Catalog {
    let runtime = DbRuntime::new().expect("runtime");
    let services = AppServices::open_real(&runtime).expect("the test profile");
    let state = services.app_state().expect("a profile");
    let mut connection = tibero_config(NAME);
    connection.read_only = true;
    runtime.block_on(async {
        save_connection(state.clone(), connection.clone()).await.expect("save");
        connect_connection(state.clone(), connection.clone()).await.expect("connect");
        let database = connection.database.clone().unwrap_or_default();
        let schemas = list_schemas(state.clone(), connection.id.clone(), database.clone()).await.expect("schemas");
        let home = home_schema(&connection, &schemas).expect("a schema of the login").clone();
        let ask = async |sql: String| {
            let (id, database) = (connection.id.clone(), database.clone());
            let read = execute_sql(state.clone(), id, database, None, sql, None, CancellationToken::new());
            let rows = read.await.expect("the catalog").rows;
            rows.iter().map(|row| row.iter().map(|v| v.as_str().unwrap_or_default().to_string()).collect()).collect()
        };
        let of = |owner: &str| {
            format!(
                "SELECT OWNER, TABLE_NAME FROM ALL_TABLES WHERE OWNER {owner} AND LENGTH(TABLE_NAME) > 6
                 AND REGEXP_LIKE(TABLE_NAME, '^[A-Z][A-Z0-9_]+$') AND REGEXP_LIKE(OWNER, '^[A-Z][A-Z0-9_]+$')
                 ORDER BY OWNER, TABLE_NAME"
            )
        };
        let own: Vec<Vec<String>> = ask(of(&format!("= '{home}'"))).await;
        let others: Vec<Vec<String>> = ask(of(&format!("NOT IN ('{home}', 'SYS', 'SYSCAT', 'SYSGIS')"))).await;
        println!("{} schemas, {} tables of the login, {} of others", schemas.len(), own.len(), others.len());
        // One in the middle: the first ones would be in every list.
        let own = own.get(own.len() / 2).or(others.first()).expect("a table").clone();
        let other = others.iter().find(|row| row[0] != own[0]).expect("a table of another schema").clone();
        let columns: Vec<Vec<String>> = ask(format!(
            "SELECT COLUMN_NAME FROM ALL_TAB_COLUMNS WHERE OWNER = '{}' AND TABLE_NAME = '{}'
             AND REGEXP_LIKE(COLUMN_NAME, '^[A-Z][A-Z0-9_]+$') ORDER BY COLUMN_ID",
            own[0], own[1]
        ))
        .await;
        assert_eq!(own[0], home, "the login has no table of its own");
        Catalog {
            table: own[1].clone(),
            column: columns.last().expect("a column")[0].clone(),
            other_schema: other[0].clone(),
            other_table: other[1].clone(),
        }
    })
}

/// Chooses a suggestion with the keys, and tells how long the list took.
#[track_caller]
fn accept(app: &mut Screen, label: &str) {
    let start = std::time::Instant::now();
    let same = |found: &str| found.eq_ignore_ascii_case(label);
    app.until("a list with the name", |app| app.suggestions().iter().any(|name| same(name)).then_some(()));
    println!("the list came after {} ms", start.elapsed().as_millis());
    for _ in 0..app.suggestions().len() {
        if app.chosen_suggestion().is_some_and(|name| same(&name)) {
            app.press("enter");
            app.settle();
            return;
        }
        app.press("down");
    }
    panic!("the name cannot be chosen");
}

fn names(_: &Path) {
    let catalog = catalog();
    let mut app = Screen::start();
    let app = &mut app;
    app.double_click(NAME);
    let schema = app.until("the tree", |app| app.texts_at(|at| at.x < px(TREE)).get(4).cloned());
    drop(schema);
    app.press("main-n");
    app.press("main-a");
    app.press("backspace");
    app.type_text("sel");
    accept(app, "select");
    assert!(app.sql().trim().eq_ignore_ascii_case("select"), "letters are doubled");

    app.type_text(" * from ");
    app.type_text(&catalog.table[..5].to_lowercase());
    accept(app, &catalog.table);
    let expected = format!("select * from {}", catalog.table);
    assert!(app.sql().trim().eq_ignore_ascii_case(&expected), "the table replaces what was typed");

    app.type_text(" t where t.");
    accept(app, &catalog.column);
    assert!(app.sql().to_lowercase().ends_with(&format!(" t where t.{}", catalog.column).to_lowercase()));

    app.press("main-a");
    app.press("backspace");
    app.type_text(&format!("select * from {}.", catalog.other_schema));
    app.type_text(&catalog.other_table[..4]);
    accept(app, &catalog.other_table);
    let expected = format!("select * from {}.{}", catalog.other_schema, catalog.other_table);
    assert!(app.sql().trim().eq_ignore_ascii_case(&expected), "a table of another schema");
}
