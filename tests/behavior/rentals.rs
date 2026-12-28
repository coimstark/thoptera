//! Tents and their rentals on a PostgreSQL server that lives for one scenario.
use std::path::Path;

use dbx_core::models::connection::{ConnectionConfig, DatabaseType};
use gpui_kit::{MouseButton, Pixels, Point, point};
use prism_ui::prelude::*;
use thoptera_desktop::app::{AppServices, default_connection_config, save_connection};
use thoptera_desktop::tasks::DbRuntime;

use crate::Scenario;
use crate::postgres::Server;
use crate::screen::{Screen, expect, note};

pub const SCENARIOS: &[Scenario] = &[
    Scenario { name: "designer::checks_are_added_changed_refused_and_dropped", feature: "Table designer", run: checks },
    Scenario { name: "designer::triggers_are_added_refused_and_dropped", feature: "Table designer", run: triggers },
    Scenario { name: "designer::a_refused_foreign_key_is_corrected", feature: "Table designer", run: foreign_key },
    Scenario {
        name: "grid::rows_are_edited_refused_added_and_deleted",
        feature: "Data grid: edit, insert, delete, paste",
        run: rows,
    },
    Scenario {
        name: "grid::a_value_filters_and_a_key_is_followed",
        feature: "Data grid: paging, sort, filter",
        run: filter_and_follow,
    },
    Scenario { name: "builder::a_join_is_built_and_run", feature: "Visual query builder", run: build_query },
    Scenario { name: "builder::a_union_is_built_and_run", feature: "Visual query builder", run: build_union },
    Scenario { name: "users::one_column_is_granted", feature: "Users and privileges", run: column_privileges },
    Scenario { name: "transfer::a_table_goes_into_another_database", feature: "Transfer", run: transfer },
];

/// Two tents, and two rentals of the second. The server refuses prices that are not positive.
const RENTALS: &str = "
    CREATE TABLE tents (id int PRIMARY KEY, name text NOT NULL, price numeric(10,2) NOT NULL, note text,
        CONSTRAINT price_ok CHECK (price > 0));
    INSERT INTO tents VALUES (1, 'Two-person tent', 249, 'last year'), (2, 'Tarp', 60, NULL);
    CREATE TABLE rentals (nr int PRIMARY KEY, tent_id int NOT NULL REFERENCES tents, days int NOT NULL);
    INSERT INTO rentals VALUES (501, 2, 77), (502, 2, 14)";

/// Saves the server as a connection, as if somebody had added it on another day.
pub fn save(server: &Server, name: &str) {
    let mut connection = default_connection_config(DatabaseType::Postgres, name);
    connection.port = server.port;
    connection.username = "postgres".into();
    connection.database = Some("postgres".into());
    save_as(connection);
}

pub fn save_as(connection: ConnectionConfig) {
    note(format!("the profile has the connection {:?}", connection.name));
    let runtime = DbRuntime::new().expect("runtime");
    let services = AppServices::open_real(&runtime).expect("the test profile");
    runtime.block_on(save_connection(services.app_state().expect("a profile"), connection)).expect("save");
}

/// The app with an open connection to a server that holds what `sql` creates.
pub fn open(folder: &Path, sql: &str) -> (Server, Screen) {
    let server = Server::start(folder);
    server.ask(sql);
    save(&server, "Outdoor shop");
    let mut app = Screen::start();
    app.double_click("Outdoor shop");
    (server, app)
}

fn design(app: &mut Screen, table: &str, part: &str) {
    let entry = app.wait_for_at(table, |at| at.x < px(TREE));
    app.press_mouse(entry, MouseButton::Right, 1);
    app.choose("Design Table");
    app.click(part);
}

/// The window is 1440 wide, and a check's buttons and fields have no text to look for.
const EDIT: f32 = 1393.;
const DROP: f32 = 1416.;
const CONDITION: f32 = 900.;
const ROW: f32 = 29.;

/// A draft stands below it. Which one it is depends on the server: PostgreSQL 18 also lists NOT NULL.
fn last_constraint(app: &mut Screen) -> Point<Pixels> {
    let first = app.wait_for("price_ok");
    let names: Vec<String> = app.texts().into_iter().filter(|text| text.starts_with("tents_")).collect();
    names
        .iter()
        .map(|name| app.wait_for(name))
        .chain([first])
        .max_by(|a, b| f32::from(a.y).total_cmp(&f32::from(b.y)))
        .unwrap()
}

