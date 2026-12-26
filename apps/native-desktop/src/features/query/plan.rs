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
    let Ok(plan) = serde_json::from_str::<Value>(&lines.join("\n")) else { return Vec::new() };
    let mut steps = Vec::new();
    let root = plan.as_array().and_then(|list| list.first()).unwrap_or(&plan);
    if let Some(top) = root.get("Plan").and_then(Value::as_object) {
        postgres_steps(top, 0, &mut steps);
    } else if let Some(block) = root.get("query_block").and_then(Value::as_object) {
        mysql_steps(block, 0, &mut steps);
    }
    steps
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
    steps.push(PlanStep { depth, title, detail, rows: number(node, "Plan Rows"), cost: number(node, "Total Cost") });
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
            if key == "table" {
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
    let highest = steps.iter().filter_map(|step| step.cost).fold(0.0, f64::max);
    let number = |value: Option<f64>| {
        let shown = value.map(|v| if v.fract() == 0.0 { format!("{v:.0}") } else { format!("{v:.2}") });
        div().w(px(90.0)).flex_shrink_0().text_right().child(Text::caption(shown.unwrap_or_default()))
    };
    let heading = |text: &'static str| Text::caption(text).tone(Tone::Secondary);
    let row = || div().flex().items_center().gap(px(8.0)).px(px(8.0)).py(px(4.0)).border_b_1();
    div()
        .id("query-plan-steps")
        .size_full()
        .overflow_y_scrollbar()
        .child(row().border_color(pal.separator.hsla()).child(div().flex_1().child(heading("Step"))).when(
            has_costs,
            |d| {
                d.child(div().w(px(90.0)).text_right().child(heading("Rows")))
                    .child(div().w(px(90.0)).text_right().child(heading("Cost")))
                    .child(div().w(px(110.0)))
            },
        ))
        .children(steps.iter().enumerate().map(|(ix, step)| {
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
                .when(has_costs, |d| {
                    d.child(number(step.rows)).child(number(step.cost)).child(
                        div().w(px(110.0)).flex_shrink_0().when_some(step.cost.filter(|_| highest > 0.0), |d, cost| {
                            d.child(ProgressBar::new(("plan-cost", ix), (cost / highest) as f32))
                        }),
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
}
