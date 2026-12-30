//! Writing SQL with the help of the suggestions.
use std::path::Path;

use prism_ui::prelude::*;

use crate::screen::{expect, fail};
use crate::shop::Shop;
use crate::{Random, Scenario};

const fn sql(name: &'static str, run: fn(&Path)) -> Scenario {
    Scenario { name, feature: "SQL editor, run, cancel, snippets", run }
}

pub const SCENARIOS: &[Scenario] = &[
    sql("completion::enter_replaces_the_typed_letters", enter_replaces_the_typed_letters),
    sql("completion::tab_accepts_or_indents", tab_accepts_or_indents),
    sql("completion::escape_keeps_what_was_typed", escape_keeps_what_was_typed),
    sql("completion::arrows_and_mouse_choose", arrows_and_mouse_choose),
    sql("completion::undo_brings_back_the_typed_letters", undo_brings_back_the_typed_letters),
    sql("completion::a_word_is_replaced_from_its_middle", a_word_is_replaced_from_its_middle),
    sql("completion::other_scripts_stay_whole", other_scripts_stay_whole),
    sql("completion::fast_typing_loses_nothing", fast_typing_loses_nothing),
    sql("completion::tables_columns_and_aliases_come_from_the_database", names_come_from_the_database),
    sql("completion::names_appear_when_they_arrive", names_appear_when_they_arrive),
    sql("completion::a_new_table_is_known_at_once", a_new_table_is_known_at_once),
    sql("completion::deleting_goes_on_with_the_word", deleting_goes_on_with_the_word),
    sql("completion::nothing_disturbs_text_comments_and_pasting", nothing_disturbs_text_comments_and_pasting),
    sql("completion::a_shortcut_opens_the_list", a_shortcut_opens_the_list),
    sql("completion::a_statement_is_written_and_run", a_statement_is_written_and_run),
    sql("completion::a_first_query_is_written_with_the_guide", a_first_query_is_written_with_the_guide),
    sql("completion::unknown_names_are_found_and_explained", unknown_names_are_found_and_explained),
    sql("completion::a_join_follows_the_foreign_key", a_join_follows_the_foreign_key),
    sql("completion::columns_are_written_out", columns_are_written_out),
    sql("completion::groups_are_counted_with_the_parameters_shown", groups_are_counted),
    sql("completion::a_slip_is_corrected_only_when_asked", a_slip_is_corrected_only_when_asked),
    sql("completion::a_template_is_filled_in_field_by_field", a_template_is_filled_in),
    sql("completion::a_table_brings_its_own_statements", a_table_brings_its_own_statements),
    sql("completion::a_wrong_statement_is_corrected_and_run", a_wrong_statement_is_corrected_and_run),
    sql("completion::whoever_types_everything_is_not_disturbed", whoever_types_everything_is_not_disturbed),
    sql("completion::a_long_script_does_not_slow_the_keys", a_long_script_does_not_slow_the_keys),
    sql("completion::any_accepted_word_replaces_only_itself", any_accepted_word_replaces_only_itself),
];

/// What the owner of the app saw in 0.1.4: `selSELECT frFROM`.
fn enter_replaces_the_typed_letters(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.type_text("sel");
    app.press("enter");
    app.type_text(" * fr");
    app.press("enter");
    expect("two keywords", app.sql(), "SELECT * FROM");
    // The cursor stands behind the word, and Enter without a list is a new line.
    app.press("enter");
    app.type_text("x");
    expect("the cursor", app.sql(), "SELECT * FROM\nx");
}

fn tab_accepts_or_indents(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.type_text("sel");
    app.press("tab");
    expect("accepted", app.sql(), "SELECT");
    app.press("tab");
    app.type_text("1");
    expect("indented", app.sql().split_whitespace().collect::<Vec<_>>(), ["SELECT", "1"]);
}

fn escape_keeps_what_was_typed(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.type_text("sel");
    app.wait_for_suggestion("SELECT");
    app.press("escape");
    expect("the list", app.suggestions(), Vec::<String>::new());
    expect("the text", app.sql(), "sel");
    app.press("enter");
    expect("a new line", app.sql(), "sel\n");
}

