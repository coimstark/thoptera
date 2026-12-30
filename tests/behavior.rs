//! What people do with the app, as scenarios that run without anyone at the keyboard.
//!
//! Run them with `cargo nextest run --test behavior`: every scenario then has a process, a
//! profile and databases of its own. `cargo test --test behavior` works too, one after another.
//! Each scenario leaves `target/behavior/<name>/report.json`; see docs/testing.md.

#[path = "behavior/completion.rs"]
mod completion;
#[path = "behavior/connections.rs"]
mod connections;
#[path = "support/container.rs"]
mod container;
#[path = "behavior/days.rs"]
mod days;
#[path = "behavior/engines.rs"]
mod engines;
#[path = "behavior/files.rs"]
mod files;
#[path = "behavior/insight.rs"]
mod insight;
#[path = "behavior/keyboard.rs"]
mod keyboard;
#[path = "behavior/live.rs"]
mod live;
#[path = "behavior/long.rs"]
mod long;
#[path = "support/mongodb.rs"]
mod mongodb;
#[path = "support/mysql.rs"]
mod mysql;
#[path = "support/postgres.rs"]
mod postgres;
#[path = "behavior/queries.rs"]
mod queries;
#[path = "support/redis.rs"]
mod redis;
#[path = "behavior/register.rs"]
mod register;
#[path = "behavior/rentals.rs"]
mod rentals;
#[path = "support/screen.rs"]
mod screen;
#[path = "behavior/servers.rs"]
mod servers;
#[path = "behavior/sessions.rs"]
mod sessions;
#[path = "behavior/shop.rs"]
mod shop;
#[path = "behavior/tables.rs"]
mod tables;
#[path = "support/tibero.rs"]
mod tibero;
#[path = "behavior/tools.rs"]
mod tools;
#[path = "support/update_server.rs"]
mod update_server;
#[path = "behavior/updates.rs"]
mod updates;
#[path = "behavior/upkeep.rs"]
mod upkeep;
#[path = "behavior/workspace.rs"]
mod workspace;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Instant;

use screen::TRACE;

/// One thing that somebody wants to do.
#[derive(Clone, Copy)]
pub struct Scenario {
    pub name: &'static str,
    /// The row of docs/feature-parity.md that it belongs to.
    pub feature: &'static str,
    pub run: fn(&Path),
}

fn scenarios() -> Vec<Scenario> {
    [
        connections::SCENARIOS,
        completion::SCENARIOS,
        days::SCENARIOS,
        engines::SCENARIOS,
        files::SCENARIOS,
        insight::SCENARIOS,
        keyboard::SCENARIOS,
        live::SCENARIOS,
        long::SCENARIOS,
        queries::SCENARIOS,
        rentals::SCENARIOS,
        servers::SCENARIOS,
        sessions::SCENARIOS,
        tables::SCENARIOS,
        tools::SCENARIOS,
        updates::SCENARIOS,
        upkeep::SCENARIOS,
        workspace::SCENARIOS,
        register::SCENARIOS,
    ]
    .concat()
}

/// The seed of scenarios that choose at random. A report names it, and `THOPTERA_SEED` repeats it.
pub fn seed() -> u64 {
    static SEED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *SEED.get_or_init(|| match std::env::var("THOPTERA_SEED") {
        Ok(seed) => seed.parse().expect("THOPTERA_SEED is a number"),
        Err(_) => 1,
    })
}

/// SplitMix64.
pub struct Random(u64);

impl Random {
    pub fn seeded() -> Self {
        Self::branch(0)
    }

    /// Another order for each branch of the same seed.
    pub fn branch(branch: u64) -> Self {
        SEEDED.set(true);
        Self(seed() ^ branch.rotate_left(32))
    }

    pub fn below(&mut self, end: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % end as u64) as usize
    }

    pub fn pick<'a, T>(&mut self, of: &'a [T]) -> &'a T {
        &of[self.below(of.len())]
    }
}

