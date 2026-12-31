//! Compares the rows of two tables or query results. It only looks: bringing two tables together is
//! what Data Synchronization does, after showing its statements.

use std::sync::Arc;

use dbx_core::connection::AppState;
use gpui_kit::component::input::InputState;
use gpui_kit::component::table::TableState;
use gpui_kit::{Context, Entity, Render, Window, div, prelude::*, px};
use prism_ui::prelude::*;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::{Job, Source, Tool, ToolKind, ToolPlace, field, line, page, switch};
use crate::app::compare::{Comparison, Pair, Rules, Side, as_rows, compare, pair_as_said, pairs_by_name};
use crate::app::decimal::Decimal;
use crate::app::export::{ExportOptions, Rows, Statement, export_rows, keep_rows};
use crate::app::query_ops::empty_query_result;
use crate::app::search::is_meant;
use crate::features::data_grid::GridTableDelegate;
use crate::features::data_grid::selection::{Block, new_table, render_result_table};
use crate::platform::files::choose_new_file;

/// Both sides are held in memory.
const MOST_ROWS: usize = 300_000;

/// The rows of one side: those on the screen, or all that a statement returns.
#[derive(Clone)]
enum Wanted {
    Here(Block),
    All(Box<Statement>),
}

impl Wanted {
    async fn read(
        self,
        state: &Arc<AppState>,
        progress: impl Fn(u64) + Send + Sync,
        cancel: CancellationToken,
    ) -> Result<Side, String> {
        Ok(match self {
            Self::Here(block) => Side { columns: block.columns, rows: block.rows },
            Self::All(statement) => {
                let kept = keep_rows(state, &statement, MOST_ROWS, progress, cancel).await?;
                Side { columns: kept.columns, rows: kept.rows }
            }
        })
    }
}

struct Answer {
    found: Comparison,
    columns: Vec<String>,
    rows: Vec<Vec<Value>>,
    /// Which columns are compared, and which are the key.
    said: String,
    alone: Vec<String>,
}

pub struct CompareView {
    left: ToolPlace,
    others: Vec<ToolPlace>,
    /// The place in `others`. Behind them stands the left side itself, read again.
    right: usize,
    all: bool,
    keys: Entity<InputState>,
    pairs: Entity<InputState>,
    skip: Entity<InputState>,
    tolerance: Entity<InputState>,
    rules: Rules,
    table: Entity<TableState<GridTableDelegate>>,
    answer: Option<Answer>,
    job: Option<Job>,
    progress: u64,
    saved: Option<String>,
    error: Option<String>,
}

impl Tool for CompareView {}

