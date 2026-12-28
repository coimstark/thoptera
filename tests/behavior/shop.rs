//! An outdoor shop in a SQLite file, and how one works with it.
use std::path::Path;
use std::time::{Duration, Instant};

use gpui_kit::Role;
use gpui_kit::test::ElementSnapshot;
use prism_ui::prelude::ColorMode;
use thoptera_desktop::tasks::DbRuntime;
use thoptera_desktop::workspace::ThopteraWorkspace;

use crate::screen::{Screen, fail, note};

const SCHEMA: &str = include_str!("../visual/shop.sql");

pub struct Shop {
    pub file: String,
    runtime: DbRuntime,
}

impl Shop {
    pub fn new(folder: &Path) -> Self {
        let shop = Self::empty(folder);
        shop.change(SCHEMA);
        shop
    }

    /// A file without tables.
    pub fn empty(folder: &Path) -> Self {
        let file = folder.join("outdoor-shop.db").to_string_lossy().into_owned();
        Self { file, runtime: DbRuntime::new().expect("runtime") }
    }

    /// Changes the file without the app.
    pub fn change(&self, sql: &str) {
        self.runtime.block_on(async {
            let shop =
                dbx_drivers::db::sqlite::connect_path_create_if_missing(&self.file).await.expect("open the file");
            dbx_drivers::db::sqlite::execute_query(&shop, sql).await.expect("change the file");
        });
    }

    /// Asks the file without the app. Values are separated by commas, rows by semicolons.
    pub fn ask(&self, sql: &str) -> String {
        self.runtime.block_on(async {
            let shop =
                dbx_drivers::db::sqlite::connect_path_create_if_missing(&self.file).await.expect("open the file");
            let found = dbx_drivers::db::sqlite::execute_query(&shop, sql).await.expect("ask the file");
            let text = |value: &serde_json::Value| value.as_str().map_or_else(|| value.to_string(), str::to_owned);
            let rows = found.rows.iter().map(|row| row.iter().map(text).collect::<Vec<_>>().join(","));
            rows.collect::<Vec<_>>().join(";")
        })
    }

    /// The app writes on its own threads.
    #[track_caller]
    pub fn wait_for(&self, sql: &str, answer: &str) {
        let end = Instant::now() + Duration::from_secs(10);
        while self.ask(sql) != answer {
            if Instant::now() > end {
                fail(sql, answer, &self.ask(sql));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The app with the products on the screen.
    pub fn open(&self) -> Screen {
        note("open the shop");
        let file = self.file.clone();
        let mut app = Screen::show(ColorMode::Light, move |window, cx| {
            ThopteraWorkspace::open_sqlite_path(file, Some("products".into()), window, cx)
        });
        app.wait_for("Two-person tent");
        app
    }

    /// A new, empty query.
    pub fn query(&self) -> Screen {
        let mut app = self.open();
        app.press("main-n");
        app.press("main-a"); // It starts with an example.
        app.press("backspace");
        app
    }
}

/// The SQL editor, as a screen reader finds it.
impl Screen {
    pub fn sql(&mut self) -> String {
        let editor = self.until("the SQL editor", |screen| {
            screen.elements().into_iter().find(|e| e.role() == Some(Role::MultilineTextInput) && e.visible())
        });
        editor.value().unwrap_or_default().to_string()
    }

    fn suggested(&mut self) -> Vec<ElementSnapshot> {
        self.elements().into_iter().filter(|e| e.role() == Some(Role::MenuItem)).collect()
    }

    pub fn suggestions(&mut self) -> Vec<String> {
        self.settle();
        self.suggested().iter().filter_map(|e| e.label().map(str::to_owned)).collect()
    }

    /// The suggestion that Enter would take.
    pub fn chosen_suggestion(&mut self) -> Option<String> {
        self.settle();
        self.suggested().iter().find(|e| e.selected() == Some(true)).and_then(|e| e.label().map(str::to_owned))
    }

    /// What the database knows arrives while the list is open.
    #[track_caller]
    pub fn wait_for_suggestion(&mut self, label: &str) -> ElementSnapshot {
        self.until(&format!("the suggestion {label:?}"), |screen| {
            screen.suggested().into_iter().find(|e| e.label() == Some(label) && e.visible())
        })
    }
}
