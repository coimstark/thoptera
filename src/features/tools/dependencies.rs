//! Shows what an object needs, and what needs it.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::{Context, Entity, Render, Subscription, Window, div, prelude::*, px};
use prism_ui::prelude::*;
use serde_json::Value;

use super::{Job, Source, Tool, ToolKind, ToolPlace, field, line, page, problems, switch};
use crate::app::catalog::{CatalogObject, Place};
use crate::app::dependencies::{Direction, Graph, Known, Node, read_graph};
use crate::app::query_ops::empty_query_result;
use crate::app::search::Hit;
use crate::features::data_grid::GridTableDelegate;
use crate::features::data_grid::selection::{new_table, render_result_table};

pub struct DependenciesView {
    place: ToolPlace,
    object: Entity<InputState>,
    direction: Direction,
    indirect: bool,
    graph: Option<Graph>,
    /// The object of each row.
    shown: Vec<Node>,
    table: Entity<TableState<GridTableDelegate>>,
    job: Option<Job>,
    at: String,
    said: Option<String>,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl Tool for DependenciesView {}

impl DependenciesView {
    pub fn new(place: ToolPlace, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = match &place.source {
            Source::Table { name, .. } => name.clone(),
            _ => String::new(),
        };
        let object = cx.new(|cx| {
            InputState::new(window, cx).placeholder("A table, view, routine, … or empty for all").default_value(name)
        });
        let mut delegate = GridTableDelegate::from_result(&empty_query_result());
        delegate.plain_menu = true;
        let table = new_table(delegate, window, cx);
        let typed = cx.subscribe_in(&object, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
                this.show(cx);
            }
        });
        let open = cx.subscribe_in(&table, window, |this, table, event: &TableEvent, window, cx| {
            if let TableEvent::DoubleClickedCell(row, _) | TableEvent::DoubleClickedRow(row) = event {
                let number = table.read(cx).delegate().rows.get(*row).and_then(|row| row.last()?.as_u64());
                let node = number.and_then(|number| this.shown.get(usize::try_from(number).ok()?));
                if let Some(node) = node.cloned() {
                    this.go_to(&node, window, cx);
                }
            }
        });
        let mut view = Self {
            place,
            object,
            direction: Direction::UsedBy,
            indirect: true,
            graph: None,
            shown: Vec::new(),
            table,
            job: None,
            at: String::new(),
            said: None,
            error: None,
            _subs: vec![typed, open],
        };
        view.read(window, cx);
        view
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config) = self.place.config.clone() else { return };
        let place = Place { database: self.place.database.clone(), schema: self.place.schema.clone() };
        (self.graph, self.error) = (None, None);
        self.job = Some(Job::start(
            window,
            cx,
            move |state, events, cancel| async move {
                let report = move |what| drop(events.unbounded_send(what));
                crate::app::connect_connection(state.clone(), config.clone()).await?;
                let place = crate::app::catalog::home_place(&state, &config, place).await?;
                read_graph(&state, &config, &place, report, &cancel).await
            },
            |this: &mut Self, at, _, cx| {
                this.at = at.last().cloned().unwrap_or_default();
                cx.notify();
            },
            |this, result, _, cx| {
                this.job = None;
                match result {
                    Ok(graph) => this.graph = Some(graph),
                    Err(problem) => this.error = Some(problem),
                }
                this.show(cx);
            },
        ));
        cx.notify();
    }

    /// The object that is named, as `name` or `schema.name`.
    fn start(&self, cx: &Context<Self>) -> Result<Option<Node>, String> {
        let wanted = self.object.read(cx).value().trim().to_string();
        let Some(graph) = self.graph.as_ref().filter(|_| !wanted.is_empty()) else { return Ok(None) };
        let (schema, name) = match wanted.rsplit_once('.') {
            Some((schema, name)) => (Some(schema), name),
            None => (None, wanted.as_str()),
        };
        let fits = |node: &&Node| {
            node.name.eq_ignore_ascii_case(name) && schema.is_none_or(|schema| node.schema.eq_ignore_ascii_case(schema))
        };
        let exact = graph.nodes.iter().find(|node| fits(node) && node.name == name && node.kind != "INDEX");
        let node = exact.or_else(|| graph.nodes.iter().find(fits));
        node.cloned().map(Some).ok_or(format!("There is no object called {wanted} here."))
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let start = self.start(cx);
        let Some(graph) = &self.graph else { return };
        let text = |text: &str| Value::String(text.to_string());
        let kind = |node: &Node| text(&node.kind.to_lowercase().replace('_', " "));
        let known = |known: Known| text(if known == Known::Catalog { "catalog" } else { "inferred from its text" });
        let mut shown = Vec::new();
        let (columns, rows): (Vec<&str>, Vec<Vec<Value>>) = match &start {
            Ok(Some(node)) => {
                let reached = graph.reach(node, self.direction, self.indirect);
                let direct = reached.iter().filter(|r| r.level == 1).count();
                let what = if self.direction == Direction::Uses { "needed by" } else { "that need" };
                self.said = Some(format!(
                    "{} direct and {} indirect objects {what} {}.",
                    direct,
                    if self.indirect { (reached.len() - direct).to_string() } else { "uncounted".into() },
                    node.name
                ));
                let row = |(ix, r): (usize, &crate::app::dependencies::Reached)| {
                    let through = if r.level == 1 { "" } else { &r.through.name };
                    vec![
                        Value::from(r.level),
                        text(&r.node.name),
                        kind(&r.node),
                        text(&r.node.schema),
                        text(&r.how),
                        text(through),
                        known(r.known),
                        Value::from(ix),
                    ]
                };
                let rows = reached.iter().enumerate().map(row).collect();
                shown.extend(reached.into_iter().map(|r| r.node));
                (vec!["Level", "Object", "Kind", "Schema", "Relation", "Through", "Known from"], rows)
            }
            Ok(None) => {
                self.said = Some(format!("{} relations between {} objects.", graph.edges.len(), graph.nodes.len()));
                let row = |(ix, edge): (usize, &crate::app::dependencies::Edge)| {
                    vec![
                        text(&edge.from.name),
                        kind(&edge.from),
                        text(&edge.how),
                        text(&edge.to.name),
                        kind(&edge.to),
                        text(&edge.to.schema),
                        known(edge.known),
                        Value::from(ix),
                    ]
                };
                shown.extend(graph.edges.iter().map(|edge| edge.from.clone()));
                let rows = graph.edges.iter().enumerate().map(row).collect();
                (vec!["Object", "Kind", "Relation", "Needs", "Its kind", "Its schema", "Known from"], rows)
            }
            Err(problem) => {
                self.said = Some(problem.clone());
                (vec!["Object"], Vec::new())
            }
        };
        self.shown = shown;
        let result = dbx_core::db::QueryResult {
            columns: columns.iter().map(|name| name.to_string()).collect(),
            column_types: vec![String::new(); columns.len()],
            rows,
            ..empty_query_result()
        };
        self.table.update(cx, |table, cx| {
            table.delegate_mut().update_result(&result);
            table.refresh(cx);
        });
        cx.notify();
    }

    fn go_to(&self, node: &Node, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config) = &self.place.config else { return };
        let schema = if self.place.schema.is_empty() { String::new() } else { node.schema.clone() };
        let hit = Hit {
            connection_id: config.id.clone(),
            connection: config.name.clone(),
            place: Place { database: self.place.database.clone(), schema },
            object: CatalogObject { name: node.name.clone(), kind: node.kind.clone(), ..Default::default() },
            found_in: "Dependencies",
            detail: String::new(),
            filter: None,
            sql: None,
        };
        let _ = self.place.workspace.update(cx, |ws, cx| ws.open_found(hit, window, cx));
    }
}