impl CompareView {
    pub fn new(left: ToolPlace, others: Vec<ToolPlace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = |hint: &'static str, value: String| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(value))
        };
        let key = match &left.source {
            Source::Table { key, .. } => key.join(", "),
            _ => String::new(),
        };
        let keys = input("found by itself", key);
        let pairs = input("price = amount", String::new());
        let skip = input("updated_at, note_*", String::new());
        let tolerance = input("0", String::new());
        let mut delegate = GridTableDelegate::from_result(&empty_query_result());
        delegate.plain_menu = true;
        let table = new_table(delegate, window, cx);
        // The left side is one of them, without anything that says which.
        let others: Vec<_> = others.into_iter().filter(|other| !is_same_source(other, &left)).collect();
        let (right, rules) = (0, Rules::default());
        let all = !matches!(left.source, Source::Table { selected: true, .. } | Source::Query { selected: true, .. });
        let (answer, job, saved, error) = (None, None, None, None);
        Self {
            left,
            others,
            right,
            all,
            keys,
            pairs,
            skip,
            tolerance,
            rules,
            table,
            answer,
            job,
            progress: 0,
            saved,
            error,
        }
    }

    fn wanted(&self, place: &ToolPlace, all: bool) -> Result<Wanted, String> {
        let block = place.block().ok_or("There are no rows to compare.")?.clone();
        match place.statement(None) {
            Ok(statement) if all => Ok(Wanted::All(Box::new(statement))),
            Err(problem) if all && matches!(place.source, Source::Query { cut: true, .. }) => Err(problem),
            _ => Ok(Wanted::Here(block)),
        }
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.answer, self.error, self.saved, self.progress) = (None, None, None, 0);
        let again = self.right >= self.others.len();
        let sides = match self.others.get(self.right) {
            Some(other) => self.wanted(&self.left, self.all).and_then(|l| Ok((l, self.wanted(other, self.all)?))),
            None => self.wanted(&self.left, false).and_then(|l| Ok((l, self.wanted(&self.left, true)?))),
        };
        let tolerance = self.tolerance.read(cx).value().trim().to_string();
        let tolerance = match Decimal::parse(&tolerance) {
            None if !tolerance.is_empty() => Err("The tolerance is a number, such as 0.01.".to_string()),
            tolerance => Ok(tolerance.map(|tolerance| tolerance.absolute())),
        };
        let (sides, tolerance) = match (sides, tolerance) {
            (Ok(sides), Ok(tolerance)) => (sides, tolerance),
            (Err(problem), _) | (_, Err(problem)) => {
                self.error = Some(problem);
                return cx.notify();
            }
        };
        let rules = Rules { tolerance, ..self.rules.clone() };
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let (keys, said, skip) = (text(&self.keys), text(&self.pairs), text(&self.skip));
        self.job = Some(Job::start(
            window,
            cx,
            move |state, events, cancel| async move {
                let report = |before: u64| {
                    let events = events.clone();
                    move |rows| drop(events.unbounded_send(before + rows))
                };
                let left = sides.0.read(&state, report(0), cancel.clone()).await?;
                let right = sides.1.read(&state, report(left.rows.len() as u64), cancel).await?;
                let work = move || answer(&left, &right, &keys, &said, &skip, &rules, again);
                tokio::task::spawn_blocking(work).await.map_err(|error| error.to_string())?
            },
            |this: &mut Self, rows, _, cx| {
                this.progress = rows.last().copied().unwrap_or(this.progress);
                cx.notify();
            },
            |this, result, _, cx| {
                this.job = None;
                match result {
                    Ok(answer) => {
                        this.show(&answer, cx);
                        this.answer = Some(answer);
                    }
                    Err(problem) => this.error = Some(problem),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn show(&mut self, answer: &Answer, cx: &mut Context<Self>) {
        let result = dbx_core::db::QueryResult {
            columns: answer.columns.clone(),
            column_types: vec![String::new(); answer.columns.len()],
            rows: answer.rows.clone(),
            ..empty_query_result()
        };
        self.table.update(cx, |table, cx| {
            table.delegate_mut().update_result(&result);
            table.refresh(cx);
        });
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(answer) = &self.answer else { return };
        let (columns, rows) = (answer.columns.clone(), answer.rows.clone());
        let types = vec![String::new(); columns.len()];
        let chosen = choose_new_file("differences.csv", window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = chosen.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                this.job = Some(Job::start(
                    window,
                    cx,
                    move |state, _: futures::channel::mpsc::UnboundedSender<()>, cancel| async move {
                        let rows = Rows::Here { columns, types, rows };
                        export_rows(state, rows, ExportOptions::default(), path, |_| {}, cancel).await
                    },
                    |_: &mut Self, _, _, _| {},
                    |this, result, _, cx| {
                        this.job = None;
                        match result {
                            Ok(done) => this.saved = Some(format!("Saved as {}.", done.path.display())),
                            Err(problem) => this.error = Some(problem),
                        }
                        cx.notify();
                    },
                ));
            });
        })
        .detach();
    }
}

fn is_same_source(a: &ToolPlace, b: &ToolPlace) -> bool {
    let id = |place: &ToolPlace| place.config.as_ref().map(|config| config.id.clone());
    let same = match (&a.source, &b.source) {
        (Source::Table { name: a, filter: x, .. }, Source::Table { name: b, filter: y, .. }) => a == b && x == y,
        (Source::Query { title: a, sql: x, .. }, Source::Query { title: b, sql: y, .. }) => a == b && x == y,
        _ => false,
    };
    same && id(a) == id(b) && a.database == b.database && a.schema == b.schema && a.block() == b.block()
}

