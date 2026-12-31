//! Shows what the values of a table or a query result look like.

use gpui_kit::component::input::InputState;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::{AnyElement, Context, Entity, Render, Subscription, Window, div, prelude::*, px};
use prism_ui::prelude::*;
use serde_json::Value;

use super::{Job, Source, Tool, ToolKind, ToolPlace, bar, field, line, page, switch};
use crate::app::profile::{Basis, ColumnProfile, Relation, profile_on_server, profile_rows, relation_of_query};
use crate::app::query_ops::empty_query_result;
use crate::app::search::is_meant;
use crate::app::{TablePageQuery, fetch_table_page, get_columns};
use crate::features::data_grid::GridTableDelegate;
use crate::features::data_grid::selection::{new_table, render_result_table};

const HEADINGS: [&str; 14] = [
    "Column",
    "Type",
    "Rows",
    "NULL",
    "NULL %",
    "Different",
    "Duplicates",
    "Min",
    "Max",
    "Average",
    "Sum",
    "Shortest",
    "Average Length",
    "Longest",
];

pub struct ProfileView {
    place: ToolPlace,
    columns: Entity<InputState>,
    sample: Entity<InputState>,
    all_rows: bool,
    found: Vec<ColumnProfile>,
    basis: Option<Basis>,
    rows: u64,
    table: Entity<TableState<GridTableDelegate>>,
    chosen: usize,
    job: Option<Job>,
    error: Option<String>,
    _open: Subscription,
}

impl Tool for ProfileView {}

/// What a finished piece of work brings back.
struct Read {
    basis: Basis,
    rows: u64,
    found: Vec<ColumnProfile>,
}

