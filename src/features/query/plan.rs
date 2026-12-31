//! An execution plan as a tree of steps.

use dbx_core::db::QueryResult;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{AnyElement, App, InteractiveElement as _, div, prelude::FluentBuilder as _, px};
use prism_ui::prelude::*;
use serde_json::{Map, Value};

use crate::theme::NavicatPalette;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanStep {
    pub depth: usize,
    pub title: String,
    pub detail: String,
    /// Estimated by the server; absent where it gives none.
    pub rows: Option<f64>,
    /// Including the steps below.
    pub cost: Option<f64>,
    /// Counted while the statement ran, over all its turns.
    pub real_rows: Option<f64>,
    /// Milliseconds, over all turns and including the steps below.
    pub time: Option<f64>,
    /// How often the step ran.
    pub turns: Option<f64>,
    /// It reads a whole table.
    pub reads_all: bool,
    /// Rows that were read and then left out by a condition.
    pub left_out: Option<f64>,
    /// Something it had no room or no index for, in words.
    pub trouble: Option<&'static str>,
}

/// The steps of a plan, parents first. Empty if the server's format is not known: the text it
/// sent is shown instead.
pub fn plan_steps(result: &QueryResult) -> Vec<PlanStep> {
    let column = |name: &str| result.columns.iter().position(|c| c.eq_ignore_ascii_case(name));
    if let (Some(id), Some(parent), Some(detail)) = (column("id"), column("parent"), column("detail")) {
        return sqlite_steps(&result.rows, [id, parent, detail]);
    }
    let [_] = result.columns.as_slice() else { return Vec::new() };
    let lines: Vec<&str> = result.rows.iter().filter_map(|row| row.first()?.as_str()).collect();
    let sent = lines.join("\n");
    if sent.trim_start().starts_with('<') {
        return sqlserver_steps(&sent);
    }
    let Ok(plan) = serde_json::from_str::<Value>(&sent) else {
        let table = oracle_steps(&sent);
        return if table.is_empty() { text_steps(&sent) } else { table };
    };
    let mut steps = Vec::new();
    let root = plan.as_array().and_then(|list| list.first()).unwrap_or(&plan);
    if let Some(top) = root.get("Plan").and_then(Value::as_object) {
        postgres_steps(top, 0, &mut steps);
    } else if let Some(block) = root.get("query_block").and_then(Value::as_object) {
        mysql_steps(block, 0, &mut steps);
    }
    steps
}

/// What a step needs by itself: its value without those of the steps right below it.
fn own(steps: &[PlanStep], ix: usize, of: impl Fn(&PlanStep) -> Option<f64>) -> Option<f64> {
    let depth = steps[ix].depth;
    let below = steps[ix + 1..].iter().take_while(|step| step.depth > depth);
    let children: f64 = below.filter(|step| step.depth == depth + 1).filter_map(&of).sum();
    Some((of(&steps[ix])? - children).max(0.0))
}

/// The share of each step in the whole: of the time if it was measured, else of the cost.
fn shares(steps: &[PlanStep]) -> Vec<Option<f64>> {
    let timed = steps.iter().any(|step| step.time.is_some());
    let of = |step: &PlanStep| if timed { step.time } else { step.cost };
    let own: Vec<_> = (0..steps.len()).map(|ix| own(steps, ix, of)).collect();
    let all: f64 = own.iter().flatten().sum();
    own.into_iter().map(|own| own.filter(|_| all > 0.0).map(|own| own / all)).collect()
}