fn arrows_and_mouse_choose(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.type_text("de");
    let first = app.chosen_suggestion();
    app.press("down");
    let second = app.chosen_suggestion().expect("a second suggestion");
    assert_ne!(first.as_ref(), Some(&second), "Down chooses another");
    app.press("up");
    expect("Up goes back", app.chosen_suggestion(), first);
    app.press("down");
    app.press("enter");
    expect("the second", app.sql(), second);

    app.replace_text("up");
    let row = app.wait_for_suggestion("UPDATE");
    app.click_at(row.bounds().center());
    app.type_text(" x");
    expect("clicked, and the keyboard is back in the text", app.sql(), "UPDATE x");
}

fn undo_brings_back_the_typed_letters(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.type_text("sel");
    app.press("enter");
    app.press("main-z");
    expect("undone", app.sql(), "sel");
    app.press(if cfg!(target_os = "macos") { "cmd-shift-z" } else { "ctrl-y" });
    expect("done again", app.sql(), "SELECT");
}

fn a_word_is_replaced_from_its_middle(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.type_text("select * from cers where 1 = 1");
    app.press("escape");
    for _ in "ers where 1 = 1".chars() {
        app.press("left");
    }
    app.type_text("ust");
    app.wait_for_suggestion("customers");
    app.press("enter");
    expect("replaced", app.sql(), "select * from customers where 1 = 1");
    app.type_text("!");
    expect("the cursor", app.sql(), "select * from customers! where 1 = 1");
}

fn other_scripts_stay_whole(folder: &Path) {
    let shop = Shop::new(folder);
    shop.change("CREATE TABLE \"Größen\" (\"größe\" TEXT, \"日本\" TEXT)");
    let mut app = shop.query();
    app.type_text("select '🏕 ü', gr");
    app.press("escape");
    app.replace_text("select '🏕 ü' from Grö");
    app.wait_for_suggestion("Größen");
    app.press("enter");
    expect("a name with umlauts", app.sql(), "select '🏕 ü' from \"Größen\"");
    app.type_text(" where 日");
    app.wait_for_suggestion("日本");
    app.press("tab");
    expect("a name in Japanese", app.sql(), "select '🏕 ü' from \"Größen\" where \"日本\"");
}

fn fast_typing_loses_nothing(folder: &Path) {
    let mut app = Shop::new(folder).query();
    let text = "select p.name, count(*) from products p where p.id > 3 and p.name like 'T%' group by p.name";
    app.type_fast(text);
    expect("every letter in its place", app.sql(), text);
    // Accepting without waiting for the list to be drawn.
    app.replace_text("");
    for (letters, key) in [("sel", "enter"), (" * fr", "tab"), (" prod", "enter")] {
        app.type_fast(letters);
        app.press(key);
    }
    expect("three words", app.sql(), "SELECT * FROM products");
}

fn names_come_from_the_database(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.type_text("select * from pro");
    app.wait_for_suggestion("products");
    app.press("enter");
    app.type_text(" p where p.");
    app.wait_for_suggestion("category");
    let columns = app.suggestions();
    expect("only the columns of p", columns.contains(&"SELECT".to_string()), false);
    app.type_text("cat");
    app.press("enter");
    expect("a column by its alias", app.sql(), "select * from products p where p.category");
    app.type_text(" = 'x' and pri");
    app.wait_for_suggestion("price");
    app.press("tab");
    expect("a column alone", app.sql(), "select * from products p where p.category = 'x' and price");

    app.replace_text("select * from main.");
    app.wait_for_suggestion("customers");
    app.type_text("cus");
    app.press("enter");
    expect("a table by its schema", app.sql(), "select * from main.customers");
}

/// The list is open before the database has answered, and is completed without another key.
fn names_appear_when_they_arrive(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.type_fast("select * from order_items i where i.qu");
    app.wait_for_suggestion("quantity");
    app.press("enter");
    expect("a column that came late", app.sql(), "select * from order_items i where i.quantity");
}