impl ProfileView {
    pub fn new(place: ToolPlace, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let columns = cx.new(|cx| InputState::new(window, cx).placeholder("All columns, or: price, date_*"));
        let sample = cx.new(|cx| InputState::new(window, cx).default_value("10000"));
        let result = dbx_core::db::QueryResult { columns: HEADINGS.map(String::from).to_vec(), ..empty_query_result() };
        let mut delegate = GridTableDelegate::from_result(&result);
        delegate.plain_menu = true;
        delegate.frozen_columns = 1;
        let table = new_table(delegate, window, cx);
        let open = cx.subscribe(&table, |this, table, event: &TableEvent, cx| {
            if let TableEvent::SelectCell(row, _) | TableEvent::SelectRow(row) = event {
                let name = table.read(cx).delegate().rows.get(*row).and_then(|row| row.first()?.as_str());
                if let Some(at) = name.and_then(|name| this.found.iter().position(|column| column.name == name)) {
                    this.chosen = at;
                    cx.notify();
                }
            }
        });
        let mut this = Self {
            place,
            columns,
            sample,
            all_rows: false,
            found: Vec::new(),
            basis: None,
            rows: 0,
            table,
            chosen: 0,
            job: None,
            error: None,
            _open: open,
        };
        // What is loaded costs the server nothing.
        if matches!(this.place.source, Source::Query { .. }) {
            this.start(window, cx);
        }
        this
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        let wanted = self.columns.read(cx).value().to_string();
        let meant = move |name: &str| wanted.trim().is_empty() || is_meant(name, &wanted);
        let Some(cfg) = self.place.config.clone() else { return };
        let (database, schema) = (self.place.database.clone(), self.place.schema.clone());
        if let (Source::Query { block, cut, .. }, false) = (&self.place.source, self.all_rows) {
            let mut found = profile_rows(&block.columns, &block.types, &block.rows);
            found.retain(|column| meant(&column.name));
            let read = Read { basis: Basis::Loaded(*cut), rows: block.rows.len() as u64, found };
            self.take(read, cx);
            return;
        }
        let limit = self.sample.read(cx).value().trim().replace(['_', ',', ' '], "").parse::<usize>();
        let Some(limit) = limit.ok().filter(|limit| (1..=1_000_000).contains(limit)) else {
            self.error = Some("Enter how many rows to read, from 1 to 1000000.".into());
            cx.notify();
            return;
        };
        let (source, all_rows) = (self.place.source.clone(), self.all_rows);
        self.found.clear();
        self.basis = None;
        self.show(cx);
        self.job = Some(Job::start(
            window,
            cx,
            move |state, events, cancel| async move {
                let (from, filter, types) = match &source {
                    Source::None => return Err("There are no rows to look at.".to_string()),
                    Source::Table { name, filter, .. } => {
                        let (id, database, schema) = (cfg.id.clone(), database.clone(), schema.clone());
                        if !all_rows {
                            let page = TablePageQuery {
                                db_type: Some(cfg.db_type),
                                driver_profile: cfg.driver_profile.clone(),
                                database,
                                schema,
                                table: name.clone(),
                                where_clause: Some(filter.clone()),
                                // One more tells whether there are others.
                                limit: limit + 1,
                                ..Default::default()
                            };
                            let mut read = fetch_table_page(state, id, page, cancel).await?;
                            let more = read.rows.len() > limit || read.truncated;
                            read.rows.truncate(limit);
                            let mut found = profile_rows(&read.columns, &read.column_types, &read.rows);
                            found.retain(|column| meant(&column.name));
                            let basis = if more { Basis::Sample(read.rows.len()) } else { Basis::AllRead };
                            return Ok(Read { basis, rows: read.rows.len() as u64, found });
                        }
                        let columns = get_columns(state.clone(), id, database, schema.clone(), name.clone()).await?;
                        let schema = Some(schema.as_str()).filter(|schema| !schema.is_empty());
                        let from = dbx_sql::sql_dialect::qualified_table_name(Some(cfg.db_type), schema, name);
                        let types: Vec<_> = columns.into_iter().map(|c| (c.name, c.data_type)).collect();
                        (from, filter.clone(), types)
                    }
                    Source::Query { sql, block, .. } => {
                        let from = sql.as_deref().and_then(|sql| relation_of_query(sql, cfg.db_type));
                        let from = from.ok_or("Only one statement that reads can be counted by the database.")?;
                        (from, String::new(), block.columns.iter().cloned().zip(block.types.iter().cloned()).collect())
                    }
                };
                let types = types.into_iter().filter(|(name, _)| meant(name)).collect();
                let relation = Relation { database, schema, from, filter };
                let rows = profile_on_server(state, cfg, relation, types, events, cancel).await?;
                Ok(Read { basis: Basis::Exact, rows, found: Vec::new() })
            },
            |this: &mut Self, columns, _, cx| {
                this.found.extend(columns);
                this.show(cx);
            },
            |this, result, _, cx| {
                this.job = None;
                match result {
                    Ok(read) => this.take(read, cx),
                    Err(error) => {
                        this.error = Some(error);
                        cx.notify();
                    }
                }
            },
        ));
        cx.notify();
    }

    fn take(&mut self, read: Read, cx: &mut Context<Self>) {
        if !read.found.is_empty() {
            self.found = read.found;
        }
        self.chosen = self.chosen.min(self.found.len().saturating_sub(1));
        self.basis = Some(read.basis);
        self.rows = read.rows;
        self.show(cx);
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let number = |number: u64| Value::from(number);
        let text = |text: Option<String>| text.map_or(Value::Null, Value::String);
        let rows = self.found.iter().map(|column| {
            let share = if column.rows == 0 { 0.0 } else { column.nulls as f64 * 100.0 / column.rows as f64 };
            let lengths = column.lengths.clone();
            vec![
                Value::String(column.name.clone()),
                Value::String(column.data_type.clone()),
                number(column.rows),
                number(column.nulls),
                Value::String(format!("{share:.1}")),
                column.distinct.map_or(Value::Null, number),
                column.duplicates().map_or(Value::Null, number),
                text(column.least.clone()),
                text(column.greatest.clone()),
                text(column.average.as_ref().map(ToString::to_string)),
                text(column.sum.as_ref().map(ToString::to_string)),
                lengths.as_ref().map_or(Value::Null, |lengths| number(lengths.0)),
                text(lengths.as_ref().map(|lengths| lengths.1.clone())),
                lengths.as_ref().map_or(Value::Null, |lengths| number(lengths.2)),
            ]
        });
        let result = dbx_core::db::QueryResult {
            columns: HEADINGS.map(String::from).to_vec(),
            column_types: vec![String::new(); HEADINGS.len()],
            rows: rows.collect(),
            ..empty_query_result()
        };
        self.table.update(cx, |table, cx| {
            table.delegate_mut().update_result(&result);
            table.refresh(cx);
        });
        cx.notify();
    }

