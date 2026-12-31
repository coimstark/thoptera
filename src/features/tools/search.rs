//! Finds objects, columns, comments, definitions, saved queries and values.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::{Context, Entity, Render, Subscription, Window, div, prelude::*, px};
use prism_ui::prelude::*;
use serde_json::Value;

use super::{Job, Tool, ToolKind, ToolPlace, field, line, page, problems, switch};
use crate::app::query_ops::empty_query_result;
use crate::app::search::{Hit, Part, SearchEvent, SearchRequest, search};
use crate::features::data_grid::GridTableDelegate;
use crate::features::data_grid::selection::{new_table, render_result_table};

pub struct SearchView {
    place: ToolPlace,
    text: Entity<InputState>,
    schema: Entity<InputState>,
    tables: Entity<InputState>,
    parts: Vec<Part>,
    everywhere: bool,
    hits: Vec<Hit>,
    table: Entity<TableState<GridTableDelegate>>,
    job: Option<Job>,
    at: SharedString,
    problems: Vec<String>,
    /// Said once a search is over.
    outcome: Option<String>,
    _subs: Vec<Subscription>,
}

impl Tool for SearchView {}

impl SearchView {
    pub fn new(place: ToolPlace, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = cx.new(|cx| InputState::new(window, cx).placeholder("Text to find"));
        let schema =
            cx.new(|cx| InputState::new(window, cx).placeholder("All schemas").default_value(place.schema.clone()));
        let tables = cx.new(|cx| InputState::new(window, cx).placeholder("orders, log_*"));
        let columns = ["Found in", "Kind", "Object", "Detail", "Schema", "Connection"].map(String::from).to_vec();
        let mut delegate =
            GridTableDelegate::from_result(&dbx_core::db::QueryResult { columns, ..empty_query_result() });
        delegate.plain_menu = true;
        let table = new_table(delegate, window, cx);
        let enter = cx.subscribe_in(&text, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.start(window, cx);
            }
        });
        let open = cx.subscribe_in(&table, window, |this, table, event: &TableEvent, window, cx| {
            if let TableEvent::DoubleClickedCell(row, _) | TableEvent::DoubleClickedRow(row) = event {
                let number = table.read(cx).delegate().rows.get(*row).and_then(|row| row.last()?.as_u64());
                if let Some(hit) = number.and_then(|number| this.hits.get(usize::try_from(number).ok()?)).cloned() {
                    this.go_to(hit, window, cx);
                }
            }
        });
        text.update(cx, |text, cx| text.focus(window, cx));
        Self {
            place,
            text,
            schema,
            tables,
            parts: vec![Part::Names, Part::Columns, Part::Comments, Part::SavedQueries],
            everywhere: false,
            hits: Vec::new(),
            table,
            job: None,
            at: SharedString::default(),
            problems: Vec::new(),
            outcome: None,
            _subs: vec![enter, open],
        }
    }

    /// Searches at once for where `name` is used.
    pub fn for_usages(place: ToolPlace, name: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut view = Self::new(place, window, cx);
        view.parts = vec![Part::Names, Part::Columns, Part::Keys, Part::Definitions, Part::SavedQueries];
        view.text.update(cx, |text, cx| text.set_value(name.to_string(), window, cx));
        view.start(window, cx);
        view
    }

    fn go_to(&self, hit: Hit, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.place.workspace.update(cx, |ws, cx| ws.open_found(hit, window, cx));
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(own) = self.place.config.clone() else { return };
        let mut connections = vec![(own.clone(), self.place.database.clone())];
        if self.everywhere
            && let Some(ws) = self.place.workspace.upgrade()
        {
            let ws = ws.read(cx);
            let others = ws.connections.iter().filter(|cfg| cfg.id != own.id && ws.connected_ids.contains(&cfg.id));
            connections.extend(others.map(|cfg| (cfg.clone(), cfg.database.clone().unwrap_or_default())));
        }
        let request = SearchRequest {
            text: self.text.read(cx).value().to_string(),
            parts: self.parts.clone(),
            connections,
            schema: self.schema.read(cx).value().to_string(),
            tables: self.tables.read(cx).value().to_string(),
            rows_per_table: 50,
        };
        self.problems.clear();
        self.outcome = None;
        if request.parts.contains(&Part::Values) && request.tables.trim().is_empty() {
            // Values are only read where a person says so: this can be a lot of work for a server.
            self.outcome = Some("Name the tables whose values are to be searched, or enter * for all of them.".into());
            cx.notify();
            return;
        }
        self.hits.clear();
        self.show(window, cx);
        self.job = Some(Job::start(
            window,
            cx,
            move |state, events, cancel| search(state, request, events, cancel),
            |this: &mut Self, events, window, cx| {
                let before = this.hits.len();
                for event in events {
                    match event {
                        SearchEvent::Hit(hit) => this.hits.push(*hit),
                        SearchEvent::At(at) => this.at = at.into(),
                        SearchEvent::Problem(problem) => this.problems.push(problem),
                    }
                }
                if this.hits.len() != before {
                    this.show(window, cx);
                }
                cx.notify();
            },
            |this, result, _, cx| {
                this.job = None;
                let found = format!("{} found", this.hits.len());
                this.outcome = Some(match result {
                    Ok(()) => found,
                    Err(problem) => format!("{problem}. {found} until then."),
                });
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn show(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let row = |(number, hit): (usize, &Hit)| {
            let schema = [hit.place.database.as_str(), hit.place.schema.as_str()];
            let schema: Vec<_> = schema.into_iter().filter(|name| !name.is_empty()).collect();
            let texts = [
                hit.found_in,
                &hit.object.kind.to_lowercase(),
                &hit.object.name,
                &hit.detail,
                &schema.join("."),
                &hit.connection,
            ]
            .map(|text| Value::String(text.to_string()));
            // The number of the hit is not a column of the table: sorting moves rows.
            texts.into_iter().chain([Value::from(number)]).collect::<Vec<_>>()
        };
        let rows: Vec<_> = self.hits.iter().enumerate().map(row).collect();
        self.table.update(cx, |table, cx| {
            let del = table.delegate_mut();
            let columns = del.columns.clone();
            let types = vec![String::new(); columns.len()];
            del.update_result(&dbx_core::db::QueryResult {
                columns,
                column_types: types,
                rows,
                ..empty_query_result()
            });
            table.refresh(cx);
        });
    }
}

impl Render for SearchView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.job.is_some();
        let this = cx.entity().downgrade();
        let parts = Part::ALL.map(|(part, label)| {
            let this = this.clone();
            switch(label, label, self.parts.contains(&part), move |on, _, cx| {
                let _ = this.update(cx, |view, cx| {
                    view.parts.retain(|known| *known != part);
                    if on {
                        view.parts.push(part);
                    }
                    cx.notify();
                });
            })
        });
        let everywhere = switch("search-everywhere", "All open connections", self.everywhere, {
            let this = this.clone();
            move |on, _, cx| {
                let _ = this.update(cx, |view, cx| {
                    view.everywhere = on;
                    cx.notify();
                });
            }
        });
        let button = if running {
            Button::new("search-stop", "Stop").outline().small().on_click(cx.listener(|view, _, _, cx| {
                if let Some(job) = &view.job {
                    job.cancel();
                }
                cx.notify();
            }))
        } else {
            Button::new("search-start", "Find")
                .primary()
                .small()
                .on_click(cx.listener(|view, _, window, cx| view.start(window, cx)))
        };
        let said = match (&self.outcome, running) {
            (_, true) => format!("{} found · {}", self.hits.len(), self.at),
            (Some(outcome), _) => outcome.clone(),
            (None, _) => "Double-click a result to go there.".into(),
        };
        let settings = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                line()
                    .child(field("Find", &self.text, 260.0, cx))
                    .child(field("Schema", &self.schema, 150.0, cx))
                    .child(everywhere)
                    .child(button),
            )
            .child(line().children(parts))
            .when(self.parts.contains(&Part::Values), |d| {
                d.child(
                    line()
                        .child(field("Tables to read", &self.tables, 260.0, cx))
                        .child(Text::caption("Reads the rows of these tables on the server.").tone(Tone::Secondary)),
                )
            })
            .child(Text::caption(said).tone(Tone::Secondary));
        let result = div()
            .size_full()
            .flex()
            .flex_col()
            .children(problems(&self.problems, cx))
            .child(div().flex_1().min_h_0().child(render_result_table(&self.table)));
        page(ToolKind::Search, "Names, columns, comments, definitions, saved queries and values", settings, result, cx)
    }
}