fn a_new_table_is_known_at_once(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.query();
    app.type_text("create table rentals (nr integer, days integer);");
    app.press("main-enter");
    app.click("Execute SQL");
    app.wait_until_gone("Execute SQL");
    shop.wait_for("select count(*) from sqlite_master where name = 'rentals'", "1");
    app.replace_text("select * from ren");
    app.wait_for_suggestion("rentals");
    app.press("enter");
    app.type_text(" where da");
    app.wait_for_suggestion("days");
}

fn deleting_goes_on_with_the_word(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.type_text("selx");
    app.press("backspace");
    app.type_text("e");
    app.wait_for_suggestion("SELECT");
    app.press("backspace");
    app.wait_for_suggestion("SELECT");
    app.press("enter");
    expect("one word", app.sql(), "SELECT");
}

fn nothing_disturbs_text_comments_and_pasting(folder: &Path) {
    let mut app = Shop::new(folder).query();
    for text in ["select 'sel", "-- sel", "/* fro"] {
        app.replace_text(text);
        expect(text, app.suggestions(), Vec::<String>::new());
    }
    app.replace_text("");
    app.put_on_clipboard("sel");
    app.press("main-v");
    expect("pasted text is complete", app.suggestions(), Vec::<String>::new());
    app.press("enter");
    expect("a new line", app.sql(), "sel\n");
}

fn a_shortcut_opens_the_list(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.type_text("select ");
    expect("a space before a value opens nothing", app.suggestions(), Vec::<String>::new());
    app.press("ctrl-space");
    app.until("a list", |app| app.chosen_suggestion());
    app.press("enter");
    let sql = app.sql();
    assert!(sql.starts_with("select ") && sql.len() > "select ".len(), "a list that was asked for takes Enter: {sql}");

    // Where only a name can follow, the list comes by itself, and Enter is still a new line.
    app.replace_text("select * from ");
    app.wait_for_suggestion("customers");
    app.press("enter");
    expect("a new line", app.sql(), "select * from \n");
    expect("the list", app.suggestions(), Vec::<String>::new());
    app.type_text("cust");
    app.wait_for_suggestion("customers");
    app.press("enter");
    expect("a typed word is completed", app.sql(), "select * from \ncustomers");
    app.replace_text("select * from ");
    app.wait_for_suggestion("customers");
    app.press("down");
    app.press("up");
    app.press("enter");
    let sql = app.sql();
    assert!(sql.starts_with("select * from ") && !sql.ends_with('\n'), "a chosen name is accepted: {sql}");
}

/// Somebody who has never written SQL: every step is on the screen before it is needed.
fn a_first_query_is_written_with_the_guide(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.wait_for_part("Write SELECT to read rows");
    app.type_text("sel");
    app.wait_for_suggestion("SELECT");
    app.press("tab");
    app.type_text(" * ");
    app.wait_for_part("Next: FROM");
    app.type_text("fr");
    app.press("tab");
    app.type_text(" ");
    app.wait_for_part("Next: the name of a table or view");
    app.wait_for_suggestion("customers");
    app.wait_for_suggestion("products");
    choose(&mut app, "products");
    app.type_text(" ");
    app.wait_for_part("Next: WHERE");
    expect("the statement", app.sql(), "SELECT * FROM products ");
    app.press("main-enter");
    app.wait_for_part("Result (");
}

/// Goes down the list to `label` and accepts it.
#[track_caller]
fn choose(app: &mut crate::screen::Screen, label: &str) {
    app.wait_for_suggestion(label);
    for _ in 0..60 {
        if app.chosen_suggestion().as_deref() == Some(label) {
            // Not Enter: in a list that came by itself that is still a new line.
            app.press("tab");
            app.settle();
            return;
        }
        app.press("down");
    }
    fail("choosing with the arrow keys", label, &format!("{:?}", app.suggestions()));
}