fn answer(
    left: &Side,
    right: &Side,
    keys: &str,
    said: &str,
    skip: &str,
    rules: &Rules,
    again: bool,
) -> Result<Answer, String> {
    let named: Vec<String> = keys.split(',').map(|key| key.trim().to_string()).filter(|key| !key.is_empty()).collect();
    let mut pairs = pairs_by_name(left, right, &[]);
    pair_as_said(&mut pairs, said, left, right)?;
    if !named.is_empty() {
        for name in &named {
            if !pairs.iter().any(|pair| left.columns[pair.left].eq_ignore_ascii_case(name)) {
                return Err(format!("The key column {name} is not on both sides."));
            }
        }
        for pair in &mut pairs {
            pair.key = named.iter().any(|name| left.columns[pair.left].eq_ignore_ascii_case(name));
        }
    }
    let ignored = |pair: &Pair| !pair.key && !skip.is_empty() && is_meant(&left.columns[pair.left], skip);
    pairs.retain(|pair| !ignored(pair));
    if pairs.is_empty() {
        return Err("The two sides have no column in common. Say which belong together, such as price = amount.".into());
    }
    let found = compare(left, right, &pairs, rules)?;
    let (columns, rows) = as_rows(&found, left, &pairs);
    let names = |key: bool| {
        let names = pairs.iter().filter(|pair| pair.key == key).map(|pair| {
            let (from, to) = (&left.columns[pair.left], &right.columns[pair.right]);
            if from.eq_ignore_ascii_case(to) { from.clone() } else { format!("{from} = {to}") }
        });
        names.collect::<Vec<_>>().join(", ")
    };
    let then = if again { " Left is what was on the screen, right is what the server has now." } else { "" };
    let said = format!("Rows are paired by {}. Compared: {}.{then}", names(true), names(false));
    let alone = |side: &Side, which: &str, used: Vec<usize>| {
        let rest = (0..side.columns.len()).filter(|ix| !used.contains(ix)).map(|ix| side.columns[ix].clone());
        let rest = rest.collect::<Vec<_>>().join(", ");
        (!rest.is_empty()).then(|| format!("Not compared on the {which} side: {rest}."))
    };
    let alone = [
        alone(left, "left", pairs.iter().map(|pair| pair.left).collect()),
        alone(right, "right", pairs.iter().map(|pair| pair.right).collect()),
    ];
    Ok(Answer { found, columns, rows, said, alone: alone.into_iter().flatten().collect() })
}

fn number(label: &str, count: usize, status: Option<Status>) -> impl IntoElement {
    let text = Text::new(format!("{count} {label}"));
    div().child(match status {
        Some(Status::Warning) if count > 0 => text.tone(Tone::Warning),
        Some(Status::Success) if count > 0 => text.tone(Tone::Success),
        _ => text,
    })
}