fn checks(folder: &Path) {
    let (server, mut app) = open(folder, RENTALS);
    let app = &mut app;
    app.wait_for("tents");
    design(app, "tents", "Constraints");
    app.wait_for("price_ok");
    let stored = || {
        server.ask(
            "SELECT string_agg(conname || ' ' || pg_get_constraintdef(oid), '; ' ORDER BY conname)
             FROM pg_constraint WHERE conrelid = 'tents'::regclass AND contype = 'c'",
        )
    };
    let write = |app: &mut Screen, condition: &str| {
        let last = last_constraint(app);
        app.click_at(point(px(CONDITION), last.y + px(ROW)));
        app.press("main-a");
        app.type_text(condition);
    };

    app.click("Add Check");
    write(app, "length(name) > 2");
    app.click("Save (1)");
    app.wait_for("chk_tents_1");
    assert_eq!(stored(), "chk_tents_1 CHECK ((length(name) > 2)); price_ok CHECK ((price > (0)::numeric))");

    let row = app.wait_for("price_ok");
    app.click_at(point(px(EDIT), row.y));
    write(app, "price >= 10");
    app.click("Save (1)");
    app.click("Apply DDL");
    app.wait_for("CHECK (price >= 10::numeric)");
    assert_eq!(stored(), "chk_tents_1 CHECK ((length(name) > 2)); price_ok CHECK ((price >= (10)::numeric))");

    app.wait_for_no_messages();
    // The tarp costs 60, so the server refuses this. The check must stay as it was.
    let row = app.wait_for("price_ok");
    app.click_at(point(px(EDIT), row.y));
    write(app, "price > 100");
    app.click("Save (1)");
    app.click("Apply DDL");
    app.wait_for_message("price_ok");
    assert_eq!(stored(), "chk_tents_1 CHECK ((length(name) > 2)); price_ok CHECK ((price >= (10)::numeric))");

    // Undo the draft, then drop the other check.
    let last = last_constraint(app);
    app.click_at(point(px(DROP), last.y + px(ROW)));
    let row = app.wait_for("chk_tents_1");
    app.click_at(point(px(DROP), row.y));
    app.wait_for_no_messages(); // One covers the button.
    app.click("Save (1)");
    app.click("Apply DDL");
    app.wait_for("CHECK (price >= 10::numeric)");
    app.until("the check to be dropped", |_| (stored() == "price_ok CHECK ((price >= (10)::numeric))").then_some(()));
}

/// Adds a trigger as text, and changes it into one that the server refuses.
fn triggers(folder: &Path) {
    let (server, mut app) = open(folder, RENTALS);
    let app = &mut app;
    server.ask("CREATE FUNCTION note() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'");
    let stored =
        || server.ask("SELECT string_agg(pg_get_triggerdef(oid), '; ') FROM pg_trigger WHERE NOT tgisinternal");
    let write = |app: &mut Screen, label: &str, sql: &str| {
        let row = app.wait_for(label);
        app.click_at(row + point(px(200.), px(80.)));
        app.press("main-a");
        app.type_text(sql);
    };
    let definition = |function: &str| {
        format!("CREATE TRIGGER noted BEFORE UPDATE OF price ON public.tents FOR EACH ROW EXECUTE FUNCTION {function}")
    };
    let expected = definition("note()");

    design(app, "tents", "Triggers");
    app.click("Add Trigger");
    write(app, "New trigger", &expected);
    app.click("Save (2)");
    app.wait_for("BEFORE UPDATE");
    expect("on the server", stored(), expected.as_str());

    app.wait_for_no_messages();
    let row = app.wait_for("noted");
    app.click_at(point(px(EDIT), row.y));
    write(app, "noted", &definition("missing()"));
    app.click("Save (3)");
    app.click("Apply DDL");
    app.wait_for_message("missing");
    assert_eq!(stored(), expected, "the old trigger must stay");

    app.wait_for_no_messages();
    let row = app.wait_for("noted");
    app.click_at(point(px(DROP), row.y)); // Undo the draft, then drop the trigger.
    let row = app.wait_for("BEFORE UPDATE");
    app.click_at(point(px(DROP), row.y));
    app.click("Save (1)");
    app.click("Apply DDL");
    app.wait_for("No triggers");
    expect("on the server", stored(), "");
}

/// The buttons under the grid have icons only.
const ADD_ROW: (f32, f32) = (261., 861.);
const DELETE_ROW: (f32, f32) = (283., 861.);
const GRID_ROW: f32 = 22.;