fn unknown_names_are_found_and_explained(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.type_text("select * from orders where ");
    app.wait_for_suggestion("status");
    let names = app.suggestions();
    for column in ["id", "customer_id", "ordered", "status"] {
        assert!(names.iter().any(|name| name == column), "{column} among {names:?}");
    }
    while app.chosen_suggestion().as_deref() != Some("customer_id") {
        app.press("down");
    }
    app.press("enter");
    app.type_text(" = 1 and sta");
    app.wait_for_suggestion("status");
    app.press("tab");
    expect("two columns", app.sql(), "select * from orders where customer_id = 1 and status");
}

fn a_join_follows_the_foreign_key(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.query();
    app.type_text("select c.name, o.status from customers c join ");
    // The database knows it from the other table's side.
    app.wait_for_suggestion("orders ON orders.customer_id = c.id");
    app.type_text("ord");
    app.wait_for_suggestion("orders");
    expect("the table with a key comes first", app.chosen_suggestion().as_deref(), Some("orders"));
    app.press("enter");
    app.type_text(" o on ");
    app.wait_for_suggestion("o.customer_id = c.id");
    expect("the key comes first", app.chosen_suggestion().as_deref(), Some("o.customer_id = c.id"));
    app.press("tab");
    let sql = "select c.name, o.status from customers c join orders o on o.customer_id = c.id";
    expect("the statement", app.sql(), sql);
    app.press("main-enter");
    let rows = shop.ask("select count(*) from orders");
    app.wait_for_part(&format!("Result ({rows})"));
}

/// The lists of columns that nobody likes to type: for `*`, for GROUP BY and for INSERT.
fn columns_are_written_out(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.query();
    app.type_text("select o.*");
    app.press("ctrl-space");
    app.settle();
    expect("without a table there is nothing to write", app.sql(), "select o.*");
    app.press("escape");
    app.replace_text("select * from orders o where id = 1");
    for _ in 0..27 {
        app.press("left");
    }
    app.press("ctrl-space");
    choose(&mut app, "columns instead of *");
    expect("the columns", app.sql(), "select id, customer_id, ordered, status from orders o where id = 1");
    app.press("main-enter");
    app.wait_for_part("Result (1)");

    app.replace_text("select status, customer_id, count(*) from orders group by ");
    choose(&mut app, "status, customer_id");
    expect("the group", app.sql(), "select status, customer_id, count(*) from orders group by status, customer_id");
    app.press("main-enter");
    let groups = shop.ask("select count(*) from (select distinct status, customer_id from orders)");
    app.wait_for_part(&format!("Result ({groups})"));

    app.replace_text("insert into customers ");
    app.type_text("(");
    // Only columns can stand here, so the list comes by itself.
    choose(&mut app, "all columns");
    app.press("end");
    app.type_text(" values ('Fern House', 'Oslo', '2026-01-02')");
    let sql = "insert into customers (name, city, joined) values ('Fern House', 'Oslo', '2026-01-02')";
    expect("the statement", app.sql(), sql);
    app.press("main-enter");
    shop.wait_for("select name, city from customers where id = 9", "Fern House,Oslo");

    // One side of a join has more columns, and here only what both have can stand.
    app.replace_text("select count(*) from orders join customers using ");
    app.type_text("(");
    app.wait_for_suggestion("id");
    expect("what both have", app.suggestions(), vec!["id".to_owned()]);
}

fn groups_are_counted(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.type_text("select category, round(avg(price), ");
    app.wait_for_part("Rounds a number");
    app.wait_for_part("decimals");
    app.type_text("2) as average from products group ");
    app.type_text("by ");
    app.wait_for_suggestion("category");
    app.type_text("cat");
    app.press("tab");
    app.type_text(" order by ave");
    app.wait_for_suggestion("average");
    app.press("tab");
    let sql = "select category, round(avg(price), 2) as average from products group by category order by average";
    expect("the statement", app.sql(), sql);
    app.press("main-enter");
    app.wait_for_part("Result (");
}

