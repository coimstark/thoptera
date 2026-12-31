//! Files that go in and out: exports, imports, scripts and backups.
use std::path::Path;

use gpui_kit::{Role, point, px};
use thoptera_desktop::features::tools::{OpenTool, ToolKind};

use crate::Scenario;
use crate::rentals::TREE;
use crate::screen::{Screen, expect};
use crate::shop::Shop;

const IMPORT: &str = "CSV, JSON, XLSX import; CSV export";
const BACKUP: &str = "Backup, restore, schedules";

pub const SCENARIOS: &[Scenario] = &[
    Scenario { name: "files::a_table_goes_out_and_comes_back", feature: IMPORT, run: csv },
    Scenario { name: "files::formats_go_out_and_come_back", feature: IMPORT, run: formats },
    Scenario { name: "files::parquet_goes_out_and_comes_back", feature: "Parquet and local DuckDB", run: parquet },
    Scenario { name: "files::a_file_that_does_not_fit_changes_nothing", feature: IMPORT, run: refused },
    Scenario { name: "files::a_script_is_run_after_a_question", feature: IMPORT, run: script },
    Scenario { name: "files::a_backup_brings_the_rows_back", feature: BACKUP, run: backup },
    Scenario { name: "files::the_model_is_written_down", feature: "ER diagram, docs export", run: docs },
];

/// Values that a file can damage: nothing and an empty text, separators, quotes, line ends,
/// zeros in front, and a number that is too long for a floating point number.
const LABELS: &str = "CREATE TABLE labels (id INTEGER PRIMARY KEY, code TEXT, note TEXT, serial BIGINT);
INSERT INTO labels VALUES (1, '007', 'a, b', 9007199254740993), (2, '', 'say \"hi\"', NULL),
(3, NULL, 'two' || char(10) || 'lines', -1), (4, 'ÅÉ ☂', ' spaces ', 0);";
const ROWS: &str = "SELECT id, coalesce(code, 'NULL'), note, coalesce(serial, 'NULL') FROM ";

/// Transfer, with the one table that its buttons work on.
fn transfer(app: &mut Screen, table: &str) {
    into_the_shop(app);
    name_table(app, table);
}

/// Transfer, with the shop as its target too.
fn into_the_shop(app: &mut Screen) {
    app.click("Transfer");
    let from = app.wait_for("From");
    app.click_at(point(px(660.), from.y - px(28.)));
    app.press("down");
    app.press("enter");
}

fn name_table(app: &mut Screen, table: &str) {
    let button = app.wait_for("Choose Tables…");
    app.click_at(point(px(TREE + 120.), button.y));
    app.replace_text(table);
}

fn csv(folder: &Path) {
    let shop = Shop::new(folder);
    shop.change(LABELS);
    let mut app = shop.open();
    let app = &mut app;
    transfer(app, "labels");
    app.answer_dialog(None);
    app.click("Export Source Table to CSV…");
    app.settle();
    expect("a closed dialog", folder.join("labels.csv").exists(), false);
    for file in ["labels.csv", "labels 2.csv"] {
        app.answer_dialog(Some(folder));
        app.click("Export Source Table to CSV…");
        app.wait_for_part(file); // The second export leaves the first file alone.
    }
    let file = std::fs::read_to_string(folder.join("labels.csv")).expect("the export");
    let expected = "\u{feff}\"id\",\"code\",\"note\",\"serial\"
\"1\",\"007\",\"a, b\",\"9007199254740993\"
\"2\",\"\",\"say \"\"hi\"\"\",\\N
\"3\",\\N,\"two\nlines\",\"-1\"
\"4\",\"ÅÉ ☂\",\" spaces \",\"0\"";
    expect("the file", file.replace("\r\n", "\n"), expected);

    name_table(app, "labels_again");
    app.answer_dialog(Some(&folder.join("labels.csv")));
    app.click("Import CSV / JSON / XLSX into Target…");
    app.wait_for("Review Import");
    app.click("Import");
    app.wait_for("Imported 4 rows.");
    expect("the rows", shop.ask(&format!("{ROWS} labels_again")), shop.ask(&format!("{ROWS} labels")));
}

/// Chooses from one of the lists of a tool, which says what is chosen now.
fn pick(app: &mut Screen, list: &str, now: &str, item: &str) {
    app.click_control(Role::Button, &format!("{list}: {now}"));
    app.choose(item);
}