/// Edits rows in the grid. The table accepts only positive prices.
fn rows(folder: &Path) {
    let (server, mut app) = open(folder, RENTALS);
    let app = &mut app;
    app.double_click("tents");
    app.wait_for("Tarp");
    let stored = || server.ask("SELECT string_agg(t::text, ' ' ORDER BY id) FROM tents t");
    let wait_for_rows = |app: &mut Screen, expected: &str| {
        app.until(expected, |_| (stored() == expected).then_some(()));
        // The grid can be edited again when it was told, and has loaded the rows anew.
        app.wait_for_message("");
        app.wait_for_no_messages();
        app.wait_for("Big tarp's");
    };
    let edit = |app: &mut Screen, cell: &str, value: &str| {
        app.double_click(cell);
        app.press("main-a");
        app.type_text(value);
        app.press("enter");
    };

    edit(app, "Tarp", "Big tarp's");
    assert!(stored().contains("(2,Tarp,60.00,)"), "an edit was written before it was committed");
    app.click("Commit");
    wait_for_rows(app, "(1,\"Two-person tent\",249.00,\"last year\") (2,\"Big tarp's\",60.00,)");

    edit(app, "60.00", "-5");
    app.click("Commit");
    app.wait_for_message("check");
    assert!(stored().contains(",60.00,"));
    app.wait_for("-5"); // What was typed is still there to be corrected.
    app.wait_for_no_messages();
    app.click("Discard");
    app.wait_for("60.00");

    let note = app.wait_for("last year");
    app.press_mouse(note, MouseButton::Right, 1);
    app.choose("Set to NULL");
    app.click("Commit");
    wait_for_rows(app, "(1,\"Two-person tent\",249.00,) (2,\"Big tarp's\",60.00,)");

    app.click_at(point(px(ADD_ROW.0), px(ADD_ROW.1)));
    app.wait_for("Commit");
    for (column, value) in [("# INT", "3"), ("T TEXT", "Hammock"), ("# DEC", "45.5")] {
        let cell = point(app.wait_for(column).x, app.wait_for("Big tarp's").y + px(GRID_ROW));
        app.click_at(cell);
        app.press_mouse(cell, MouseButton::Left, 2);
        app.press("main-a");
        app.type_text(value);
        app.press("enter");
    }
    app.click("Commit");
    wait_for_rows(app, "(1,\"Two-person tent\",249.00,) (2,\"Big tarp's\",60.00,) (3,Hammock,45.50,)");

    app.click("Two-person tent");
    app.click_at(point(px(DELETE_ROW.0), px(DELETE_ROW.1)));
    app.click("Commit");
    wait_for_rows(app, "(2,\"Big tarp's\",60.00,) (3,Hammock,45.50,)");
}

/// Narrows the rentals by a value, then goes along the foreign key to the tent.
fn filter_and_follow(folder: &Path) {
    let (_server, mut app) = open(folder, RENTALS);
    let app = &mut app;
    app.double_click("rentals");
    let days = app.wait_for("77");
    app.press_mouse(days, MouseButton::Right, 1);
    app.choose("Show Only This Value");
    app.wait_until_gone("14");

    let tent = point(app.wait_for("tent_id").x, app.wait_for("77").y);
    app.press_mouse(tent, MouseButton::Right, 1);
    app.choose("Open Referenced Row in tents");
    app.wait_for("Tarp");
    app.wait_until_gone("Two-person tent");
}

/// Where the tree ends, and the builder's list of tables.
pub const TREE: f32 = 248.;
const TABLES: f32 = 449.;

/// Joins two tables in the query builder, and runs what it wrote.
fn build_query(folder: &Path) {
    let (_server, mut app) = open(folder, RENTALS);
    let app = &mut app;
    app.wait_for("tents");
    app.click("New Query");
    app.press("main-a");
    app.press("backspace");
    app.click("Builder");
    // The names are in the tree on the left as well, and in the pane on the right.
    for table in ["rentals", "tents"] {
        let entry = app.wait_for_at(table, |at| (px(TREE)..px(TABLES)).contains(&at.x));
        app.click_at(entry);
        app.press_mouse(entry, MouseButton::Left, 2);
    }
    // The box before a column, on the first card and on the second.
    for (column, card) in [("days", 0.), ("name", 240.)] {
        let row = app.wait_for_at(column, |at| at.x > px(TABLES + card));
        app.click_at(point(px(TABLES + card + 34.), row.y));
    }
    app.click("Insert into Editor");
    app.click("Run");
    app.wait_for("Result (2)");
    app.wait_for("77");
    app.wait_for("14");
    app.wait_for_at("Tarp", |at| at.y > px(500.));
}

/// The days of the rentals and the numbers of the tents, in one list.
fn build_union(folder: &Path) {
    let (_server, mut app) = open(folder, RENTALS);
    let app = &mut app;
    app.wait_for("tents");
    app.click("New Query");
    app.press("main-a");
    app.press("backspace");
    app.click("Builder");
    let show = |app: &mut Screen, table: &str, column: &str| {
        let entry = app.wait_for_at(table, |at| (px(TREE)..px(TABLES)).contains(&at.x));
        app.click_at(entry);
        app.press_mouse(entry, MouseButton::Left, 2);
        let row = app.wait_for_at(column, |at| at.x > px(TABLES));
        app.click_at(point(px(TABLES + 34.), row.y));
    };
    show(app, "rentals", "days");
    app.click("Union");
    show(app, "tents", "id");
    app.wait_for("SELECT 2");
    app.click("Insert into Editor");
    app.click("Run");
    app.wait_for("Result (4)");
}