    fn details(&self, cx: &Context<Self>) -> AnyElement {
        let Some(column) = self.found.get(self.chosen) else {
            return EmptyState::new(IconName::ChartBar, "Nothing looked at yet").into_any_element();
        };
        let filled = (column.rows - column.nulls).max(1) as f32;
        let most = column.histogram.iter().map(|bucket| bucket.count).max().unwrap_or(1).max(1) as f32;
        let share = |count: u64| format!("{count} · {:.1} %", count as f32 * 100.0 / filled);
        let frequent = column
            .frequent
            .iter()
            .map(|(value, count)| bar(value.replace('\n', " "), *count as f32 / filled, share(*count), cx));
        let histogram = column.histogram.iter().map(|bucket| {
            let label = format!("{} – {}", bucket.from.rounded(4), bucket.to.rounded(4));
            bar(label, bucket.count as f32 / most, share(bucket.count), cx)
        });
        div()
            .id("profile-details")
            .size_full()
            .overflow_y_scrollbar()
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(Text::headline(column.name.clone()))
            .children(column.problem.clone().map(|problem| Banner::new(Status::Warning, problem)))
            .when(!column.histogram.is_empty(), |d| {
                d.child(Text::caption("Distribution").tone(Tone::Secondary)).children(histogram)
            })
            .when(!column.frequent.is_empty(), |d| {
                d.child(Text::caption("Most frequent values").tone(Tone::Secondary)).children(frequent)
            })
            .into_any_element()
    }
}

impl Render for ProfileView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let is_query = matches!(self.place.source, Source::Query { .. });
        let what = match &self.place.source {
            Source::Table { name, filter, .. } if filter.is_empty() => name.clone(),
            Source::Table { name, filter, .. } => format!("{name} where {filter}"),
            Source::Query { title, .. } => format!("The result of {title}"),
            Source::None => String::new(),
        };
        let button = if self.job.is_some() {
            Button::new("profile-stop", "Stop").outline().small().on_click(cx.listener(|view, _, _, _| {
                if let Some(job) = &view.job {
                    job.cancel();
                }
            }))
        } else {
            Button::new("profile-start", "Analyze")
                .primary()
                .small()
                .on_click(cx.listener(|view, _, window, cx| view.start(window, cx)))
        };
        let said = match (&self.basis, self.job.is_some()) {
            (_, true) => format!("Reading… {} columns are done", self.found.len()),
            (Some(basis), _) => basis.text(self.rows),
            (None, _) if self.all_rows => "The database reads every row. On a large table this takes long.".into(),
            (None, _) => "Reads the first rows and counts them here.".into(),
        };
        let settings = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(Text::caption(what).truncate())
            .child(
                line()
                    .child(field("Columns", &self.columns, 230.0, cx))
                    .child(switch(
                        "profile-all",
                        "All rows, counted by the database",
                        self.all_rows,
                        move |on, _, cx| {
                            let _ = this.update(cx, |view, cx| {
                                view.all_rows = on;
                                cx.notify();
                            });
                        },
                    ))
                    .when(!self.all_rows && !is_query, |d| d.child(field("Rows to read", &self.sample, 90.0, cx)))
                    .child(button),
            )
            .child(Text::caption(said).tone(Tone::Secondary))
            .children(self.error.clone().map(|error| Banner::new(Status::Danger, error)));
        let result = h_resizable("profile-split")
            .child(resizable_panel().child(render_result_table(&self.table)))
            .child(resizable_panel().size(px(420.0)).child(self.details(cx)));
        page(ToolKind::Profile, "Counts, ends, frequent values and their distribution", settings, result, cx)
    }
}