fn amount(value: f64) -> String {
    let digits = format!("{value:.0}");
    let mut out = String::new();
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// What is worth a look, in words. It only says what the plan says.
pub fn plan_notes(steps: &[PlanStep]) -> Vec<String> {
    const MANY: f64 = 10_000.0;
    let mut out = Vec::new();
    let timed = steps.iter().any(|step| step.time.is_some());
    let most = shares(steps).into_iter().enumerate().filter_map(|(ix, share)| Some((ix, share?)));
    if let Some((ix, share)) =
        most.max_by(|a, b| a.1.total_cmp(&b.1)).filter(|(_, share)| *share >= 0.4 && steps.len() > 1)
    {
        let what = if timed { "time" } else { "estimated cost" };
        out.push(format!("{} takes {:.0}% of the {what}.", steps[ix].title, share * 100.0));
    }
    for step in steps {
        let read = step.real_rows.or(step.rows).unwrap_or(0.0) + step.left_out.unwrap_or(0.0);
        if step.reads_all && read >= MANY {
            out.push(format!(
                "{} reads all {} rows. If few of them are needed, an index on the columns of the condition can avoid that.",
                step.title,
                amount(read)
            ));
        }
        if let (Some(expected), Some(real)) = (step.rows, step.real_rows) {
            let expected = expected * step.turns.unwrap_or(1.0).max(1.0);
            let (low, high) = (expected.min(real).max(1.0), expected.max(real));
            if high >= 1000.0 && high / low >= 10.0 {
                out.push(format!(
                    "{}: {} rows were expected and {} came. Old statistics can cause this.",
                    step.title,
                    amount(expected),
                    amount(real)
                ));
            }
        }
        if let Some(turns) = step.turns.filter(|turns| *turns >= MANY) {
            out.push(format!("{} ran {} times.", step.title, amount(turns)));
        }
        if let Some(trouble) = step.trouble {
            out.push(format!("{} {trouble}.", step.title));
        }
    }
    out.truncate(8);
    out
}

/// The document of SQL Server, estimated or measured.
fn sqlserver_steps(sent: &str) -> Vec<PlanStep> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(sent);
    let mut steps: Vec<PlanStep> = Vec::new();
    // The steps that are open, and how many elements were open before each.
    let (mut open, mut depth) = (Vec::<(usize, usize)>::new(), 0);
    loop {
        let event = match reader.read_event() {
            Ok(event) => event,
            Err(_) => return Vec::new(),
        };
        let (element, empty) = match &event {
            Event::Start(element) => (element, false),
            Event::Empty(element) => (element, true),
            Event::End(_) => {
                depth -= 1;
                if open.last().is_some_and(|(_, at)| *at == depth) {
                    open.pop();
                }
                continue;
            }
            Event::Eof => return steps,
            _ => continue,
        };
        let attribute = |name: &str| {
            let found = element.try_get_attribute(name).ok()??;
            Some(String::from_utf8_lossy(&found.value).replace(['[', ']'], ""))
        };
        let number = |name: &str| attribute(name)?.parse::<f64>().ok();
        match element.local_name().as_ref() {
            b"RelOp" => {
                let physical = attribute("PhysicalOp").unwrap_or_else(|| "Step".into());
                let logical = attribute("LogicalOp").filter(|logical| *logical != physical);
                steps.push(PlanStep {
                    depth: open.len(),
                    reads_all: matches!(physical.as_str(), "Table Scan" | "Clustered Index Scan"),
                    title: logical.map_or(physical.clone(), |logical| format!("{physical} ({logical})")),
                    rows: number("EstimateRows"),
                    cost: number("EstimatedTotalSubtreeCost"),
                    ..PlanStep::default()
                });
                if !empty {
                    open.push((steps.len() - 1, depth));
                }
            }
            b"Object" => {
                if let Some(step) = open.last().and_then(|(ix, _)| steps.get_mut(*ix)).filter(|s| s.detail.is_empty()) {
                    let place = [attribute("Schema"), attribute("Table")].into_iter().flatten().collect::<Vec<_>>();
                    if !place.is_empty() {
                        step.title = format!("{} on {}", step.title, place.join("."));
                        step.detail = attribute("Index").map(|index| format!("using {index}")).unwrap_or_default();
                    }
                }
            }
            b"RunTimeCountersPerThread" => {
                if let Some(step) = open.last().and_then(|(ix, _)| steps.get_mut(*ix)) {
                    let add = |to: &mut Option<f64>, more: Option<f64>| {
                        if let Some(more) = more {
                            *to = Some(to.unwrap_or(0.0) + more);
                        }
                    };
                    add(&mut step.real_rows, number("ActualRows"));
                    add(&mut step.turns, number("ActualExecutions"));
                    // The threads run side by side.
                    step.time = match (step.time, number("ActualElapsedms")) {
                        (Some(a), Some(b)) => Some(a.max(b)),
                        (a, b) => a.or(b),
                    };
                }
            }
            _ => {}
        }
        if !empty {
            depth += 1;
        }
    }
}

