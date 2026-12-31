//! Fills a table with made rows.

use dbx_core::table_import::TableImportSummary;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::table::TableState;
use gpui_kit::{Context, Entity, Render, Window, div, prelude::*, px};
use prism_ui::prelude::*;
use serde_json::Value;

use super::{Job, Source, Tool, ToolKind, ToolPlace, field, line, page, problems, switch};
use crate::app::catalog::Place;
use crate::app::generate::{
    ColumnRule, EXAMPLES, Make, Parents, Recipe, make_rows, read_parents, recipe, write_generated,
};
use crate::app::query_ops::empty_query_result;
use crate::components::confirm_destructive_sql;
use crate::features::data_grid::GridTableDelegate;
use crate::features::data_grid::selection::{new_table, render_result_table};

const MOST_ROWS: u64 = 5_000_000;
const SHOWN: u64 = 50;

struct Line {
    rule: ColumnRule,
    text: Entity<InputState>,
    nulls: Entity<InputState>,
}

pub struct GenerateView {
    place: ToolPlace,
    table: Entity<InputState>,
    count: Entity<InputState>,
    seed: Entity<InputState>,
    /// The table that the rules belong to.
    of: String,
    recipe: Option<Recipe>,
    lines: Vec<Line>,
    preview: Entity<TableState<GridTableDelegate>>,
    shows: bool,
    job: Option<Job>,
    writing: bool,
    written: u64,
    said: Option<String>,
    done: Option<TableImportSummary>,
    error: Option<String>,
}

impl Tool for GenerateView {
    fn busy(&self) -> Option<&'static str> {
        self.job.as_ref().filter(|_| self.writing).map(|_| "rows that are being written")
    }
}

/// What was made, or what is wrong.
type Made = (Vec<String>, Vec<Vec<Value>>);

