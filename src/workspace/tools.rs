//! Opens the tools of [`crate::features::tools`], and what they lead to.

use gpui_kit::component::table::TableState;
use gpui_kit::{App, Context, Entity, Window, prelude::*};
use prism_ui::prelude::*;
use tokio_util::sync::CancellationToken;

use crate::app::AppServices;
use crate::app::catalog::{CatalogObject, Place, read_source};
use crate::app::profile::relation_of_query;
use crate::app::search::Hit;
use crate::components::toast;
use crate::features::data_grid::{DataGridViewState, GridTableDelegate, ReferencedRow};
use crate::features::query::QueryTabState;
use crate::features::query::completion::Goto;
use crate::features::tools::compare::CompareView;
use crate::features::tools::dependencies::DependenciesView;
use crate::features::tools::dictionary::DictionaryView;
use crate::features::tools::export::ExportView;
use crate::features::tools::generate::GenerateView;
use crate::features::tools::import::ImportView;
use crate::features::tools::profile::ProfileView;
use crate::features::tools::search::SearchView;
use crate::features::tools::{Source, ToolKind, ToolPlace, ToolTab};
use crate::tasks::DbRuntime;

use super::{DocumentTab, ThopteraWorkspace, WorkspaceSurface, succeeded};

fn rows_of_table(grid: &DataGridViewState, cx: &App) -> Source {
    let rows = grid.table_state.read(cx).delegate();
    Source::Table {
        name: grid.table.clone(),
        filter: grid.effective_where_clause(cx),
        key: rows.columns.iter().filter(|name| rows.primary_key_cols.contains(*name)).cloned().collect(),
        block: rows.block_in_use(),
        selected: rows.selected_block().is_some(),
    }
}

/// `number` tells one of several results.
fn rows_of_query(
    query: &QueryTabState,
    table: &Entity<TableState<GridTableDelegate>>,
    number: Option<usize>,
    cx: &App,
) -> Source {
    let rows = table.read(cx).delegate();
    let sql = query.executed_sql.clone().filter(|sql| relation_of_query(sql, query.db_type).is_some());
    let title = query.title.trim_end_matches(".sql").to_string();
    let result = match number {
        Some(number) => query.results.get(number - 1),
        None => query.last_result.as_ref(),
    };
    Source::Query {
        title: number.map_or(title.clone(), |number| format!("{title}, result {number}")),
        sql,
        block: rows.block_in_use(),
        selected: rows.selected_block().is_some(),
        cut: result.is_some_and(|result| result.truncated || result.has_more),
    }
}

impl ThopteraWorkspace {
    /// The schema of the table or query in front, if it has one.
    fn front_schema(&self, cx: &Context<Self>) -> String {
        match self.front_document() {
            Some(DocumentTab::DataGrid(grid)) => grid.read(cx).schema.clone(),
            Some(DocumentTab::Structure(structure)) => structure.read(cx).schema.clone(),
            Some(DocumentTab::Query(query)) => query.read(cx).schema.clone(),
            _ => String::new(),
        }
    }

    /// The rows of the table or query result in front.
    fn front_rows(&self, cx: &Context<Self>) -> Source {
        match self.front_document() {
            Some(DocumentTab::DataGrid(grid)) => rows_of_table(grid.read(cx), cx),
            Some(DocumentTab::Query(query)) => {
                let query = query.read(cx);
                query.result_table.as_ref().map_or(Source::None, |table| rows_of_query(query, table, None, cx))
            }
            _ => Source::None,
        }
    }

    /// Every table and every query result that is open, with its connection.
    pub fn open_rows(&self, cx: &Context<Self>) -> Vec<ToolPlace> {
        let mut out = Vec::new();
        for tab in &self.tabs {
            let (id, database, schema, sources) = match tab {
                DocumentTab::DataGrid(grid) => {
                    let grid = grid.read(cx);
                    let rows = vec![rows_of_table(grid, cx)];
                    (Some(grid.connection_id.clone()), grid.database.clone(), grid.schema.clone(), rows)
                }
                DocumentTab::Query(query) => {
                    let query = query.read(cx);
                    let several = query.result_tables.iter().flatten().count() > 1;
                    let tables = query.result_tables.iter().enumerate();
                    let tables = tables.filter_map(|(ix, table)| Some((several.then_some(ix + 1), table.as_ref()?)));
                    let rows = tables.map(|(number, table)| rows_of_query(query, table, number, cx)).collect();
                    (query.connection_id.clone(), query.database.clone(), query.schema.clone(), rows)
                }
                _ => continue,
            };
            let config = id.and_then(|id| self.connections.iter().find(|cfg| cfg.id == id));
            for source in sources {
                let (database, schema) = (database.clone(), schema.clone());
                let workspace = cx.weak_entity();
                out.push(ToolPlace { config: config.cloned(), database, schema, source, workspace });
            }
        }
        out
    }

    pub fn tool_place(&self, cx: &Context<Self>) -> ToolPlace {
        ToolPlace {
            config: self.active_document_connection(cx).cloned(),
            database: self.active_document_database(cx).unwrap_or_default(),
            schema: self.front_schema(cx),
            source: self.front_rows(cx),
            workspace: cx.weak_entity(),
        }
    }