/// `DBMS_XPLAN`: a table drawn with lines, in which the operation is indented.
fn oracle_steps(sent: &str) -> Vec<PlanStep> {
    let cells = |line: &str| -> Option<Vec<String>> {
        let line = line.trim_end().strip_prefix('|')?.strip_suffix('|')?;
        Some(line.split('|').map(str::to_string).collect())
    };
    let mut lines = sent.lines().filter_map(cells);
    let Some(head) = lines.next() else { return Vec::new() };
    let column = |name: &str| head.iter().position(|cell| cell.trim().starts_with(name));
    let Some(operation) = column("Operation") else { return Vec::new() };
    let (name, rows, cost) = (column("Name"), column("Rows").or(column("E-Rows")), column("Cost"));
    // `12K`, `3 (34)`
    let number = |line: &[String], at: Option<usize>| {
        let word = line.get(at?)?.split_whitespace().next()?;
        let end = word.trim_end_matches(['K', 'M', 'G']);
        let times = match &word[end.len()..] {
            "K" => 1e3,
            "M" => 1e6,
            "G" => 1e9,
            _ => 1.0,
        };
        Some(end.parse::<f64>().ok()? * times)
    };
    let steps = lines.filter(|line| line.len() == head.len()).map(|line| {
        let text = &line[operation];
        let indent = text.len() - text.trim_start().len();
        let object = name.map(|at| line[at].trim()).filter(|name| !name.is_empty());
        PlanStep {
            depth: indent.saturating_sub(1),
            reads_all: text.contains("TABLE ACCESS FULL"),
            title: object.map_or(text.trim().to_string(), |object| format!("{} on {object}", text.trim())),
            rows: number(&line, rows),
            cost: number(&line, cost),
            ..PlanStep::default()
        }
    });
    steps.collect()
}

/// Indented lines, with what is known about a step in parentheses behind it: Tibero, openGauss and
/// the measured plans of MySQL.
fn text_steps(sent: &str) -> Vec<PlanStep> {
    let mut steps: Vec<PlanStep> = Vec::new();
    // The indentation of the steps around the current line.
    let mut around: Vec<usize> = Vec::new();
    for line in sent.lines().filter(|line| !line.trim().is_empty()) {
        let trimmed = line.trim_start();
        let step = trimmed.strip_prefix("->").map(str::trim_start);
        let facts = ["(cost=", "(actual time=", "(rows="].iter().filter_map(|start| trimmed.find(start)).min();
        if step.is_none() && facts.is_none() && !steps.is_empty() {
            // `Filter: (a > 1)` belongs to the step above. Tibero has steps without numbers.
            if trimmed.contains(": ") {
                let last = steps.last_mut().expect("a step");
                let more = if last.detail.is_empty() { "" } else { " · " };
                last.detail = format!("{}{more}{}", last.detail, trimmed.trim_end());
                continue;
            }
        }
        let indent = line.len() - trimmed.len();
        around.retain(|before| *before < indent);
        let depth = around.len();
        around.push(indent);
        let words = &trimmed[..facts.unwrap_or(trimmed.len())];
        let title = words.trim_start_matches("->").trim().to_string();
        let facts = facts.map_or("", |at| &trimmed[at..]);
        let (estimate, real) = match facts.find("(actual") {
            Some(at) => facts.split_at(at),
            None => (facts, ""),
        };
        let number = |from: &str, name: &str| {
            let rest = &from[from.find(name)? + name.len()..];
            let end =
                rest.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | 'e' | '+' | '-'))).unwrap_or(rest.len());
            // `1.5..20.25`: until the first and until the last row.
            rest[..end].rsplit("..").next()?.trim_end_matches('.').parse::<f64>().ok()
        };
        let turns = number(real, "loops=");
        let all = |value: Option<f64>| value.map(|value| value * turns.unwrap_or(1.0));
        let upper = title.to_uppercase();
        steps.push(PlanStep {
            depth,
            reads_all: ["TABLE ACCESS FULL", "TABLE SCAN", "SEQ SCAN"].iter().any(|scan| upper.contains(scan)),
            title,
            rows: number(estimate, "rows="),
            cost: number(estimate, "cost="),
            real_rows: all(number(real, "rows=")),
            time: all(number(real, "time=")),
            turns,
            ..PlanStep::default()
        });
    }
    // Text without a single number is a message and no plan.
    if steps.iter().any(|step| step.cost.is_some() || step.rows.is_some() || step.time.is_some()) {
        steps
    } else {
        Vec::new()
    }
}

