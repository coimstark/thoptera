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
    app.type_text("select * from ");
    expect("a space opens nothing", app.suggestions(), Vec::<String>::new());
    app.press("ctrl-space");
    app.wait_for_suggestion("customers");
    app.press("enter");
    let sql = app.sql();
    assert!(sql.starts_with("select * from ") && sql.len() > "select * from ".len(), "{sql}");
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
        // A table can need quotes, and a keyword of several words can use one that is there.
        expect("the word", plain.trim_end_matches("()").trim_matches('"'), label.as_str());
        accepted += 1;
    }
    assert!(accepted > 10, "only {accepted} lists opened");
}