    pub fn open_tool(&mut self, kind: ToolKind, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.tool_place(cx);
        let connected = place.config.as_ref().is_some_and(|cfg| self.connected_ids.contains(&cfg.id));
        if kind.needs_connection() && !connected {
            toast(window, cx, Status::Info, "Open a connection first", None);
            return;
        }
        if kind.is_about_rows() && matches!(place.source, Source::None) {
            let detail = "Open a table, or run a query, and choose this again.";
            toast(window, cx, Status::Info, "There are no rows in front", Some(detail.into()));
            return;
        }
        let id = place.config.as_ref().map(|cfg| cfg.id.clone());
        let open = self.tabs.iter().position(|tab| {
            matches!(tab, DocumentTab::Tool(tool)
                if !kind.is_about_rows() && tool.kind == kind && tool.connection_id == id && tool.database == place.database)
        });
        match open {
            Some(ix) => self.active_tab = ix,
            None => {
                let tab = match kind {
                    ToolKind::Search => {
                        ToolTab::new(kind, &place, cx.new(|cx| SearchView::new(place.clone(), window, cx)))
                    }
                    ToolKind::Export => {
                        ToolTab::new(kind, &place, cx.new(|cx| ExportView::new(place.clone(), window, cx)))
                    }
                    ToolKind::Import => {
                        ToolTab::new(kind, &place, cx.new(|cx| ImportView::new(place.clone(), window, cx)))
                    }
                    ToolKind::Compare => {
                        let others = self.open_rows(cx);
                        let view = cx.new(|cx| CompareView::new(place.clone(), others, window, cx));
                        ToolTab::new(kind, &place, view)
                    }
                    ToolKind::Dependencies => {
                        ToolTab::new(kind, &place, cx.new(|cx| DependenciesView::new(place.clone(), window, cx)))
                    }
                    ToolKind::Dictionary => {
                        ToolTab::new(kind, &place, cx.new(|cx| DictionaryView::new(place.clone(), window, cx)))
                    }
                    ToolKind::Generate => {
                        ToolTab::new(kind, &place, cx.new(|cx| GenerateView::new(place.clone(), window, cx)))
                    }
                    ToolKind::Profile => {
                        ToolTab::new(kind, &place, cx.new(|cx| ProfileView::new(place.clone(), window, cx)))
                    }
                };
                self.show_tool(tab);
            }
        }
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        cx.notify();
    }

    /// Opens a table that a query names, or the text of a view, a function or another object.
    pub fn go_to_definition(&mut self, goto: &Goto, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.tool_place(cx);
        let Some(config) = at.config else { return };
        let object = CatalogObject { name: goto.name.clone(), kind: goto.kind.to_uppercase(), ..Default::default() };
        let hit = Hit {
            connection_id: config.id,
            connection: config.name,
            place: Place { database: at.database, schema: goto.schema.clone() },
            object,
            found_in: "Definition",
            detail: String::new(),
            filter: None,
            sql: None,
        };
        self.open_found(hit, window, cx);
    }

    /// Searches for the name at the cursor: in names, columns, definitions and saved queries.
    pub fn find_usages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = match self.tabs.get(self.active_tab) {
            Some(DocumentTab::Query(query)) => query.clone(),
            _ => return,
        };
        let Some(name) = query.read(cx).name_at_cursor(cx) else {
            toast(window, cx, Status::Info, "Place the cursor in the name of a table, a column or a function", None);
            return;
        };
        let place = self.tool_place(cx);
        if !place.config.as_ref().is_some_and(|cfg| self.connected_ids.contains(&cfg.id)) {
            toast(window, cx, Status::Info, "Open a connection first", None);
            return;
        }
        let view = cx.new(|cx| SearchView::for_usages(place.clone(), &name, window, cx));
        self.show_tool(ToolTab::new(ToolKind::Search, &place, view));
        cx.notify();
    }

    pub fn show_tool(&mut self, tab: ToolTab) {
        self.tabs.push(DocumentTab::Tool(tab));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
    }

    /// Goes to something a tool found: a table, the row in it, a saved query or the text of an object.
    pub fn open_found(&mut self, hit: Hit, window: &mut Window, cx: &mut Context<Self>) {
        let Hit { connection_id, place, object, filter, sql, .. } = hit;
        if let Some(sql) = sql {
            self.open_new_query_tab_for_connection(connection_id, place.database, Some(sql), window, cx);
            return;
        }
        if object.is_relation() {
            match filter {
                Some(filter) => {
                    let row =
                        ReferencedRow { database: place.database, schema: place.schema, table: object.name, filter };
                    self.open_referenced_row(&connection_id, row, window, cx);
                }
                None => {
                    let (database, schema) = (place.database, place.schema);
                    self.open_table_tab_for_connection(connection_id, database, schema, object.name, window, cx);
                }
            }
            return;
        }
        if object.source_kind().is_none() {
            toast(window, cx, Status::Info, format!("{} has no page of its own", object.name), None);
            return;
        }
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let (id, at, database) = (connection_id.clone(), place.clone(), place.database.clone());
        let source = async move { read_source(&state, &id, &at, &object).await };
        let source = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| source);
        cx.spawn_in(window, async move |ws, cx| {
            let Some(source) = succeeded(source.await, "The definition was not read", cx) else { return };
            let _ = ws.update_in(cx, |ws, window, cx| {
                ws.open_new_query_tab_for_connection(connection_id, database, Some(source), window, cx);
            });
        })
        .detach();
    }
}