impl GenerateView {
    pub fn new(place: ToolPlace, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = |hint: &'static str, value: String| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(value))
        };
        let name = match &place.source {
            Source::Table { name, .. } => name.clone(),
            _ => String::new(),
        };
        let table = input("Table", name.clone());
        let count = input("100", "100".into());
        let seed = input("1", "1".into());
        let mut delegate = GridTableDelegate::from_result(&empty_query_result());
        delegate.plain_menu = true;
        let preview = new_table(delegate, window, cx);
        let mut view = Self {
            place,
            table,
            count,
            seed,
            of: String::new(),
            recipe: None,
            lines: Vec::new(),
            preview,
            shows: false,
            job: None,
            writing: false,
            written: 0,
            said: None,
            done: None,
            error: None,
        };
        if !name.is_empty() {
            view.read(window, cx);
        }
        view
    }

    fn at(&self) -> Place {
        Place { database: self.place.database.clone(), schema: self.place.schema.clone() }
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let table = self.table.read(cx).value().trim().to_string();
        let Some(config) = self.place.config.clone().filter(|_| !table.is_empty()) else { return };
        (self.error, self.done, self.said, self.recipe, self.shows) = (None, None, None, None, false);
        self.lines.clear();
        let (place, name) = (self.at(), table.clone());
        self.job = Some(Job::start(
            window,
            cx,
            move |state, _: futures::channel::mpsc::UnboundedSender<()>, _| async move {
                crate::app::connect_connection(state.clone(), config.clone()).await?;
                recipe(&state, &config, &place, &name).await
            },
            |_, _, _, _| {},
            move |this: &mut Self, result, window, cx| {
                this.job = None;
                match result {
                    Ok(recipe) => {
                        this.of = table;
                        this.take(recipe, window, cx);
                    }
                    Err(problem) => this.error = Some(problem),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn take(&mut self, recipe: Recipe, window: &mut Window, cx: &mut Context<Self>) {
        let mut input = |value: String| cx.new(|cx| InputState::new(window, cx).default_value(value));
        let lines = recipe.rules.iter().map(|rule| Line {
            rule: rule.clone(),
            text: input(rule.make.to_string()),
            nulls: input(rule.nulls.to_string()),
        });
        self.lines = lines.collect();
        self.recipe = Some(recipe);
    }

    /// The recipe with the rules as they are written now, the seed and the number of rows.
    fn wanted(&self, cx: &Context<Self>) -> Result<(Recipe, u64, u64), String> {
        let recipe = self.recipe.clone().ok_or("Read a table first.")?;
        let rules = self.lines.iter().map(|line| {
            let of = |problem: String| format!("{}: {problem}", line.rule.column);
            let nulls = line.nulls.read(cx).value().trim().to_string();
            let nulls = if nulls.is_empty() { Ok(0) } else { nulls.parse::<u8>().map_err(|_| nulls) };
            let nulls = nulls.ok().filter(|share| *share <= 100).ok_or(of("NULL is a share from 0 to 100.".into()))?;
            Ok(ColumnRule { make: Make::parse(&line.text.read(cx).value()).map_err(of)?, nulls, ..line.rule.clone() })
        });
        let rules = rules.collect::<Result<Vec<_>, String>>()?;
        let number = |input: &Entity<InputState>, what: &str| {
            let text = input.read(cx).value().replace([',', '_', ' '], "");
            text.parse::<u64>().map_err(|_| format!("{what} is a whole number."))
        };
        let count = number(&self.count, "The number of rows")?;
        if !(1..=MOST_ROWS).contains(&count) {
            return Err(format!("From 1 to {MOST_ROWS} rows at once."));
        }
        Ok((Recipe { rules, ..recipe }, number(&self.seed, "The seed")?, count))
    }

    /// Makes the rows without writing them: some to look at, or all to see whether it works.
    fn make(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        (self.error, self.done, self.said) = (None, None, None);
        let (recipe, seed, count) = match self.wanted(cx) {
            Ok(wanted) => wanted,
            Err(problem) => {
                self.error = Some(problem);
                return cx.notify();
            }
        };
        let Some(config) = self.place.config.clone() else { return };
        let place = self.at();
        let making = if all { count } else { count.min(SHOWN) };
        self.job = Some(Job::start(
            window,
            cx,
            move |state, _: futures::channel::mpsc::UnboundedSender<()>, cancel| async move {
                let parents: Parents = read_parents(&state, &config, &place, &recipe, &cancel).await?;
                let work = move || -> Result<Made, String> {
                    let mut shown = Vec::new();
                    let columns = make_rows(&recipe, &parents, seed, making, |row, values| {
                        if row % 1000 == 0 && cancel.is_cancelled() {
                            return Err("Cancelled".into());
                        }
                        if row < SHOWN {
                            shown.push(values);
                        }
                        Ok(())
                    })?;
                    Ok((columns, shown))
                };
                tokio::task::spawn_blocking(work).await.map_err(|error| error.to_string())?
            },
            |_, _, _, _| {},
            move |this: &mut Self, result, _, cx| {
                this.job = None;
                match result {
                    Ok((columns, rows)) => {
                        this.said = Some(match all {
                            true => format!("Dry run: all {count} rows can be made. Nothing was written."),
                            false => format!("The first {} of {count} rows. Nothing was written.", rows.len()),
                        });
                        let result = dbx_core::db::QueryResult {
                            column_types: vec![String::new(); columns.len()],
                            columns,
                            rows,
                            ..empty_query_result()
                        };
                        this.shows = true;
                        this.preview.update(cx, |table, cx| {
                            table.delegate_mut().update_result(&result);
                            table.refresh(cx);
                        });
                    }
                    Err(problem) => this.error = Some(problem),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        let Some(config) = self.place.config.clone() else { return };
        let wanted = match self.wanted(cx) {
            Ok(_) if config.read_only => Err("The connection is read-only.".into()),
            wanted => wanted,
        };
        let (_, _, count) = match wanted {
            Ok(wanted) => wanted,
            Err(problem) => {
                self.error = Some(problem);
                return cx.notify();
            }
        };
        let production = if config.is_production { ", which is marked as production" } else { "" };
        let summary = format!(
            "{count} made rows are added to {} on {}{production}. The rows that are there stay as they are.",
            self.of, config.name
        );
        let this = cx.entity().downgrade();
        confirm_destructive_sql(window, cx, "Write made rows?", summary, "Write Rows", move |window, cx| {
            let _ = this.update(cx, |this, cx| this.write(window, cx));
        });
    }

    fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Ok((recipe, seed, count)), Some(config)) = (self.wanted(cx), self.place.config.clone()) else { return };
        (self.done, self.said, self.written, self.writing) = (None, None, 0, true);
        let (place, table) = (self.at(), self.of.clone());
        self.job = Some(Job::start(
            window,
            cx,
            move |state, events, cancel| async move {
                let report = move |rows| drop(events.unbounded_send(rows));
                write_generated(state, config, place, table, recipe, seed, count, report, cancel).await
            },
            |this: &mut Self, rows, _, cx| {
                this.written = rows.last().copied().unwrap_or(this.written);
                cx.notify();
            },
            |this, result, _, cx| {
                (this.job, this.writing) = (None, false);
                match result {
                    Ok(done) => this.done = Some(done),
                    // Groups of rows are written one after the other, and each stays.
                    Err(problem) if this.written > 0 => {
                        let rows = this.written;
                        this.error =
                            Some(format!("{problem} At least {rows} rows were written before and are still there."));
                    }
                    Err(problem) => this.error = Some(problem),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn rules(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let cell = |width: f32| div().w(px(width)).flex_shrink_0();
        let kind_of = |text: &str| {
            let word = |text: &str| text.split_whitespace().next().unwrap_or_default().to_lowercase();
            let exact = EXAMPLES.iter().position(|(_, example)| example.eq_ignore_ascii_case(text.trim()));
            exact.or_else(|| EXAMPLES.iter().rposition(|(_, example)| word(example) == word(text)))
        };
        let rows = self.lines.iter().enumerate().map(|(ix, line)| {
            let this = cx.entity().downgrade();
            let on_unique = this.clone();
            let input = line.text.clone();
            let text = input.read(cx).value().to_string();
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(cell(150.0).child(Text::caption(line.rule.column.clone()).truncate()))
                .child(cell(110.0).child(Text::caption(line.rule.kind.clone()).tone(Tone::Secondary).truncate()))
                .child(
                    cell(170.0).child(
                        Picker::new(("generate-kind", ix), format!("Rule of {}", line.rule.column))
                            .size(ControlSize::Small)
                            .options(EXAMPLES.map(|(name, _)| name))
                            .selected(kind_of(&text).unwrap_or(0))
                            .on_select(move |kind, window, cx| {
                                input.update(cx, |text, cx| text.set_value(EXAMPLES[kind].1, window, cx));
                                let _ = this.update(cx, |_, cx| cx.notify());
                            }),
                    ),
                )
                .child(cell(230.0).child(control_sized(Input::new(&line.text), ControlSize::Small, cx)))
                .child(cell(52.0).child(control_sized(
                    Input::new(&line.nulls).disabled(!line.rule.nullable),
                    ControlSize::Small,
                    cx,
                )))
                .child(switch(("generate-unique", ix), "Unique", line.rule.unique, move |on, _, cx| {
                    let _ = on_unique.update(cx, |view, cx| {
                        view.lines[ix].rule.unique = on;
                        cx.notify();
                    });
                }))
        });
        let rows: Vec<_> = rows.collect();
        let heading = |width: f32, text: &'static str| cell(width).child(Text::caption(text).tone(Tone::Secondary));
        div()
            .id("generate-rules")
            .max_h(px(320.0))
            .overflow_scrollbar()
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(heading(150.0, "Column"))
                    .child(heading(110.0, "Type"))
                    .child(heading(170.0, "Kind"))
                    .child(heading(230.0, "Rule"))
                    .child(heading(52.0, "NULL %")),
            )
            .children(rows)
            .into_any_element()
    }
}

impl Render for GenerateView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = self.recipe.is_some() && self.job.is_none();
        let settings = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                line()
                    .child(field("Table", &self.table, 200.0, cx))
                    .child(
                        Button::new("generate-read", "Propose Rules")
                            .outline()
                            .small()
                            .disabled(self.job.is_some())
                            .on_click(cx.listener(|view, _, window, cx| view.read(window, cx))),
                    )
                    .child(field("Rows", &self.count, 80.0, cx))
                    .child(field("Seed", &self.seed, 70.0, cx))
                    .child(
                        Button::new("generate-preview", "Preview")
                            .outline()
                            .small()
                            .disabled(!ready)
                            .on_click(cx.listener(|view, _, window, cx| view.make(false, window, cx))),
                    )
                    .child(
                        Button::new("generate-dry", "Dry Run")
                            .outline()
                            .small()
                            .disabled(!ready)
                            .on_click(cx.listener(|view, _, window, cx| view.make(true, window, cx))),
                    )
                    .child(if self.job.is_some() {
                        Button::new("generate-stop", "Cancel").outline().small().on_click(cx.listener(
                            |view, _, _, _| {
                                if let Some(job) = &view.job {
                                    job.cancel();
                                }
                            },
                        ))
                    } else {
                        Button::new("generate-write", "Write Rows…")
                            .primary()
                            .small()
                            .disabled(!ready)
                            .on_click(cx.listener(|view, _, window, cx| view.ask(window, cx)))
                    }),
            )
            .children(
                self.recipe
                    .iter()
                    .flat_map(|recipe| &recipe.notes)
                    .map(|note| Text::caption(note.clone()).tone(Tone::Secondary)),
            );
        let done = self.done.as_ref().map(|done| {
            let text = format!("{} of {} rows were written.", done.rows_imported, done.total_rows);
            let status = if done.rows_failed == 0 { Status::Success } else { Status::Warning };
            div().p(px(12.0)).child(Banner::new(status, text))
        });
        let failures: Vec<String> =
            self.done.iter().flat_map(|done| &done.failures).map(|failure| format!("{failure:?}")).collect();
        let result = div()
            .size_full()
            .flex()
            .flex_col()
            .children(self.error.clone().map(|error| div().p(px(12.0)).child(Banner::new(Status::Danger, error))))
            .when(self.writing, |d| {
                d.child(div().p(px(12.0)).child(Text::new(format!("{} rows are written…", self.written))))
            })
            .children(done)
            .children(problems(&failures, cx))
            .when(!self.lines.is_empty(), |d| d.child(self.rules(cx)))
            .children(self.said.clone().map(|said| div().px(px(12.0)).child(Text::caption(said))))
            .when(self.shows, |d| d.child(div().flex_1().min_h_0().child(render_result_table(&self.preview))));
        page(ToolKind::Generate, "Made rows for tests. The same seed makes the same rows", settings, result, cx)
    }
}