fn opened(shop: &Shop) -> Screen {
    shop.change(LABELS);
    let mut app = shop.open();
    app.double_click("labels");
    app.wait_for("9007199254740993");
    app
}

fn export_to(app: &mut Screen, file: &Path) {
    app.answer_dialog(Some(file));
    app.click("Export…");
    app.wait_for("4 rows were exported.");
    expect("the file", file.exists(), true);
}

fn import_from(app: &mut Screen, file: &Path, table: &str) {
    app.run(OpenTool(ToolKind::Import));
    app.fill("Into table", table);
    app.answer_dialog(Some(file));
    app.click("Choose File…");
}

fn formats(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = opened(&shop);
    let app = &mut app;
    let all = shop.ask(&format!("{ROWS} labels"));
    app.run(OpenTool(ToolKind::Export));
    app.wait_for("All rows of labels");
    let mut now = "CSV";
    for (format, extension) in [("JSON Lines", "jsonl"), ("Excel (.xlsx)", "xlsx"), ("TSV", "tsv")] {
        pick(app, "Format", now, format);
        now = format;
        if format == "TSV" {
            app.fill("NULL as", "\\N");
        }
        let file = folder.join(format!("labels.{extension}"));
        export_to(app, &file);
        let table = format!("from_{extension}");
        import_from(app, &file, &table);
        app.wait_for_part("is a new table");
        if format == "TSV" {
            app.click_control(Role::Switch, "Empty is NULL");
            app.click("Read Again");
            app.wait_for_part("is a new table");
        }
        app.click_control(Role::Button, "Import");
        app.wait_for("4 of 4 rows were imported.");
        let back = shop.ask(&format!("{ROWS} {table}"));
        // A workbook has no empty text beside an empty cell.
        let expected = if extension == "xlsx" { all.replace("2||say", "2|NULL|say") } else { all.clone() };
        expect(format, back, expected);
        app.press("main-w");
        app.wait_for("4 rows were exported.");
    }

    // The same rows once more are refused, left out, or replace what is there.
    let file = folder.join("labels.tsv");
    import_from(app, &file, "labels");
    app.wait_for_part("Into the table labels.");
    app.click_control(Role::Button, "Import");
    app.wait_for_part("UNIQUE");
    pick(app, "Same key", "Stop at a row that is there", "Leave out rows that are there");
    app.click_control(Role::Button, "Import");
    app.wait_for_part("rows were imported.");
    expect("the rows", shop.ask("SELECT count(*) FROM labels"), "4");

    // From a spreadsheet, over the clipboard.
    app.press("main-w");
    app.run(OpenTool(ToolKind::Import));
    app.fill("Into table", "pasted");
    app.put_on_clipboard("name\tprice\nTarp\t60.50\nStove\t46\n");
    app.click("From Clipboard");
    app.wait_for_part("is a new table");
    app.click_control(Role::Button, "Import");
    app.wait_for("2 of 2 rows were imported.");
    expect("the pasted rows", shop.ask("SELECT sum(price) FROM pasted"), "106.5");
}

/// DuckDB is fetched when it is needed for the first time, and not before somebody agrees.
fn parquet(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = opened(&shop);
    let app = &mut app;
    app.run(OpenTool(ToolKind::Export));
    pick(app, "Format", "CSV", "Parquet");
    app.click("Install DuckDB");
    app.until("DuckDB", |app| (!app.sees("Install DuckDB") && !app.sees("Cancel")).then_some(()));
    let file = folder.join("labels.parquet");
    export_to(app, &file);
    import_from(app, &file, "from_parquet");
    app.wait_for_part("is a new table");
    app.click_control(Role::Button, "Import");
    app.wait_for("4 of 4 rows were imported.");
    let back = shop.ask(&format!("{ROWS} from_parquet"));
    expect("the rows", back, shop.ask(&format!("{ROWS} labels")));
}

fn refused(folder: &Path) {
    let shop = Shop::new(folder);
    shop.change(LABELS);
    let mut app = shop.open();
    let app = &mut app;
    transfer(app, "labels");
    let before = shop.ask(&format!("{ROWS} labels"));
    for (name, text, said) in [
        ("broken.json", "[{\"id\": 9, \"code\": ", "EOF while parsing"),
        ("empty.csv", "", "Import file has no columns"),
        ("again.csv", "id,code\n8,new\n1,there already\n", "UNIQUE"),
    ] {
        let file = folder.join(name);
        std::fs::write(&file, text).expect("write a file");
        app.answer_dialog(Some(&file));
        app.click("Import CSV / JSON / XLSX into Target…");
        if name == "again.csv" {
            app.wait_for("Review Import");
            app.click("Import");
        }
        app.wait_for_part(said);
        expect(name, shop.ask(&format!("{ROWS} labels")), before.as_str());
    }
}