/// `EXPLAIN QUERY PLAN` names the parent of each row. A parent comes before its children.
fn sqlite_steps(rows: &[Vec<Value>], [id, parent, detail]: [usize; 3]) -> Vec<PlanStep> {
    let mut depths = std::collections::HashMap::new();
    rows.iter()
        .filter_map(|row| {
            let depth = row.get(parent)?.as_i64().and_then(|p| depths.get(&p)).map_or(0, |depth| depth + 1);
            depths.insert(row.get(id)?.as_i64()?, depth);
            Some(PlanStep { depth, title: row.get(detail)?.as_str()?.to_string(), ..Default::default() })
        })
        .collect()
}

fn text(node: &Map<String, Value>, key: &str) -> Option<String> {
    match node.get(key)? {
        Value::String(text) => Some(text.clone()),
        Value::Array(items) => Some(items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")),
        Value::Object(_) | Value::Null => None,
        other => Some(other.to_string()),
    }
    .filter(|text| !text.is_empty())
}

fn number(node: &Map<String, Value>, key: &str) -> Option<f64> {
    let value = node.get(key)?;
    value.as_f64().or_else(|| value.as_str()?.parse().ok())
}

fn details(node: &Map<String, Value>, keys: &[(&str, &str)]) -> String {
    let parts = keys.iter().filter_map(|(key, label)| Some(format!("{label}{}", text(node, key)?)));
    parts.collect::<Vec<_>>().join(" · ")
}

fn postgres_steps(node: &Map<String, Value>, depth: usize, steps: &mut Vec<PlanStep>) {
    let mut title = text(node, "Node Type").unwrap_or_else(|| "Step".into());
    if let Some(join) = text(node, "Join Type") {
        title = format!("{title} ({join})");
    }
    if let Some(table) = text(node, "Relation Name").or_else(|| text(node, "CTE Name")) {
        title = format!("{title} on {table}");
    }
    let detail = details(
        node,
        &[
            ("Index Name", "using "),
            ("Index Cond", ""),
            ("Hash Cond", ""),
            ("Merge Cond", ""),
            ("Join Filter", ""),
            ("Recheck Cond", ""),
            ("Filter", "filter "),
            ("Sort Key", "by "),
            ("Group Key", "by "),
            ("Subplan Name", ""),
        ],
    );
    let turns = number(node, "Actual Loops");
    let all = |value: Option<f64>| value.map(|value| value * turns.unwrap_or(1.0));
    steps.push(PlanStep {
        depth,
        title,
        detail,
        rows: number(node, "Plan Rows"),
        cost: number(node, "Total Cost"),
        real_rows: all(number(node, "Actual Rows")),
        time: all(number(node, "Actual Total Time")),
        turns,
        reads_all: text(node, "Node Type").as_deref() == Some("Seq Scan"),
        left_out: all(number(node, "Rows Removed by Filter")),
        trouble: (text(node, "Sort Space Type").as_deref() == Some("Disk"))
            .then_some("had no room in memory and used the disk"),
    });
    for child in node.get("Plans").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object) {
        postgres_steps(child, depth + 1, steps);
    }
}