impl Render for DependenciesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let on_direction = this.clone();
        let button = if self.job.is_some() {
            Button::new("dependencies-stop", "Stop").outline().small().on_click(cx.listener(|view, _, _, _| {
                if let Some(job) = &view.job {
                    job.cancel();
                }
            }))
        } else {
            Button::new("dependencies-read", "Read Again")
                .outline()
                .small()
                .on_click(cx.listener(|view, _, window, cx| view.read(window, cx)))
        };
        let settings = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                line()
                    .child(field("Object", &self.object, 260.0, cx))
                    .child(
                        Picker::new("dependencies-direction", "Show")
                            .size(ControlSize::Small)
                            .options(["What needs it", "What it needs"])
                            .selected(usize::from(self.direction == Direction::Uses))
                            .on_select(move |ix, _, cx| {
                                let _ = on_direction.update(cx, |view, cx| {
                                    view.direction = if ix == 1 { Direction::Uses } else { Direction::UsedBy };
                                    view.show(cx);
                                });
                            }),
                    )
                    .child(switch("dependencies-indirect", "Indirect ones too", self.indirect, move |on, _, cx| {
                        let _ = this.update(cx, |view, cx| {
                            view.indirect = on;
                            view.show(cx);
                        });
                    }))
                    .child(button),
            )
            .child(
                Text::caption(match (&self.job, &self.said) {
                    (Some(_), _) => format!("Reading: {}…", self.at),
                    (None, Some(said)) => format!("{said} Double-click one to open it."),
                    (None, None) => String::new(),
                })
                .tone(Tone::Secondary),
            )
            .child(
                Text::caption("Statements that a routine puts together while it runs cannot be seen here.")
                    .tone(Tone::Secondary),
            );
        let list = self.graph.as_ref().map(|graph| graph.problems.clone()).unwrap_or_default();
        let result = div()
            .size_full()
            .flex()
            .flex_col()
            .children(self.error.clone().map(|error| div().p(px(12.0)).child(Banner::new(Status::Danger, error))))
            .children(problems(&list, cx))
            .when(self.graph.is_some(), |d| d.child(div().flex_1().min_h_0().child(render_result_table(&self.table))));
        page(ToolKind::Dependencies, "What an object needs, and what may break without it", settings, result, cx)
    }
}