impl Render for CompareView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let set = |change: fn(&mut Self, bool)| {
            let this = this.clone();
            move |on: bool, _: &mut Window, cx: &mut gpui_kit::App| {
                let _ = this.update(cx, |view, cx| {
                    change(view, on);
                    cx.notify();
                });
            }
        };
        let mut others: Vec<String> = self.others.iter().map(ToolPlace::label).collect();
        others.push(format!("{}, read again now", self.left.label()));
        let on_right = this.clone();
        let button = if self.job.is_some() {
            Button::new("compare-stop", "Cancel").outline().small().on_click(cx.listener(|view, _, _, _| {
                if let Some(job) = &view.job {
                    job.cancel();
                }
            }))
        } else {
            Button::new("compare-start", "Compare")
                .primary()
                .small()
                .on_click(cx.listener(|view, _, window, cx| view.start(window, cx)))
        };
        let settings = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                line()
                    .child(Text::caption(format!("Left: {}", self.left.label())))
                    .child(
                        Picker::new("compare-right", "Right")
                            .size(ControlSize::Small)
                            .options(others)
                            .selected(self.right)
                            .on_select(move |ix, _, cx| {
                                let _ = on_right.update(cx, |view, cx| {
                                    view.right = ix;
                                    cx.notify();
                                });
                            }),
                    )
                    .child(switch(
                        "compare-all",
                        "All rows, not only the loaded ones",
                        self.all,
                        set(|v, on| v.all = on),
                    ))
                    .child(button),
            )
            .child(
                line()
                    .child(field("Key", &self.keys, 150.0, cx))
                    .child(field("Pairs", &self.pairs, 170.0, cx))
                    .child(field("Leave out", &self.skip, 150.0, cx))
                    .child(field("Tolerance", &self.tolerance, 60.0, cx)),
            )
            .child(
                line()
                    .child(switch("compare-null", "NULL is the same as empty", self.rules.null_is_empty, {
                        set(|v, on| v.rules.null_is_empty = on)
                    }))
                    .child(switch("compare-case", "Ignore upper and lower case", self.rules.ignore_case, {
                        set(|v, on| v.rules.ignore_case = on)
                    }))
                    .child(switch("compare-space", "Ignore space around text", self.rules.ignore_space, {
                        set(|v, on| v.rules.ignore_space = on)
                    })),
            );
        let summary = self.answer.as_ref().map(|answer| {
            let found = &answer.found;
            let by_rule = match found.same_by_rule {
                0 => String::new(),
                count => format!(" ({count} written differently)"),
            };
            let repeated = (found.repeated != (0, 0)).then(|| {
                let (left, right) = found.repeated;
                let text = format!("The key repeats in {left} rows on the left and {right} on the right. They are paired in their order.");
                Banner::new(Status::Warning, text)
            });
            let columns = found.columns.iter().take(8).map(|(name, count)| format!("{name} {count}"));
            let columns = columns.collect::<Vec<_>>().join(", ");
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .p(px(10.0))
                .when(found.is_same(), |d| d.child(Banner::new(Status::Success, "Both sides have the same rows.")))
                .child(
                    line()
                        .child(number(&format!("the same{by_rule}"), found.same, Some(Status::Success)))
                        .child(number("changed", found.changed.len(), Some(Status::Warning)))
                        .child(number("only left", found.only_left.len(), Some(Status::Warning)))
                        .child(number("only right", found.only_right.len(), Some(Status::Warning)))
                        .when(!answer.rows.is_empty(), |d| {
                            d.child(
                                Button::new("compare-save", "Export Differences…")
                                    .outline()
                                    .small()
                                    .on_click(cx.listener(|view, _, window, cx| view.save(window, cx))),
                            )
                        }),
                )
                .when(!columns.is_empty(), |d| d.child(Text::caption(format!("Rows that differ, by column: {columns}"))))
                .child(Text::caption(answer.said.clone()).tone(Tone::Secondary))
                .children(answer.alone.iter().map(|text| Text::caption(text.clone()).tone(Tone::Secondary)))
                .children(repeated)
                .children(self.saved.clone().map(|text| Text::caption(text).tone(Tone::Success)))
        });
        let result = div()
            .size_full()
            .flex()
            .flex_col()
            .when(self.job.is_some(), |d| {
                d.child(div().p(px(12.0)).child(Text::new(format!("{} rows are read…", self.progress))))
            })
            .children(self.error.clone().map(|error| div().p(px(12.0)).child(Banner::new(Status::Danger, error))))
            .children(summary)
            .when(self.answer.as_ref().is_some_and(|answer| !answer.rows.is_empty()), |d| {
                d.child(div().flex_1().min_h_0().child(render_result_table(&self.table)))
            });
        page(ToolKind::Compare, "What differs between two sets of rows. Nothing is changed", settings, result, cx)
    }
}