/// MySQL and MariaDB nest steps under keys that name them, such as `ordering_operation`.
fn mysql_steps(node: &Map<String, Value>, depth: usize, steps: &mut Vec<PlanStep>) {
    for (key, value) in node {
        // These describe the step that holds them.
        if matches!(key.as_str(), "cost_info" | "used_columns" | "used_key_parts" | "ref" | "possible_keys") {
            continue;
        }
        let children: Vec<_> = match value {
            Value::Object(child) => vec![child],
            Value::Array(list) => list.iter().filter_map(Value::as_object).collect(),
            _ => continue,
        };
        // Only a list around the steps of a join.
        if key == "nested_loop" {
            children.into_iter().for_each(|child| mysql_steps(child, depth, steps));
            continue;
        }
        for child in children {
            let mut step = PlanStep { depth, title: key.replace('_', " "), ..Default::default() };
            if let Some(first) = step.title.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            let costs = child.get("cost_info").and_then(Value::as_object);
            step.cost = costs
                .and_then(|costs| ["prefix_cost", "query_cost"].iter().find_map(|key| number(costs, key)))
                .or_else(|| number(child, "cost"));
            let flag = |name: &str| child.get(name).and_then(Value::as_bool) == Some(true);
            if flag("using_filesort") {
                step.trouble = Some("sorts the rows, because no index has them in this order");
            } else if flag("using_temporary_table") {
                step.trouble = Some("keeps the rows in a temporary table");
            }
            if key == "table" {
                step.reads_all = text(child, "access_type").is_some_and(|access| access.eq_ignore_ascii_case("ALL"));
                step.real_rows = number(child, "r_rows").map(|rows| rows * number(child, "r_loops").unwrap_or(1.0));
                step.turns = number(child, "r_loops");
                step.time = number(child, "r_total_time_ms");
                let access = text(child, "access_type").unwrap_or_else(|| "read".into());
                step.title = format!("{access} on {}", text(child, "table_name").unwrap_or_default());
                step.rows = number(child, "rows_examined_per_scan").or_else(|| number(child, "rows"));
            }
            step.detail =
                details(child, &[("key", "using "), ("attached_condition", ""), ("sort_key", "by "), ("message", "")]);
            steps.push(step);
            mysql_steps(child, depth + 1, steps);
        }
    }
}