fn a_slip_is_corrected_only_when_asked(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.type_text("selcet");
    app.wait_for_suggestion("SELECT");
    app.press("enter");
    expect("Enter corrects nothing", app.sql(), "selcet\n");
    app.replace_text("selcet");
    app.wait_for_suggestion("SELECT");
    app.press("tab");
    app.type_text(" * from prodcuts");
    app.wait_for_suggestion("products");
    app.press("tab");
    expect("Tab does", app.sql(), "SELECT * from products");
}

fn a_template_is_filled_in(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.query();
    app.type_text("upd");
    choose(&mut app, "UPDATE some rows");
    expect("the template", app.sql(), "UPDATE table\nSET column = value\nWHERE condition;");
    app.wait_for_part("Field 1 of 4");
    app.press("main-z");
    expect("one step back", app.sql(), "upd");
    app.press("escape");
    app.replace_text("upd");
    choose(&mut app, "UPDATE some rows");
    // The names of the database are there in a field, too.
    app.type_text("prod");
    app.wait_for_suggestion("products");
    app.press("tab");
    expect("a table", app.sql(), "UPDATE products\nSET column = value\nWHERE condition;");
    app.press("tab");
    app.wait_for_part("Field 2 of 4");
    app.type_text("price");
    app.press("tab");
    app.type_text("300");
    app.press("tab");
    app.type_text("id = 2");
    app.press("shift-tab");
    app.wait_for_part("Field 3 of 4");
    app.type_text("290");
    app.press("tab");
    app.press("tab");
    expect("filled in", app.sql(), "UPDATE products\nSET price = 290\nWHERE id = 2;");
    app.type_text(" -- done");
    assert!(app.sql().ends_with("id = 2; -- done"), "Tab ends behind the template");
    app.press("tab");
    assert!(app.sql().trim_end().ends_with("-- done"), "and indents again");
    app.press("up"); // What runs is the statement at the cursor.
    app.press("main-enter");
    shop.wait_for("select price from products where id in (1, 2) order by id", "289;290");
}

fn a_table_brings_its_own_statements(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.query();
    app.type_text("custo");
    app.wait_for_suggestion("customers: delete a row");
    choose(&mut app, "customers: insert a row");
    expect("its columns", app.sql(), "INSERT INTO customers (name, city, joined)\nVALUES (name, city, joined);");
    for value in ["'Fern House'", "'Oslo'", "'2026-01-02'"] {
        app.type_text(value);
        app.press("tab");
    }
    let values = "VALUES ('Fern House', 'Oslo', '2026-01-02');";
    expect("filled in", app.sql().lines().last(), Some(values));
    app.press("main-enter");
    shop.wait_for("select name, city from customers where id = 9", "Fern House,Oslo");
}

fn a_wrong_statement_is_corrected_and_run(folder: &Path) {
    let mut app = Shop::new(folder).query();
    app.type_text("select nme from products where price > 200");
    app.press("main-enter");
    app.wait_for_part("nme");
    app.wait_for_part("no such column");
    app.press("main-a");
    app.type_text("select na");
    app.press("escape");
    app.replace_text("select  from products where price > 200");
    for _ in " from products where price > 200".chars() {
        app.press("left");
    }
    app.type_text("na");
    app.wait_for_suggestion("name");
    app.press("tab");
    expect("corrected", app.sql(), "select name from products where price > 200");
    app.press("main-enter");
    app.wait_for_part("Result (");
    app.wait_for_at("Two-person tent", |at| at.y > px(600.));
}

/// Fast, over several lines, with short aliases, and with keys that a list could take away.
fn whoever_types_everything_is_not_disturbed(folder: &Path) {
    let mut app = Shop::new(folder).query();
    let text = "select b.id, s.total from \norders b join \n(select order_id, sum(quantity) as total from order_items i \n\
                group by order_id) s on \ns.order_id = b.id\nwhere \nb.id > 3 and exists (select 1 from customers c where \
                c.id = b.customer_id)\norder by \nb.id;";
    for fast in [true, false] {
        app.replace_text("");
        if fast {
            app.type_fast(text)
        } else {
            app.type_text(text)
        }
        // The editor indents a new line like the one before, which begins at the margin here.
        expect("every key in its place", app.sql(), text);
        app.press("escape");
    }
    app.press("main-enter");
    app.wait_for_part("Result (");
    // Dismissed is dismissed, until something else is typed.
    app.replace_text("select * from ");
    app.wait_for_suggestion("orders");
    app.press("escape");
    app.settle();
    expect("closed", app.suggestions(), Vec::<String>::new());
    app.press("tab");
    expect("Tab indents", app.sql().trim_end(), "select * from");
}

