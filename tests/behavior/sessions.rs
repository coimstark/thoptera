//! Work in an order that nobody planned. A model says what the app and both databases must hold after
//! every step, and the app is compared with it.
//!
//! When a session breaks a promise, it is run again with fewer and fewer steps, and the report names the
//! shortest that still fails. `THOPTERA_STEPS="new0 write3 run0"` repeats exactly these steps, and
//! `THOPTERA_SESSION_STEPS=300` makes the sessions longer.
use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use dbx_core::models::connection::DatabaseType;
use gpui_kit::{MouseButton, Pixels, Point, point};
use prism_ui::prelude::*;
use thoptera_desktop::app::default_connection_config;

use crate::queries::below;
use crate::rentals::{TREE, save_as};
use crate::screen::{Screen, expect, fail, measure, measure_memory, note};
use crate::shop::Shop;
use crate::{Random, Scenario};

const fn scenario(name: &'static str, run: fn(&Path)) -> Scenario {
    Scenario { name, feature: "Workspace: tabs, panes, keys, settings", run }
}

pub const SCENARIOS: &[Scenario] = &[
    scenario("session::any_order_1", session::<1>),
    scenario("session::any_order_2", session::<2>),
    scenario("session::any_order_3", session::<3>),
    scenario("session::any_order_4", session::<4>),
];

/// What can be done, and how often it is chosen.
const ACTIONS: &[(&str, usize)] = &[
    ("new", 3),
    ("write", 8),
    ("run", 9),
    ("twice", 2),
    ("undo", 3),
    ("redo", 2),
    ("save", 3),
    ("open", 4),
    ("edit", 7),
    ("commit", 3),
    ("discard", 2),
    ("reload", 2),
    ("switch", 8),
    ("close", 3),
    ("restart", 1),
    ("look", 4),
];