pub fn render_plan_steps(steps: &[PlanStep], cx: &App) -> AnyElement {
    let c = cx.prism().tokens().colors;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let has_costs = steps.iter().any(|step| step.cost.is_some() || step.rows.is_some());
    let measured = steps.iter().any(|step| step.real_rows.is_some() || step.time.is_some());
    let shares = shares(steps);
    let cell = || div().w(px(84.0)).flex_shrink_0().text_right();
    let number = |value: Option<f64>| {
        let shown = value.map(|v| if v.fract() == 0.0 { amount(v) } else { format!("{v:.2}") });
        cell().child(Text::caption(shown.unwrap_or_default()))
    };
    let heading = |text: &'static str| Text::caption(text).tone(Tone::Secondary);
    let row = || div().flex().items_center().gap(px(8.0)).px(px(8.0)).py(px(4.0)).border_b_1();
    let notes = plan_notes(steps);
    div()
        .id("query-plan-steps")
        .size_full()
        .overflow_y_scrollbar()
        .when(!notes.is_empty(), |d| {
            let notes = notes.iter().map(|note| Text::caption(format!("• {note}")));
            d.child(div().flex().flex_col().gap(px(2.0)).p(px(8.0)).children(notes))
        })
        .child(
            row()
                .border_color(pal.separator.hsla())
                .child(div().flex_1().child(heading("Step")))
                .when(has_costs, |d| d.child(cell().child(heading("Expected rows"))))
                .when(measured, |d| {
                    d.child(cell().child(heading("Real rows"))).child(cell().child(heading("Time, ms")))
                })
                .when(has_costs, |d| d.child(cell().child(heading("Cost"))))
                .when(has_costs || measured, |d| {
                    d.child(div().w(px(110.0)).child(heading(if measured { "Share of time" } else { "Share of cost" })))
                }),
        )
        .children(steps.iter().zip(shares).enumerate().map(|(ix, (step, share))| {
            row()
                .border_color(pal.separator.hsla())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pl(px(step.depth as f32 * 18.0))
                        .flex()
                        .flex_col()
                        .child(Text::body(step.title.clone()))
                        .when(!step.detail.is_empty(), |d| {
                            d.child(Text::caption(step.detail.clone()).tone(Tone::Secondary))
                        }),
                )
                .when(has_costs, |d| d.child(number(step.rows)))
                .when(measured, |d| d.child(number(step.real_rows)).child(number(step.time)))
                .when(has_costs, |d| d.child(number(step.cost)))
                .when(has_costs || measured, |d| {
                    d.child(
                        div()
                            .w(px(110.0))
                            .flex_shrink_0()
                            .when_some(share, |d, share| d.child(ProgressBar::new(("plan-share", ix), share as f32))),
                    )
                })
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn steps(plan: Value) -> Vec<(usize, String, String)> {
        let mut result = crate::app::empty_query_result();
        result.columns = vec!["QUERY PLAN".into()];
        let pretty = serde_json::to_string_pretty(&plan).expect("json");
        result.rows = pretty.lines().map(|line| vec![json!(line)]).collect();
        plan_steps(&result).into_iter().map(|s| (s.depth, s.title, s.detail)).collect()
    }

    #[test]
    fn plans_become_trees() {
        let mut sqlite = crate::app::empty_query_result();
        sqlite.columns = ["id", "parent", "notused", "detail"].map(String::from).to_vec();
        sqlite.rows = vec![
            vec![json!(2), json!(0), json!(0), json!("CO-ROUTINE x")],
            vec![json!(5), json!(2), json!(0), json!("SCAN t")],
            vec![json!(9), json!(0), json!(0), json!("SCAN x")],
        ];
        let depths: Vec<_> = plan_steps(&sqlite).iter().map(|s| (s.depth, s.title.clone())).collect();
        assert_eq!(depths, [(0, "CO-ROUTINE x".into()), (1, "SCAN t".into()), (0, "SCAN x".into())]);

        let scan = json!({"Node Type": "Seq Scan", "Relation Name": "t", "Filter": "(a > 1)", "Total Cost": 3.5});
        let postgres = json!([{"Plan": {"Node Type": "Sort", "Sort Key": ["b", "c"], "Plans": [scan]}}]);
        let expected = [(0, "Sort", "by b, c"), (1, "Seq Scan on t", "filter (a > 1)")];
        assert_eq!(steps(postgres), expected.map(|(d, t, x)| (d, t.to_string(), x.to_string())));

        let read = json!({"table": {"table_name": "t", "access_type": "ref", "key": "k", "used_columns": ["a"]}});
        let mysql = json!({"query_block": {"select_id": 1, "ordering_operation": {"using_filesort": true, "nested_loop": [read]}}});
        let expected = [(0, "Ordering operation", ""), (1, "ref on t", "using k")];
        assert_eq!(steps(mysql), expected.map(|(d, t, x)| (d, t.to_string(), x.to_string())));

        // An unknown format is left to the text view.
        assert!(steps(json!({"something": "else"})).is_empty());
    }

    fn sent(text: &str) -> Vec<PlanStep> {
        let mut result = crate::app::empty_query_result();
        result.columns = vec!["Plan".into()];
        result.rows = vec![vec![json!(text)]];
        plan_steps(&result)
    }

    #[test]
    fn plans_of_other_servers_become_trees_too() {
        let titles = |steps: &[PlanStep]| steps.iter().map(|s| (s.depth, s.title.clone())).collect::<Vec<_>>();
        let tibero = sent(
            "SELECT STATEMENT  (cost=4)\n  NESTED LOOPS  (cost=4, rows=10)\n    TABLE ACCESS FULL DEPT  (cost=2, rows=40000)",
        );
        assert_eq!(titles(&tibero)[2], (2, "TABLE ACCESS FULL DEPT".into()));
        assert_eq!((tibero[2].cost, tibero[2].rows), (Some(2.0), Some(40000.0)));
        assert!(plan_notes(&tibero).iter().any(|note| note.contains("reads all 40,000 rows")));

        let oracle = sent(
            "Plan hash value: 1\n\n---\n| Id  | Operation          | Name | Rows  | Cost (%CPU)|\n---\n|   0 | SELECT STATEMENT   |      |    12K|    30 (4)|\n|*  1 |  TABLE ACCESS FULL | ITEM |    12K|    30 (4)|\n---",
        );
        assert_eq!(titles(&oracle), [(0, "SELECT STATEMENT".into()), (1, "TABLE ACCESS FULL on ITEM".into())]);
        assert_eq!((oracle[1].rows, oracle[1].cost), (Some(12000.0), Some(30.0)));

        let mysql = sent(
            "-> Filter: (a > 1)  (cost=0.35 rows=1) (actual time=0.1..0.5 rows=2 loops=3)\n    -> Table scan on t  (cost=0.35 rows=1) (actual time=0.1..0.2 rows=5 loops=3)\n",
        );
        assert_eq!(titles(&mysql)[1], (1, "Table scan on t".into()));
        assert_eq!((mysql[1].real_rows, mysql[0].time, mysql[0].turns), (Some(15.0), Some(1.5), Some(3.0)));

        let sqlserver = sent(
            "<ShowPlanXML xmlns=\"x\"><QueryPlan><RelOp PhysicalOp=\"Sort\" LogicalOp=\"Sort\" EstimateRows=\"3\" EstimatedTotalSubtreeCost=\"0.5\"><Sort><RelOp PhysicalOp=\"Table Scan\" LogicalOp=\"Table Scan\" EstimateRows=\"3\" EstimatedTotalSubtreeCost=\"0.1\"><RunTimeInformation><RunTimeCountersPerThread ActualRows=\"4\" ActualElapsedms=\"2\"/></RunTimeInformation><TableScan><Object Schema=\"[dbo]\" Table=\"[t]\"/></TableScan></RelOp></Sort></RelOp></QueryPlan></ShowPlanXML>",
        );
        assert_eq!(titles(&sqlserver), [(0, "Sort".into()), (1, "Table Scan on dbo.t".into())]);
        assert_eq!(sqlserver[1].real_rows, Some(4.0));

        assert!(sent("nothing to say").is_empty());
    }

    #[test]
    fn measured_plans_say_what_was_not_expected() {
        let scan = json!({"Node Type": "Seq Scan", "Relation Name": "t", "Plan Rows": 10, "Actual Rows": 50000,
            "Actual Loops": 1, "Actual Total Time": 90.0, "Total Cost": 5});
        let top = json!({"Node Type": "Sort", "Sort Space Type": "Disk", "Plan Rows": 10, "Actual Rows": 50000,
            "Actual Loops": 1, "Actual Total Time": 100.0, "Total Cost": 6, "Plans": [scan]});
        let steps = sent(&json!([{"Plan": top}]).to_string());
        let notes = plan_notes(&steps).join("\n");
        for part in [
            "Seq Scan on t takes 90% of the time",
            "reads all 50,000 rows",
            "10 rows were expected and 50,000 came",
            "used the disk",
        ] {
            assert!(notes.contains(part), "{part}: {notes}");
        }
    }
}
