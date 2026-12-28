//! Keeps docs/feature-parity.md and the scenarios in step.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::Scenario;
use crate::screen::expect;

pub const SCENARIOS: &[Scenario] = &[Scenario {
    name: "register::every_capability_is_accounted_for",
    feature: "Workspace: tabs, panes, keys, settings",
    run: accounted_for,
}];

/// The cells of the table under a heading, without its first two lines.
fn rows(document: &'static str, heading: &str) -> Vec<Vec<&'static str>> {
    let (_, section) = document.split_once(heading).unwrap_or_else(|| panic!("no {heading:?} in the register"));
    let table = section.lines().skip_while(|line| !line.starts_with('|')).take_while(|line| line.starts_with('|'));
    table.skip(2).map(|line| line.trim_matches('|').split(" | ").map(str::trim).collect()).collect()
}

fn accounted_for(_: &Path) {
    let register = include_str!("../../docs/feature-parity.md");
    let capabilities: BTreeSet<_> = rows(register, "# Feature parity").iter().map(|row| row[0]).collect();
    let mut written = BTreeMap::new();
    for row in rows(register, "## Behaviour scenarios") {
        let [capability, scenarios, gaps] = row[..] else { panic!("three cells, not {row:?}") };
        let scenarios: BTreeSet<_> = scenarios.split('`').filter(|name| name.contains("::")).collect();
        assert!(!scenarios.is_empty() || !gaps.is_empty(), "{capability}: no scenario, and no word about it");
        written.insert(capability, scenarios);
    }
    expect("the capabilities", written.keys().copied().collect::<BTreeSet<_>>(), capabilities);

    let mut there: BTreeMap<&str, BTreeSet<&str>> = written.keys().map(|c| (*c, BTreeSet::new())).collect();
    for scenario in crate::scenarios() {
        there.entry(scenario.feature).or_default().insert(scenario.name);
    }
    for (capability, names) in there {
        expect(capability, names, written.get(capability).cloned().unwrap_or_default());
    }
}