thread_local! {
    static SEEDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs one scenario in this process and writes its report.
fn run(scenario: &Scenario, reports: &Path) -> bool {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let reports = reports.join(scenario.name.replace("::", "-"));
    let _ = std::fs::remove_dir_all(&reports);
    std::fs::create_dir_all(&reports).expect("the folder of the report");
    // SAFETY: nothing else runs yet. The app must never open the profile of whoever runs this.
    unsafe {
        std::env::set_var("THOPTERA_DATA_DIR", folder.path().join("profile"));
        std::env::set_var("THOPTERA_BEHAVIOR_REPORTS", &reports);
    }
    // What such a scenario sees belongs to somebody: no text, no picture, only the place.
    let private = scenario.name.starts_with("live::");
    if private {
        // SAFETY: as above.
        unsafe { std::env::remove_var("THOPTERA_BEHAVIOR_REPORTS") };
        std::panic::set_hook(Box::new(|panic| eprintln!("failed at {:?}", panic.location().map(ToString::to_string))));
    }
    let start = Instant::now();
    let result = std::panic::catch_unwind(|| (scenario.run)(folder.path()));
    let failure = result.err().map(|panic| {
        let text = panic.downcast_ref::<String>().cloned();
        text.or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default()
    });
    let mut report = serde_json::json!({
        "scenario": scenario.name,
        "feature": scenario.feature,
        "kind": "simulated",
        "system": std::env::consts::OS,
        "result": if failure.is_some() { "failed" } else { "passed" },
        "duration_ms": start.elapsed().as_millis() as u64,
    });
    if SEEDED.get() {
        report["seed"] = seed().into();
    }
    let measured = TRACE.with_borrow_mut(|trace| std::mem::take(&mut trace.measured));
    for (what, mut values) in measured {
        // What grows is told in its order, what is repeated by its spread.
        let told = if values.len() <= 12 {
            values.clone()
        } else {
            values.sort_by(f64::total_cmp);
            [0.5, 0.95, 1.].map(|part| values[((values.len() - 1) as f64 * part) as usize]).to_vec()
        };
        let told: Vec<f64> = told.iter().map(|value| (value * 10.).round() / 10.).collect();
        println!("{what}: {told:?}{}", if values.len() <= 12 { "" } else { " (median, 95 %, most)" });
        report["measured"][what] = serde_json::json!({ "count": values.len(), "values": told });
    }
    if let Some(failure) = failure.as_ref().filter(|_| !private) {
        TRACE.with_borrow_mut(|trace| {
            report["failed_action"] = trace.events.last().cloned().into();
            report["message"] = failure.as_str().into();
            report["expected"] = trace.expected.take().into();
            report["actual"] = trace.actual.take().into();
            report["picture"] = trace.picture.take().map(|path| path.to_string_lossy().into_owned()).into();
            report["events"] = std::mem::take(&mut trace.events).into();
        });
        println!("{}", serde_json::to_string_pretty(&report).expect("a report"));
    }
    std::fs::write(reports.join("report.json"), report.to_string()).expect("write the report");
    failure.is_none()
}

/// Speaks as much of the command line of Rust's own test programs as `cargo test` and nextest need.
/// The scenarios have to run on the main thread, which Rust's own do not.
fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| arguments.iter().any(|a| a == flag);
    let names: Vec<&String> = arguments.iter().filter(|a| !a.starts_with('-') && *a != "terse").collect();
    let scenarios = scenarios();
    let reports = PathBuf::from("target/behavior");

    if has("--list") {
        // None is ignored: a missing server is a failure, not something to pass over.
        for scenario in scenarios.iter().filter(|_| !has("--ignored")) {
            println!("{}: test", scenario.name);
        }
        return ExitCode::SUCCESS;
    }
    if has("--exact") {
        let scenario = scenarios.iter().find(|s| names.iter().any(|name| *name == s.name)).expect("a known scenario");
        return if run(scenario, &reports) { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }

    let wanted = |s: &&Scenario| names.is_empty() || names.iter().any(|name| s.name.contains(name.as_str()));
    let this = std::env::current_exe().expect("this program");
    let mut failed = Vec::new();
    let mut ran = 0;
    for scenario in scenarios.iter().filter(wanted) {
        ran += 1;
        let status = Command::new(&this).args(["--exact", scenario.name]).status().expect("start the scenario");
        println!("{} {}", if status.success() { "ok    " } else { "FAILED" }, scenario.name);
        if !status.success() {
            failed.push(scenario.name);
        }
    }
    println!("{ran} scenarios, {} failed {failed:?}", failed.len());
    if failed.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