type Step = (&'static str, usize);

fn read(steps: &str) -> Vec<Step> {
    let step = |step: &str| {
        let digit = step.find(|c: char| c.is_ascii_digit()).expect("a step ends with a number");
        let action = ACTIONS.iter().find(|(name, _)| *name == &step[..digit]).expect("a known step");
        (action.0, step[digit..].parse().expect("a step ends with a number"))
    };
    steps.split_whitespace().map(step).collect()
}

fn written(steps: &[Step]) -> String {
    steps.iter().map(|(name, n)| format!("{name}{n}")).collect::<Vec<_>>().join(" ")
}

fn session<const BRANCH: u64>(folder: &Path) {
    if let Ok(steps) = std::env::var("THOPTERA_STEPS") {
        return work(folder, &read(&steps));
    }
    let mut random = Random::branch(BRANCH);
    let count = std::env::var("THOPTERA_SESSION_STEPS").map_or(100, |n| n.parse().expect("a number"));
    let choices: Vec<&'static str> =
        ACTIONS.iter().flat_map(|(name, often)| std::iter::repeat_n(*name, *often)).collect();
    let steps: Vec<Step> = (0..count).map(|_| (*random.pick(&choices), random.below(60))).collect();
    let name = format!("session::any_order_{BRANCH}");
    let start = Instant::now();
    let Some((message, done)) = broken(&name, &steps) else { return };
    let (steps, message) = shortest(&name, steps[..done.min(steps.len())].to_vec(), message, start);
    broken(&name, &steps); // Leaves the picture of this one.
    note(format!("THOPTERA_STEPS=\"{}\"", written(&steps)));
    fail(&format!("a promise is broken by these steps: {}", written(&steps)), "all promises kept", &message);
}

/// Runs the steps in a process of their own. The answer is what went wrong, and how many steps were begun.
fn broken(name: &str, steps: &[Step]) -> Option<(String, usize)> {
    let this = std::env::current_exe().expect("this program");
    let mut child = Command::new(this);
    child.args(["--exact", name]).env("THOPTERA_STEPS", written(steps)).stdout(Stdio::null()).stderr(Stdio::null());
    if child.status().expect("start the session").success() {
        return None;
    }
    let report = std::path::PathBuf::from("target/behavior").join(name.replace("::", "-")).join("report.json");
    let report = std::fs::read_to_string(report).expect("the report of the session");
    let report: serde_json::Value = serde_json::from_str(&report).expect("a report");
    let begun = |event: &&serde_json::Value| event.as_str().is_some_and(|event| event.starts_with("step "));
    let begun = report["events"].as_array().into_iter().flatten().filter(begun).count();
    Some((report["message"].as_str().unwrap_or("it ended without a message").to_owned(), begun))
}

/// Leaves out halves, quarters, … single steps as long as the same promise is broken.
fn shortest(name: &str, mut steps: Vec<Step>, mut message: String, start: Instant) -> (Vec<Step>, String) {
    let promise = |message: &str| message.lines().next().unwrap_or_default().to_owned();
    let mut part = steps.len().div_ceil(2);
    while part > 0 {
        let mut from = 0;
        while from < steps.len() {
            if start.elapsed() > Duration::from_secs(80) {
                return (steps, message);
            }
            let mut fewer = steps.clone();
            fewer.drain(from..(from + part).min(steps.len()));
            match broken(name, &fewer) {
                Some((other, _)) if promise(&other) == promise(&message) => (steps, message) = (fewer, other),
                _ => from += part,
            }
        }
        part /= 2;
    }
    (steps, message)
}

const PLACES: [&str; 2] = ["North", "South"];
const ROWS: usize = 5;

/// What a query does.
#[derive(Clone, Debug, PartialEq)]
enum Statement {
    Sample,
    /// Its answer is one text that no other answer has.
    Read {
        row: usize,
        mark: usize,
    },
    Change {
        row: usize,
        value: String,
    },
}

impl Statement {
    fn sql(&self) -> Option<String> {
        match self {
            Self::Sample => None,
            Self::Read { row, mark } => Some(format!("select name || ' ~{mark}' as got from goods where id = {row}")),
            Self::Change { row, value } => Some(format!("update goods set name = '{value}' where id = {row}")),
        }
    }
}

#[derive(Debug)]
struct Query {
    title: String,
    named: bool,
    /// What it held, for undo and redo, and where in it the text is now.
    texts: Vec<Statement>,
    at: usize,
    kept: Option<Statement>,
    answer: Option<String>,
}

impl Query {
    fn text(&self) -> &Statement {
        &self.texts[self.at]
    }

    fn unsaved(&self) -> bool {
        self.kept.as_ref() != Some(self.text())
    }
}

#[derive(Debug)]
struct Table {
    loaded: Vec<String>,
    staged: BTreeMap<usize, String>,
}

#[derive(Debug)]
enum Work {
    Query(Query),
    Table(Table),
}

#[derive(Debug)]
struct Tab {
    place: usize,
    work: Work,
}

impl Tab {
    fn title(&self) -> String {
        match &self.work {
            Work::Query(query) => query.title.clone(),
            Work::Table(_) => format!("goods@main ({})", PLACES[self.place]),
        }
    }

    fn would_lose(&self) -> bool {
        match &self.work {
            Work::Query(query) => query.unsaved(),
            Work::Table(table) => !table.staged.is_empty(),
        }
    }
}

struct World {
    files: [Shop; 2],
    /// What both databases must hold.
    rows: [Vec<String>; 2],
    tabs: Vec<Tab>,
    /// `None` is the Objects tab.
    front: Option<usize>,
    /// Makes every value, mark and name different.
    count: usize,
}

fn tree(at: Point<Pixels>) -> bool {
    at.x < px(TREE)
}

fn strip(at: Point<Pixels>) -> bool {
    at.x > px(TREE) && at.y > px(85.) && at.y < px(112.)
}

fn grid(at: Point<Pixels>) -> bool {
    at.x > px(TREE) && at.y > px(112.) && at.y < px(860.)
}

/// Many hours of work in one window. What it costs is measured, not judged.
pub fn long(folder: &Path) {
    let mut random = Random::branch(9);
    let count = std::env::var("THOPTERA_SESSION_STEPS").map_or(1500, |n| n.parse().expect("a number"));
    let choices: Vec<&'static str> = ACTIONS
        .iter()
        .filter(|(name, _)| *name != "restart") // It would hide what piles up.
        .flat_map(|(name, often)| std::iter::repeat_n(*name, *often))
        .collect();
    work(folder, &(0..count).map(|_| (*random.pick(&choices), random.below(60))).collect::<Vec<_>>());
}

fn work(folder: &Path, steps: &[Step]) {
    let files = PLACES.map(|place| {
        let folder = folder.join(place);
        std::fs::create_dir(&folder).expect("a folder");
        let file = Shop::empty(&folder);
        file.change("create table goods (id integer primary key, name text not null)");
        for row in 1..=ROWS {
            file.change(&format!("insert into goods values ({row}, '{place} {row}')"));
        }
        let mut connection = default_connection_config(DatabaseType::Sqlite, place);
        connection.host.clone_from(&file.file);
        save_as(connection);
        file
    });
    let rows = PLACES.map(|place| (1..=ROWS).map(|row| format!("{place} {row}")).collect());
    let mut world = World { files, rows, tabs: Vec::new(), front: None, count: 0 };
    let mut app = Screen::start();
    world.connect(&mut app);
    world.check(&mut app);
    for (ix, (name, n)) in steps.iter().enumerate() {
        note(format!("step {}: {name}{n}", ix + 1));
        if *name == "restart" {
            // Staged rows are not kept by a restart, and quitting asks about them.
            let table = |tab: &Tab| matches!(tab.work, Work::Table(_)) && tab.would_lose();
            if !world.tabs.iter().any(table) {
                drop(app);
                app = Screen::start();
                world.restarted();
                world.connect(&mut app);
            }
        } else {
            let start = Instant::now();
            world.step(&mut app, name, *n);
            measure(&format!("{name}, ms"), start.elapsed().as_secs_f64() * 1000.);
        }
        world.check(&mut app);
        if steps.len() >= 1000 && ix % (steps.len() / 10) == 0 {
            measure_memory("memory while working");
        }
    }
}

impl World {
    fn connect(&mut self, app: &mut Screen) {
        for place in PLACES {
            let entry = app.still(place, tree);
            app.double_click_at(entry);
            app.wait_for_message(&format!("Connected to {place}"));
        }
        self.front = None;
    }

    /// The text comes back, what was done with it does not.
    fn restarted(&mut self) {
        for tab in &mut self.tabs {
            match &mut tab.work {
                Work::Query(query) => {
                    if query.unsaved() {
                        query.kept = None;
                    }
                    query.texts = vec![query.text().clone()];
                    query.at = 0;
                    query.answer = None;
                }
                Work::Table(table) => table.loaded = self.rows[tab.place].clone(),
            }
        }
    }

    fn next(&mut self) -> usize {
        self.count += 1;
        self.count
    }

    /// The entry of a place, or of its table, in the tree.
    fn entry(&self, app: &mut Screen, place: usize, table: bool) -> Point<Pixels> {
        let place = app.still(PLACES[place], tree);
        if table { app.still("goods", |at| tree(at) && at.y > place.y) } else { place }
    }

    fn front(&mut self) -> Option<&mut Tab> {
        self.front.map(|ix| &mut self.tabs[ix])
    }

    fn step(&mut self, app: &mut Screen, name: &str, n: usize) {
        let fresh = self.next();
        let full = self.tabs.len() >= 5;
        match name {
            "new" if !full => {
                let place = n % 2;
                let entry = self.entry(app, place, false);
                app.click_at(entry);
                app.press("main-n");
                let open: Vec<String> = self.tabs.iter().map(Tab::title).collect();
                let title = (1..).map(|n| format!("Query {n}.sql")).find(|title| !open.contains(title));
                let query = Query {
                    title: title.expect("a free number"),
                    named: false,
                    texts: vec![Statement::Sample],
                    at: 0,
                    kept: Some(Statement::Sample),
                    answer: None,
                };
                self.tabs.push(Tab { place, work: Work::Query(query) });
                self.front = Some(self.tabs.len() - 1);
            }
            "open" => {
                let place = n % 2;
                let there = |tab: &Tab| tab.place == place && matches!(tab.work, Work::Table(_));
                let there = self.tabs.iter().position(there);
                if there.is_none() && full {
                    return;
                }
                let entry = self.entry(app, place, true);
                app.double_click_at(entry);
                self.front = there.or_else(|| {
                    let table = Table { loaded: self.rows[place].clone(), staged: BTreeMap::new() };
                    self.tabs.push(Tab { place, work: Work::Table(table) });
                    Some(self.tabs.len() - 1)
                });
            }
            "switch" if !self.tabs.is_empty() => {
                let ix = n % self.tabs.len();
                self.go_to(app, ix);
            }
            "close" if !self.tabs.is_empty() => {
                let ix = n % self.tabs.len();
                self.go_to(app, ix);
                app.press("main-w");
                if self.tabs[ix].would_lose() {
                    let title = "Discard and Close";
                    app.wait_for(title);
                    if n.is_multiple_of(3) {
                        app.press("escape");
                        app.wait_until_gone(title);
                        return;
                    }
                    app.click(title);
                    app.wait_until_gone(title);
                }
                self.tabs.remove(ix);
                self.front = (!self.tabs.is_empty()).then(|| ix.min(self.tabs.len().saturating_sub(1)));
            }
            "look" => look(app, n),
            _ => {
                let Some(tab) = self.front.map(|ix| &mut self.tabs[ix]) else { return };
                let rows = &mut self.rows[tab.place];
                match &mut tab.work {
                    Work::Query(query) => in_query(app, query, rows, &self.files[tab.place], (name, n), fresh),
                    Work::Table(table) => in_table(app, table, rows, &self.files[tab.place], (name, n), fresh),
                }
            }
        }
    }

    fn go_to(&mut self, app: &mut Screen, ix: usize) {
        let tab = app.still(&self.tabs[ix].title(), strip);
        app.click_at(tab);
        self.front = Some(ix);
    }

    /// The promises.
    #[track_caller]
    fn check(&mut self, app: &mut Screen) {
        let titles: Vec<String> =
            std::iter::once("Objects".to_owned()).chain(self.tabs.iter().map(Tab::title)).collect();
        same(app, "the tabs", &titles, |app| app.texts_at(strip));
        let rows = self.rows.clone();
        for (file, rows) in self.files.iter().zip(&rows) {
            expect("what the database holds", file.ask("select name from goods order by id"), rows.join(";"));
        }
        let Some(tab) = self.front() else { return };
        let title = format!("Thoptera — {} (main)", PLACES[tab.place]);
        same(app, "whose tab is in front", &true, |app| app.sees(&title));
        match &tab.work {
            Work::Query(query) => {
                match query.text().sql() {
                    Some(sql) => same(app, "the text of the query", &sql, Screen::sql),
                    None => same(app, "the text of the query", &true, |app| app.sql().contains("SELECT 1 AS ok")),
                }
                let answer: Vec<String> = query.answer.iter().cloned().collect();
                same(app, "the answer of the query", &answer, |app| {
                    app.texts_at(below).into_iter().filter(|text| text.contains('~')).collect()
                });
            }
            Work::Table(table) => {
                let mut wanted = table.loaded.clone();
                for (row, value) in &table.staged {
                    wanted[*row].clone_from(value);
                }
                let known = |text: &String| PLACES.iter().chain(&["value"]).any(|word| text.starts_with(word));
                same(app, "the rows of the table", &wanted, |app| {
                    app.texts_at(grid).into_iter().filter(known).collect()
                });
                let staged = table.staged.len();
                same(app, "the changes that wait", &(staged > 0), |app| {
                    app.sees(&format!("{staged} staged change(s)")) || (staged == 0 && app.sees("Discard"))
                });
            }
        }
    }
}

/// Waits until the screen shows what the model says.
#[track_caller]
fn same<T: PartialEq + std::fmt::Debug>(
    app: &mut Screen,
    what: &str,
    wanted: &T,
    mut seen: impl FnMut(&mut Screen) -> T,
) {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let now = seen(app);
        if now == *wanted {
            return;
        }
        if Instant::now() > end {
            expect(what, &now, wanted);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Looking around must change nothing.
fn look(app: &mut Screen, n: usize) {
    let middle = point(px(700.), px(400.));
    match n % 5 {
        0 => app.resize(1100., 700.),
        1 => app.resize(1440., 900.),
        2 => app.scroll(middle, -8.),
        3 => {
            app.press_mouse(middle, MouseButton::Right, 1);
            app.settle();
            app.press("escape");
        }
        _ => {
            app.press("main-shift-p");
            app.settle();
            app.press("escape");
            app.settle();
        }
    }
    app.resize(1440., 900.);
}

fn in_query(
    app: &mut Screen,
    query: &mut Query,
    rows: &mut [String],
    file: &Shop,
    (name, n): (&str, usize),
    fresh: usize,
) {
    match name {
        "write" => {
            let row = n % ROWS + 1;
            let statement = if n % 3 == 0 {
                Statement::Change { row, value: format!("value {fresh}") }
            } else {
                Statement::Read { row, mark: fresh }
            };
            app.put_on_clipboard(&statement.sql().expect("a statement"));
            app.press("main-a");
            app.press("main-v");
            query.texts.truncate(query.at + 1);
            query.texts.push(statement);
            query.at += 1;
        }
        "undo" if query.at > 0 => {
            app.press("main-z");
            query.at -= 1;
        }
        "redo" if query.at + 1 < query.texts.len() => {
            app.press("main-shift-z");
            query.at += 1;
        }
        "run" | "twice" => {
            app.press("main-enter");
            if name == "twice" {
                app.press("main-enter");
            }
            query.answer = match query.text() {
                Statement::Sample => None,
                Statement::Read { row, mark } => Some(format!("{} ~{mark}", rows[row - 1])),
                Statement::Change { row, value } => {
                    file.wait_for(&format!("select name from goods where id = {row}"), value);
                    rows[row - 1].clone_from(value);
                    None
                }
            };
            app.until("the statement to end", |app| (!app.sees("Stop")).then_some(()));
        }
        "save" => {
            app.wait_for_no_messages();
            app.press("main-s");
            if !query.named {
                query.title = format!("Kept {fresh}");
                query.named = true;
                app.fill("Name:", &query.title);
                app.press("enter");
                app.wait_until_gone("Save Query");
            }
            app.wait_for_message(&format!("Saved {}", query.title));
            query.kept = Some(query.text().clone());
        }
        _ => {}
    }
}

fn in_table(
    app: &mut Screen,
    table: &mut Table,
    rows: &mut Vec<String>,
    file: &Shop,
    (name, n): (&str, usize),
    fresh: usize,
) {
    match name {
        "edit" | "write" => {
            let row = n % ROWS;
            let old = table.staged.get(&row).unwrap_or(&table.loaded[row]).clone();
            let new = format!("value {fresh}");
            let cell = app.still(&old, grid);
            app.double_click_at(cell);
            app.replace_text(&new);
            if n % 4 == 0 {
                app.press("escape"); // Not that one.
            } else {
                app.press("enter");
                table.staged.insert(row, new);
            }
        }
        "commit" | "save" if !table.staged.is_empty() => {
            app.press("main-s");
            for (row, value) in std::mem::take(&mut table.staged) {
                file.wait_for(&format!("select name from goods where id = {}", row + 1), &value);
                rows[row] = value;
            }
            table.loaded.clone_from(rows);
        }
        "discard" | "undo" if !table.staged.is_empty() => {
            app.click("Discard");
            table.staged.clear();
        }
        "reload" | "run" => {
            app.press("main-r");
            // Rows that are being changed are not replaced.
            if table.staged.is_empty() {
                table.loaded.clone_from(rows);
            }
        }
        _ => {}
    }
}