/// Lets an account read one column, and looks at the server.
fn column_privileges(folder: &Path) {
    let (server, mut app) = open(folder, RENTALS);
    let app = &mut app;
    app.wait_for("tents");
    server.ask("CREATE ROLE clerk LOGIN");
    app.click("User");
    app.click("clerk");
    app.click("Column Privileges…");
    app.press("tab");
    app.type_text("tents");
    app.click("Show");
    app.wait_for("clerk on public.tents");
    let privilege = app.wait_for("SELECT");
    let column = app.wait_for_at("price", |at| at.x > px(TREE));
    app.click_at(point(privilege.x, column.y));
    app.click("Apply…");
    app.click("Apply");
    app.wait_for_message("");
    let has = "SELECT string_agg(attname, ' ') FROM pg_attribute WHERE attrelid = 'tents'::regclass
               AND attnum > 0 AND has_column_privilege('clerk', attrelid, attnum, 'SELECT')";
    assert_eq!(server.ask(has), "price");
}

/// Adds a foreign key: first one the rows refuse, then a correct one.
fn foreign_key(folder: &Path) {
    let (server, mut app) = open(folder, RENTALS);
    let app = &mut app;
    let stored = || {
        server.ask(
            "SELECT string_agg(conname || ' ' || pg_get_constraintdef(oid), '; ' ORDER BY conname)
             FROM pg_constraint WHERE conrelid = 'rentals'::regclass AND contype = 'f'",
        )
    };
    design(app, "rentals", "Foreign Keys");
    app.wait_for("rentals_tent_id_fkey");
    app.click("Add Foreign Key");
    // The fields of the new key, under the row of the existing one.
    let fill = |app: &mut Screen, x: f32, value: &str| {
        let row = app.wait_for("rentals_tent_id_fkey");
        app.click_at(point(px(x), row.y + px(31.)));
        app.press("main-a");
        app.type_text(value);
    };
    fill(app, 500., "nr"); // There is no tent 501.
    fill(app, 718., "tents");
    fill(app, 835., "id");
    // The existing key says the same, one row higher.
    let row = app.wait_for("rentals_tent_id_fkey");
    let action = app.wait_for_at("ON DELETE NO ACTION", |at| at.y > row.y + px(10.));
    app.click_at(action);
    app.wait_for("ON DELETE CASCADE");
    app.wait_for_no_messages();
    app.click("Save (1)");
    app.wait_for_message("fk_rentals_1");
    expect("on the server", stored(), "rentals_tent_id_fkey FOREIGN KEY (tent_id) REFERENCES tents(id)");

    app.wait_for_no_messages();
    fill(app, 500., "tent_id");
    app.click("Save (1)");
    app.wait_for("fk_rentals_1");
    assert_eq!(
        stored(),
        "fk_rentals_1 FOREIGN KEY (tent_id) REFERENCES tents(id) ON DELETE CASCADE; \
         rentals_tent_id_fkey FOREIGN KEY (tent_id) REFERENCES tents(id)"
    );
}

/// Copies a table to another database, with one column under another name and one left out.
fn transfer(folder: &Path) {
    let (server, mut app) = open(folder, RENTALS);
    let app = &mut app;
    app.wait_for("tents");
    server.ask("CREATE DATABASE annex");
    app.wait_for_no_messages();
    app.click("Transfer");
    let from = app.wait_for("From");
    app.click_at(point(px(660.), from.y - px(28.)));
    app.press("down");
    app.press("enter");
    for (x, value) in [(648., "annex"), (784., "public")] {
        app.click_at(point(px(x), from.y));
        app.press("main-a");
        app.type_text(value);
    }
    app.click("Choose Tables\u{2026}");
    let table = app.wait_for_at("rentals", |at| at.x > px(TREE) && at.x < px(TABLES) && at.y > from.y);
    app.click_at(table);
    app.click("Map Columns\u{2026}");
    app.wait_for("Target column");
    for (column, name) in [("days", Some("length_days")), ("tent_id", None)] {
        let row = app.wait_for_at(column, |at| at.x > px(TREE) && at.y > from.y);
        app.click_at(point(px(760.), row.y));
        app.press("main-a");
        match name {
            Some(name) => app.type_text(name),
            None => app.press("backspace"),
        }
    }
    app.click("Run Transfer");
    app.wait_for("Copied 2 rows in 1 table.");
    let copied = "SELECT string_agg(r::text, ' ' ORDER BY nr) FROM rentals r";
    assert_eq!(server.ask_in("annex", copied), "(501,77) (502,14)");
    let columns = "SELECT string_agg(attname, ' ' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'rentals'::regclass AND attnum > 0";
    assert_eq!(server.ask_in("annex", columns), "nr length_days");
}
