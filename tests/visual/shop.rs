//! The app itself, with its own icons, on a real SQLite file with invented rows.
//!
//! The other captures show prepared screens and load only PRISM's icons. These open the file
//! through the engine. They are the pictures of the README: copy them from
//! `target/prism-visual/shop` to `docs/images`.
use std::path::Path;

use prism_ui::prelude::*;
use thoptera_desktop::commands::OpenAbout;
use thoptera_desktop::workspace::ThopteraWorkspace;

use crate::screen::Screen;

const SCHEMA: &str = include_str!("shop.sql");
const QUERY: &str = "select p.category, count(*) as lines, round(sum(i.quantity * p.price), 2) as total \
    from order_items i join products p on p.id = i.product_id group by p.category order by total desc";

pub fn capture(folder: &Path) {
    let database = folder.join("outdoor-shop.db");
    let runtime = thoptera_desktop::tasks::DbRuntime::new().expect("runtime");
    runtime.block_on(async {
        let shop = dbx_drivers::db::sqlite::connect_path_create_if_missing(&database.to_string_lossy()).await;
        dbx_drivers::db::sqlite::execute_query(&shop.expect("create the file"), SCHEMA).await.expect("fill the file");
    });

    for (mode, mode_name) in [(ColorMode::Light, "light"), (ColorMode::Dark, "dark")] {
        let mut table = {
            let file = database.to_string_lossy().into_owned();
            Screen::show(mode, move |window, cx| {
                ThopteraWorkspace::open_sqlite_path(file, Some("products".into()), window, cx)
            })
        };
        let save = |app: &mut Screen, name: &str| {
            let file = Path::new("target/prism-visual/shop").join(format!("{name}-{mode_name}.png"));
            assert!(app.save(&file), "offscreen rendering");
        };
        table.wait_for("Two-person tent");
        save(&mut table, "table");

        table.run(OpenAbout);
        table.wait_for("Database engine: DBX 0.6.85");
        save(&mut table, "about");
        table.click("Close");
        table.wait_until_gone("Database engine: DBX 0.6.85");

        table.click("Model");
        table.wait_for("4 tables · 1 view · 3 relationships");
        save(&mut table, "model");

        table.click("New Query");
        table.press("main-a"); // A new query starts with an example.
        table.type_text(QUERY);
        table.press("escape"); // Closes the suggestions.
        table.click("Format");
        table.click("Run");
        table.wait_for("Result (7)");
        save(&mut table, "query");
    }
}