fn script(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.open();
    let app = &mut app;
    into_the_shop(app);
    let file = folder.join("change.sql");
    std::fs::write(&file, "CREATE TABLE notes (t TEXT);\nINSERT INTO notes VALUES ('one; two');\n").expect("write");
    app.answer_dialog(Some(&file));
    app.click("Execute SQL File on Target…");
    app.click("Cancel");
    app.settle();
    let tables = "SELECT count(*) FROM sqlite_master WHERE name = 'notes'";
    expect("after Cancel", shop.ask(tables), "0");
    app.answer_dialog(Some(&file));
    app.click("Execute SQL File on Target…");
    app.wait_for_part("This changes the database.");
    app.click("Continue");
    shop.wait_for(tables, "1");
    shop.wait_for("SELECT t FROM notes", "one; two");
    app.wait_for_no_messages();

    std::fs::write(&file, "INSERT INTO notes VALUES ('three');\nINSERT INTO nowhere VALUES (1);\n").expect("write");
    app.answer_dialog(Some(&file));
    app.click("Execute SQL File on Target…");
    app.click("Continue");
    app.wait_for_part("nowhere");
    app.wait_for_part("Statements that ran before: 1.");
    expect("advice for another app", app.texts().iter().any(|text| text.contains("diagnostics")), false);
    expect("what ran before the mistake", shop.ask("SELECT group_concat(t) FROM notes"), "one; two,three");
}

fn backup(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.open();
    let app = &mut app;
    app.click("Backup");
    app.wait_for("Backup & Restore");
    app.click_control(Role::TextInput, "Backup directory path");
    let kept = folder.join("kept");
    app.replace_text(&kept.to_string_lossy());
    app.click("Backup Now…");
    app.wait_for_message("Backup");
    let file = app.until("the backup", |_| {
        // It has another name until it is complete.
        let mut files = std::fs::read_dir(&kept).ok()?.filter_map(|e| Some(e.ok()?.path()));
        files.find(|path| path.extension().is_some_and(|end| end == "bak"))
    });
    app.wait_for_no_messages();
    shop.change("DELETE FROM order_items; UPDATE products SET name = 'damaged'");
    for (chosen, answer) in [(&file, "Cancel"), (&folder.join("no backup"), "Continue"), (&file, "Continue")] {
        if !chosen.exists() {
            std::fs::write(chosen, "nothing that a database wrote").expect("write");
        }
        app.answer_dialog(Some(chosen));
        app.click("Restore…");
        app.click(answer);
        app.settle();
        let name = "SELECT name FROM products WHERE id = 1";
        if chosen == &file && answer == "Continue" {
            shop.wait_for(name, "Two-person tent");
        } else {
            if answer == "Continue" {
                app.wait_for_message("Restore did not finish");
            }
            expect("the file that was there", shop.ask(name), "damaged");
        }
        app.wait_for_no_messages();
    }
}

fn docs(folder: &Path) {
    let shop = Shop::new(folder);
    let mut app = shop.open();
    app.click("Model");
    app.wait_for_part("4 tables");
    for item in ["Export HTML Documentation…", "Export DBML Schema…", "Export Markdown Docs…", "Export Markdown Docs…"]
    {
        app.answer_dialog(Some(folder));
        app.click("Export");
        app.choose(item);
        app.wait_for_message("Exported");
        app.wait_for_no_messages();
    }
    let written = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    for name in ["main-docs.dbml", "main-docs.md", "main-docs 2.md"] {
        let text = written(name);
        assert!(["customers", "order_items", "weight_g"].iter().all(|part| text.contains(part)), "{name}: {text}");
    }
    // A page keeps its content packed for the script in it.
    assert!(written("main-docs.html").trim_end().ends_with("</html>"), "the page is cut off");
    assert!(written("main-docs.dbml").contains("ref:") || written("main-docs.dbml").contains("Ref"), "no foreign keys");
}