fn a_long_script_does_not_slow_the_keys(folder: &Path) {
    let mut app = Shop::new(folder).query();
    let script: String = (0..6000).map(|n| format!("select name, price from products where id = {n};\n")).collect();
    app.put_on_clipboard(&script);
    app.press("main-v");
    let start = std::time::Instant::now();
    let keys = "select * from products p where p.pr";
    app.type_text(keys);
    let each = start.elapsed() / keys.len() as u32;
    crate::screen::measure("a key in a long script, ms", each.as_secs_f64() * 1000.);
    app.wait_for_suggestion("price");
    app.press("enter");
    assert!(app.sql().ends_with("where p.price"));
    // About 30 ms when nothing else runs, unoptimized and drawn. The limit leaves room for a busy
    // computer, and is far below what a list or a guide that reads the whole text again would take.
    assert!(each.as_millis() < 250, "{each:?} for each key in a text of {} KB", script.len() / 1024);
}

fn a_statement_is_written_and_run(folder: &Path) {
    let mut app = Shop::new(folder).query();
    for (letters, suggestion) in
        [("sel", "SELECT"), (" name fr", "FROM"), (" produ", "products"), (" whe", "WHERE"), (" pri", "price")]
    {
        app.type_text(letters);
        app.wait_for_suggestion(suggestion);
        app.press("tab");
    }
    app.type_text(" > 200");
    expect("the statement", app.sql(), "SELECT name FROM products WHERE price > 200");
    app.press("main-enter");
    app.wait_for_part("Result (");
    app.wait_for_at("Two-person tent", |at| at.y > px(600.));
}

/// Whatever stands around it: an accepted word takes the place of the letters before the cursor.
fn any_accepted_word_replaces_only_itself(folder: &Path) {
    let mut app = Shop::new(folder).query();
    let mut random = Random::seeded();
    let before =
        ["", "select * from products where ", "(", "select 1;\n", "'🏕' ", "select id, ", "update products set "];
    let letters = ["s", "se", "fr", "wh", "pr", "cat", "na", "or", "gro", "le", "co", "in", "ord", "cus"];
    let after = ["", " x", ")", "\nselect 2", ", id", ";"];
    let mut accepted = 0;
    for _ in 0..25 {
        let (before, letters, after) = (random.pick(&before), random.pick(&letters), random.pick(&after));
        // Pasted, so that no bracket or quote gets a partner.
        app.replace_text("");
        app.put_on_clipboard(&format!("{before}{after}"));
        app.press("main-v");
        for _ in after.chars() {
            app.press("left");
        }
        app.type_text(letters);
        for _ in 0..random.below(4) {
            app.press("down");
        }
        let Some(label) = app.chosen_suggestion() else { continue };
        app.press(if random.below(2) == 0 { "enter" } else { "tab" });
        // The label of a function without parameters lacks its parentheses.
        let text = app.sql();
        let plain = text.strip_prefix(before).and_then(|rest| rest.strip_suffix(after));
        let plain = plain.unwrap_or_else(|| fail("the text around", &format!("{before}{label}{after}"), &text));
        // A template is longer than its label. Everything around it is still there.
        if label.contains(' ') && plain.contains('\n') {
            continue;
        }
        // A table can need quotes, and a keyword of several words can use one that is there.
        expect("the word", plain.trim_end_matches("()").trim_matches('"'), label.as_str());
        accepted += 1;
    }
    assert!(accepted > 10, "only {accepted} lists opened");
}
