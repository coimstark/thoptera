use std::collections::HashMap;

use dbx_sql::sql_dialect::is_schema_aware;
use dbx_types::models::connection::{ConnectionConfig, DatabaseType};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::{
    AnyElement, App, Context, Entity, Subscription, Window, div, prelude::FluentBuilder as _, px, uniform_list,
};
use prism_ui::prelude::*;

use crate::app::{ColumnMapping, ImportPlan, TransferColumns, TransferEndpoint};
use crate::components::{NavIcon, NavIconKind, ProviderIcon};
use crate::features::explorer::{DraggedTables, DropPlace};
use crate::features::schema::diff::ConnectionChoice;
use crate::theme::NavicatPalette;

/// Database and schema fields for one side.
pub struct EndpointInputs {
    pub database: Entity<InputState>,
    pub schema: Entity<InputState>,
}

impl EndpointInputs {
    fn new(window: &mut Window, cx: &mut Context<TransferWorkbenchState>) -> Self {
        Self {
            database: cx.new(|cx| InputState::new(window, cx).placeholder("Database")),
            schema: cx.new(|cx| InputState::new(window, cx).placeholder("Schema")),
        }
    }

    fn fill(&self, connection: Option<&ConnectionConfig>, window: &mut Window, cx: &mut App) {
        let (database, schema) = connection.map(default_scope).unwrap_or_default();
        self.database.update(cx, |input, cx| input.set_value(database, window, cx));
        self.schema.update(cx, |input, cx| input.set_value(schema, window, cx));
    }
}

/// Where a connection's tables live when the user has not said otherwise.
fn default_scope(connection: &ConnectionConfig) -> (String, String) {
    let schema = connection.default_schema.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| {
        match connection.db_type {
            DatabaseType::Postgres => "public",
            DatabaseType::SqlServer => "dbo",
            DatabaseType::Tibero => return connection.username.trim().to_uppercase(),
            _ => "",
        }
        .into()
    });
    let database = connection.database.clone().filter(|d| !d.is_empty()).unwrap_or_else(|| {
        if matches!(connection.db_type, DatabaseType::Sqlite | DatabaseType::DuckDb) {
            "main".into()
        } else {
            String::new()
        }
    });
    (database, schema)
}

/// An import waiting for the user's review.
pub struct ImportReview {
    plan: ImportPlan,
    /// Target name and type field of each source column.
    fields: Vec<(Entity<InputState>, Entity<InputState>)>,
}

impl ImportReview {
    /// The plan with the names and types as currently typed.
    pub fn plan(&self, cx: &App) -> ImportPlan {
        let mut plan = self.plan.clone();
        for (column, (target, data_type)) in plan.columns.iter_mut().zip(&self.fields) {
            column.target = target.read(cx).value().trim().to_string();
            column.data_type = data_type.read(cx).value().trim().to_string();
        }
        plan
    }
}

/// Columns of the tables to copy, while the user maps them.
pub struct ColumnMap {
    tables: Vec<TransferColumns>,
    /// Target name field of each source column, per table.
    fields: Vec<Vec<Entity<InputState>>>,
    shown: usize,
}

/// Why this mapping cannot run, if it cannot.
fn mapping_problem(columns: &TransferColumns, names: &[String]) -> Option<String> {
    let table = &columns.table;
    if names.iter().all(String::is_empty) {
        return Some(format!("{table}: every column is left out."));
    }
    let used: Vec<_> = names.iter().filter(|name| !name.is_empty()).collect();
    if let Some(twice) = used.iter().enumerate().find_map(|(ix, name)| used[..ix].contains(name).then_some(name)) {
        return Some(format!("{table}: two columns are mapped to {twice}."));
    }
    let target = columns.target.as_ref()?;
    let missing = used.iter().find(|name| !target.iter().any(|c| c.name.eq_ignore_ascii_case(name)))?;
    Some(format!("{table}: the existing target table has no column {missing}."))
}

pub struct TransferWorkbenchState {
    pub column_map: Option<ColumnMap>,
    pub import_review: Option<ImportReview>,
    /// Tables of the source, once the user asked for the list.
    pub available: Option<Vec<String>>,
    connections: Vec<ConnectionConfig>,
    pub source_scope: EndpointInputs,
    pub target_scope: EndpointInputs,
    pub replace_existing: bool,
    pub source_select: Entity<SelectState<Vec<ConnectionChoice>>>,
    pub target_select: Entity<SelectState<Vec<ConnectionChoice>>>,
    pub source_conn_id: Option<String>,
    pub target_conn_id: Option<String>,
    pub conn_types: HashMap<String, DatabaseType>,
    pub tables_input: Entity<InputState>,
    pub running: bool,
    pub status_text: Option<String>,
    pub error: Option<String>,
    _subs: Vec<Subscription>,
}

impl TransferWorkbenchState {
    pub fn endpoint(&self, target: bool, cx: &App) -> Option<TransferEndpoint> {
        let (id, scope) = if target {
            (&self.target_conn_id, &self.target_scope)
        } else {
            (&self.source_conn_id, &self.source_scope)
        };
        Some(TransferEndpoint {
            connection_id: id.clone()?,
            database: scope.database.read(cx).value().trim().to_string(),
            schema: scope.schema.read(cx).value().trim().to_string(),
        })
    }

    pub fn review_import(&mut self, plan: ImportPlan, window: &mut Window, cx: &mut Context<Self>) {
        let field = |text: &str, hint: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(text.to_string()));
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            input
        };
        let mut fields = Vec::new();
        for column in &plan.columns {
            let target = field(&column.target, "Not imported", window, cx);
            fields.push((target, field(&column.data_type, "Type", window, cx)));
        }
        self.running = false;
        (self.error, self.status_text) = (None, None);
        self.import_review = Some(ImportReview { plan, fields });
        cx.notify();
    }

    pub fn map_columns(&mut self, tables: Vec<TransferColumns>, window: &mut Window, cx: &mut Context<Self>) {
        let mut fields = Vec::new();
        for table in &tables {
            fields.push(Vec::from_iter(table.source.iter().map(|column| {
                let name = column.name.clone();
                let input = cx.new(|cx| InputState::new(window, cx).placeholder("Not copied").default_value(name));
                cx.observe(&input, |_, _, cx| cx.notify()).detach();
                input
            })));
        }
        (self.error, self.status_text) = (None, None);
        self.column_map = Some(ColumnMap { tables, fields, shown: 0 });
        cx.notify();
    }

    /// Tables still chosen, with the target names as currently typed.
    fn mapped_tables(&self, cx: &App) -> Vec<(&TransferColumns, Vec<String>)> {
        let Some(map) = &self.column_map else { return Vec::new() };
        let chosen = self.tables(cx);
        let typed = |fields: &Vec<Entity<InputState>>| {
            fields.iter().map(|field| field.read(cx).value().trim().to_string()).collect()
        };
        let all = map.tables.iter().zip(&map.fields);
        all.filter(|(table, _)| chosen.contains(&table.table)).map(|(table, fields)| (table, typed(fields))).collect()
    }

    /// The changed columns only: an unchanged table keeps its full definition.
    pub fn column_mapping(&self, cx: &App) -> ColumnMapping {
        let changed = |(table, names): (&TransferColumns, Vec<String>)| {
            let columns = table.source.iter().map(|c| c.name.clone()).zip(names);
            let changed: HashMap<_, _> = columns.filter(|(from, to)| from != to).collect();
            (!changed.is_empty()).then(|| (table.table.clone(), changed))
        };
        self.mapped_tables(cx).into_iter().filter_map(changed).collect()
    }

    fn mapping_problem(&self, cx: &App) -> Option<String> {
        self.mapped_tables(cx).iter().find_map(|(table, names)| mapping_problem(table, names))
    }

    pub fn tables(&self, cx: &App) -> Vec<String> {
        let raw = self.tables_input.read(cx).value();
        raw.split(',').map(str::trim).filter(|s| !s.is_empty()).map(ToOwned::to_owned).collect()
    }

    /// Exchanges source and target.
    fn swap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        std::mem::swap(&mut self.source_conn_id, &mut self.target_conn_id);
        std::mem::swap(&mut self.source_scope, &mut self.target_scope);
        for (select, id) in [(&self.source_select, &self.source_conn_id), (&self.target_select, &self.target_conn_id)] {
            let row = self.connections.iter().position(|c| Some(&c.id) == id.as_ref());
            let row = row.map(|row| gpui_kit::component::IndexPath::default().row(row));
            select.update(cx, |select, cx| select.set_selected_index(row, window, cx));
        }
        (self.available, self.column_map) = (None, None);
        cx.notify();
    }

    /// Fills in both sides for tables that were dropped on another place.
    pub fn fill_dropped(
        &mut self,
        dragged: &DraggedTables,
        place: &DropPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What the tree calls a schema is the database itself on engines without schemas.
        let schema_in = |id: &str, schema: &str| {
            let aware = self.conn_types.get(id).copied().is_some_and(is_schema_aware);
            if aware { schema.to_string() } else { String::new() }
        };
        let source = (dragged.database.clone(), schema_in(&dragged.connection_id, &dragged.schema));
        let target = self.connections.iter().find(|c| c.id == place.connection_id);
        let (database, schema) = target.map(default_scope).unwrap_or_default();
        let named = place.schema.as_ref().map(|schema| schema_in(&place.connection_id, schema));
        let target = (place.database.clone().unwrap_or(database), named.unwrap_or(schema));
        for (scope, (database, schema)) in [(&self.source_scope, source), (&self.target_scope, target)] {
            scope.database.update(cx, |input, cx| input.set_value(database, window, cx));
            scope.schema.update(cx, |input, cx| input.set_value(schema, window, cx));
        }
        let row = self.connections.iter().position(|c| c.id == place.connection_id);
        let row = row.map(|row| gpui_kit::component::IndexPath::default().row(row));
        self.target_select.update(cx, |select, cx| select.set_selected_index(row, window, cx));
        self.target_conn_id = Some(place.connection_id.clone());
        self.tables_input.update(cx, |input, cx| input.set_value(dragged.tables.join(", "), window, cx));
        cx.notify();
    }

    /// Adds the table to the list of tables to copy, or takes it out again.
    fn toggle_table(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut tables = self.tables(cx);
        match tables.iter().position(|t| t == name) {
            Some(at) => drop(tables.remove(at)),
            None => tables.push(name.to_string()),
        }
        self.tables_input.update(cx, |input, cx| input.set_value(tables.join(", "), window, cx));
        cx.notify();
    }

    pub fn report(&mut self, result: Result<String, String>, cx: &mut Context<Self>) {
        self.running = false;
        (self.status_text, self.error) = match result {
            Ok(text) => (Some(text), None),
            Err(text) => (None, Some(text)),
        };
        cx.notify();
    }

    pub fn new(
        connections: &[ConnectionConfig],
        active_conn_id: Option<&str>,
        active_database: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let conn_types: HashMap<String, DatabaseType> = connections.iter().map(|c| (c.id.clone(), c.db_type)).collect();
        let choices: Vec<ConnectionChoice> = connections
            .iter()
            .map(|c| ConnectionChoice { id: c.id.clone(), label: format!("{} ({})", c.name, c.db_type.as_str()) })
            .collect();
        let src_ix = active_conn_id
            .and_then(|id| choices.iter().position(|c| c.id == id))
            .or_else(|| (!choices.is_empty()).then_some(0))
            .map(|i| gpui_kit::component::IndexPath::default().row(i));
        // The user picks the target: writing to a preselected database is an easy mistake.
        let tgt_ix = None;
        let source_select = cx.new(|cx| SelectState::new(choices.clone(), src_ix, window, cx).searchable(true));
        let target_select = cx.new(|cx| SelectState::new(choices, tgt_ix, window, cx).searchable(true));
        let source_conn_id = source_select.read(cx).selected_value().cloned();
        let target_conn_id = target_select.read(cx).selected_value().cloned();
        let tables_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Comma-separated tables (e.g. invoices, customers)"));

        let s1 =
            cx.subscribe_in(&source_select, window, |this, _, ev: &SelectEvent<Vec<ConnectionChoice>>, window, cx| {
                if let SelectEvent::Confirm(Some(id)) = ev {
                    this.source_conn_id = Some(id.clone());
                    (this.available, this.column_map) = (None, None);
                    this.source_scope.fill(this.connections.iter().find(|c| c.id == *id), window, cx);
                    cx.notify();
                }
            });
        let s2 =
            cx.subscribe_in(&target_select, window, |this, _, ev: &SelectEvent<Vec<ConnectionChoice>>, window, cx| {
                if let SelectEvent::Confirm(Some(id)) = ev {
                    this.target_conn_id = Some(id.clone());
                    this.column_map = None;
                    this.target_scope.fill(this.connections.iter().find(|c| c.id == *id), window, cx);
                    cx.notify();
                }
            });

        let source_scope = EndpointInputs::new(window, cx);
        source_scope.fill(connections.iter().find(|c| Some(&c.id) == source_conn_id.as_ref()), window, cx);
        // The open database, for a connection that names none itself.
        if let Some(database) = active_database.filter(|_| active_conn_id == source_conn_id.as_deref()) {
            source_scope.database.update(cx, |input, cx| {
                if input.value().is_empty() {
                    input.set_value(database, window, cx);
                }
            });
        }
        let target_scope = EndpointInputs::new(window, cx);
        let mut subs = vec![s1, s2];
        for input in [&source_scope, &target_scope].into_iter().flat_map(|scope| [&scope.database, &scope.schema]) {
            subs.push(cx.subscribe(input, |this, input, event, cx| {
                if matches!(event, InputEvent::Change) {
                    // The lists describe the tables of another place now.
                    this.column_map = None;
                    if [&this.source_scope.database, &this.source_scope.schema].contains(&&input) {
                        this.available = None;
                    }
                    cx.notify();
                }
            }));
        }

        Self {
            connections: connections.to_vec(),
            source_scope,
            target_scope,
            replace_existing: false,
            import_review: None,
            column_map: None,
            available: None,
            source_select,
            target_select,
            source_conn_id,
            target_conn_id,
            conn_types,
            tables_input,
            running: false,
            status_text: None,
            error: None,
            _subs: subs,
        }
    }
}

pub struct TransferCallbacks {
    pub on_start_transfer: crate::features::UiFn,
    pub on_export_csv: crate::features::UiFn,
    pub on_import_file: crate::features::UiFn,
    pub on_load_tables: crate::features::UiFn,
    pub on_map_columns: crate::features::UiFn,
    pub on_run_import: crate::features::UiFn1<ImportPlan>,
    pub on_import_sql: crate::features::UiFn,
}

pub fn render_transfer_view(
    tr: &Entity<TransferWorkbenchState>,
    callbacks: TransferCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let space = tokens.spacing;
    let st = tr.read(cx);
    let src_type = st.source_conn_id.as_ref().and_then(|id| st.conn_types.get(id)).copied();
    let tgt_type = st.target_conn_id.as_ref().and_then(|id| st.conn_types.get(id)).copied();
    let tr_mode = tr.clone();
    let table_count = st.tables(cx).len();
    let has_source = st.source_conn_id.is_some();
    let has_target = st.target_conn_id.is_some();
    let problem = st.mapping_problem(cx);
    let on_xfer = callbacks.on_start_transfer.clone();
    let on_exp = callbacks.on_export_csv.clone();
    let on_imp = callbacks.on_import_file.clone();
    let on_sql = callbacks.on_import_sql.clone();

    div()
        .id("transfer-root")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(
            div()
                .h(px(34.0))
                .px(px(12.0))
                .bg(pal.toolbar_bg.hsla())
                .border_b_1()
                .border_color(pal.separator.hsla())
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(NavIcon::new(NavIconKind::Transfer).size(15.0))
                        .child(Text::headline("Data Transfer, Import & Export")),
                )
                .child(Text::caption("Stream schemas/tables or CSV, JSON, XLSX, and SQL files").tone(Tone::Secondary)),
        )
        .child(
            div()
                .id("transfer-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    Section::new("Cross-Database Transfer")
                        .description(
                            "Copies tables from the source to the target. Tables that do not exist there are created.",
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(space.sm))
                                .when_some(src_type, |d, ty| d.child(ProviderIcon::new(ty).size(18.0)))
                                .child(div().w(px(230.0)).child(control_sized(
                                    Select::new(&st.source_select),
                                    ControlSize::Small,
                                    cx,
                                )))
                                .child(Icon::new(IconName::ArrowRight).size(14.0).tone(Tone::Secondary))
                                .when_some(tgt_type, |d, ty| d.child(ProviderIcon::new(ty).size(18.0)))
                                .child(div().w(px(230.0)).child(control_sized(
                                    Select::new(&st.target_select),
                                    ControlSize::Small,
                                    cx,
                                )))
                                .child(
                                    Button::new("tr-swap", "Swap")
                                        .ghost()
                                        .small()
                                        .disabled(st.running || !has_target)
                                        .on_click({
                                            let tr = tr.clone();
                                            move |_, window, cx| tr.update(cx, |t, cx| t.swap(window, cx))
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(space.sm))
                                .child(Text::caption("From").tone(Tone::Secondary))
                                .children([&st.source_scope.database, &st.source_scope.schema].map(|input| {
                                    div().w(px(130.0)).child(control_sized(Input::new(input), ControlSize::Small, cx))
                                }))
                                .child(Text::caption("to").tone(Tone::Secondary))
                                .children([&st.target_scope.database, &st.target_scope.schema].map(|input| {
                                    div().w(px(130.0)).child(control_sized(Input::new(input), ControlSize::Small, cx))
                                }))
                                .child(
                                    Switch::new("tr-replace")
                                        .accessibility_label("Delete existing target rows first")
                                        .checked(st.replace_existing)
                                        .on_change(move |on, _, cx| {
                                            tr_mode.update(cx, |t, cx| {
                                                t.replace_existing = on;
                                                cx.notify();
                                            });
                                        }),
                                )
                                .child(Text::caption("Delete existing target rows first")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(space.sm))
                                .child(div().flex_1().child(control_sized(
                                    Input::new(&st.tables_input),
                                    ControlSize::Small,
                                    cx,
                                )))
                                .child(
                                    Button::new("tr-pick", "Choose Tables…")
                                        .outline()
                                        .small()
                                        .disabled(!has_source)
                                        .on_click({
                                            let on_load = callbacks.on_load_tables.clone();
                                            move |_, window, cx| on_load(window, cx)
                                        }),
                                )
                                .child(
                                    Button::new("tr-map", "Map Columns…")
                                        .outline()
                                        .small()
                                        .disabled(!has_source || table_count == 0)
                                        .on_click({
                                            let on_map = callbacks.on_map_columns.clone();
                                            move |_, window, cx| on_map(window, cx)
                                        }),
                                )
                                .child(
                                    Button::new("tr-run-btn", "Run Transfer")
                                        .primary()
                                        .small()
                                        .loading(st.running)
                                        .disabled(
                                            !has_source
                                                || !has_target
                                                || table_count == 0
                                                || st.running
                                                || problem.is_some(),
                                        )
                                        .on_click(move |_, window, cx| on_xfer(window, cx)),
                                ),
                        ),
                )
                .when_some(st.available.as_ref(), |d, names| {
                    let chosen = st.tables(cx);
                    let list = div()
                        .id("transfer-tables")
                        .flex()
                        .flex_wrap()
                        .gap(px(4.0))
                        .when(names.is_empty(), |d| d.child(Text::caption("This schema has no tables.")))
                        .children(names.iter().enumerate().map(|(ix, name)| {
                            let (tr, table) = (tr.clone(), name.clone());
                            let on = chosen.contains(name);
                            Button::new(("tr-table", ix), name.clone())
                                .small()
                                .when_else(on, |b| b.tonal(), |b| b.outline())
                                .on_click(move |_, window, cx| {
                                    tr.update(cx, |t, cx| t.toggle_table(&table, window, cx));
                                })
                        }));
                    if names.len() > 40 { d.child(list.max_h(px(190.0)).overflow_y_scrollbar()) } else { d.child(list) }
                })
                .when_some(st.column_map.as_ref(), |d, map| d.child(render_column_map(tr, map, problem.clone(), &pal)))
                .child(
                    Section::new("Import & Export Files")
                        .description("Export and import work on the one table named above.")
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(space.sm))
                                .child(
                                    Button::new("tr-exp-csv", "Export Source Table to CSV…")
                                        .outline()
                                        .small()
                                        .disabled(!has_source || table_count != 1)
                                        .on_click(move |_, window, cx| on_exp(window, cx)),
                                )
                                .child(
                                    Button::new("tr-imp-file", "Import CSV / JSON / XLSX into Target…")
                                        .outline()
                                        .small()
                                        .disabled(!has_target || table_count != 1)
                                        .on_click(move |_, window, cx| on_imp(window, cx)),
                                )
                                .child(
                                    Button::new("tr-imp-sql", "Execute SQL File on Target…")
                                        .outline()
                                        .small()
                                        .disabled(!has_target)
                                        .on_click(move |_, window, cx| on_sql(window, cx)),
                                ),
                        ),
                )
                .when_some(st.import_review.as_ref(), |d, review| {
                    d.child(render_import_review(tr, review, callbacks.on_run_import.clone(), &pal, cx))
                })
                .when_some(st.status_text.clone(), |d, msg| d.child(Banner::new(Status::Success, msg)))
                .when_some(st.error.clone(), |d, err| d.child(Banner::new(Status::Danger, err))),
        )
        .into_any_element()
}

fn render_column_map(
    tr: &Entity<TransferWorkbenchState>,
    map: &ColumnMap,
    problem: Option<String>,
    pal: &NavicatPalette,
) -> AnyElement {
    const ROW: f32 = 28.0;
    let Some(table) = map.tables.get(map.shown) else { return div().into_any_element() };
    let note = match &table.target {
        Some(_) => "This table exists in the target. Clear a name to leave its column out.",
        None => {
            "This table will be created. Clear a name to leave its column out. A table with changed columns is \
             created with its columns and primary key, without other indexes and defaults."
        }
    };
    let cell = |width: f32| div().w(px(width)).flex_shrink_0();
    let heading = |text: &'static str| Text::caption(text).tone(Tone::Secondary);
    let rows = tr.clone();
    let shown = map.shown;
    let count = table.source.len();
    let close = tr.clone();
    Section::new("Map Columns")
        .description(note)
        .when(map.tables.len() > 1, |d| {
            d.child(div().flex().flex_wrap().gap(px(4.0)).children(map.tables.iter().enumerate().map(|(ix, t)| {
                let tr = tr.clone();
                Button::new(("tr-map-table", ix), t.table.clone())
                    .small()
                    .when_else(ix == shown, |b| b.tonal(), |b| b.ghost())
                    .on_click(move |_, _, cx| {
                        tr.update(cx, |t, cx| {
                            if let Some(map) = &mut t.column_map {
                                map.shown = ix;
                            }
                            cx.notify();
                        });
                    })
            })))
        })
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .pb(px(4.0))
                .border_b_1()
                .border_color(pal.separator.hsla())
                .child(cell(220.0).child(heading("Source column")))
                .child(cell(160.0).child(heading("Type")))
                .child(cell(220.0).child(heading("Target column")))
                .child(cell(160.0).child(heading("Target type"))),
        )
        .child(
            uniform_list(("tr-map-rows", shown), count, move |range, _, cx| {
                let st = rows.read(cx);
                let Some(map) = &st.column_map else { return Vec::new() };
                let (Some(table), Some(fields)) = (map.tables.get(shown), map.fields.get(shown)) else {
                    return Vec::new();
                };
                let mut lines = Vec::new();
                for (column, field) in table.source.iter().zip(fields).skip(range.start).take(range.len()) {
                    let name = field.read(cx).value().trim().to_string();
                    let found =
                        table.target.as_ref().map(|all| all.iter().find(|c| c.name.eq_ignore_ascii_case(&name)));
                    let (hint, tone) = match found {
                        _ if name.is_empty() => ("Not copied".to_string(), Tone::Secondary),
                        Some(Some(target)) => (target.data_type.clone(), Tone::Secondary),
                        Some(None) => ("No such column".to_string(), Tone::Danger),
                        None => (String::new(), Tone::Secondary),
                    };
                    lines.push(
                        div()
                            .h(px(ROW))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(cell(220.0).child(Text::new(column.name.clone()).truncate()))
                            .child(cell(160.0).child(Text::caption(column.data_type.clone()).truncate()))
                            .child(cell(220.0).child(control_sized(Input::new(field), ControlSize::Small, cx)))
                            .child(cell(160.0).child(Text::caption(hint).tone(tone).truncate())),
                    );
                }
                lines
            })
            .h(px(ROW * count.min(12) as f32)),
        )
        .when_some(problem, |d, text| d.child(Banner::new(Status::Warning, text)))
        .child(div().flex().child(Button::new("tr-map-reset", "Discard Mapping").ghost().small().on_click(
            move |_, _, cx| {
                close.update(cx, |t, cx| {
                    t.column_map = None;
                    cx.notify();
                });
            },
        )))
        .into_any_element()
}

fn render_import_review(
    tr: &Entity<TransferWorkbenchState>,
    review: &ImportReview,
    on_run: crate::features::UiFn1<ImportPlan>,
    pal: &NavicatPalette,
    cx: &App,
) -> AnyElement {
    let plan = review.plan(cx);
    let file = plan.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let summary = if plan.table_exists {
        format!("{file} will be appended to the existing table {}. Clear a target to leave its column out.", plan.table)
    } else {
        format!("{file} will be imported into the new table {}. Names and types can be changed.", plan.table)
    };
    let cell = |width: f32| div().w(px(width)).flex_shrink_0();
    let heading = |text: &'static str| Text::caption(text).tone(Tone::Secondary);
    let ddl = plan.create_table_sql();
    let blocked = ddl.is_err() || plan.columns.iter().all(|c| c.target.is_empty());
    let (tr_cancel, table_exists) = (tr.clone(), plan.table_exists);
    Section::new("Review Import")
        .description(summary)
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .pb(px(4.0))
                .border_b_1()
                .border_color(pal.separator.hsla())
                .child(cell(220.0).child(heading("Column in file")))
                .child(cell(220.0).child(heading("Target column")))
                .child(cell(200.0).child(heading("Type"))),
        )
        .children(plan.columns.iter().zip(&review.fields).map(|(column, (target, data_type))| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(cell(220.0).child(Text::new(column.source.clone()).truncate()))
                .child(cell(220.0).child(control_sized(Input::new(target), ControlSize::Small, cx)))
                .child(cell(200.0).child(control_sized(
                    Input::new(data_type).disabled(table_exists),
                    ControlSize::Small,
                    cx,
                )))
        }))
        .child(match ddl {
            Ok(Some(sql)) => div()
                .p(px(8.0))
                .rounded(px(6.0))
                .bg(pal.toolbar_bg.hsla())
                .font_family(cx.prism().mono_font())
                .text_size(px(11.0))
                .child(sql)
                .into_any_element(),
            Ok(None) => div().into_any_element(),
            Err(error) => Banner::new(Status::Warning, error).into_any_element(),
        })
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .child(
                    Button::new("import-run", "Import")
                        .primary()
                        .small()
                        .disabled(blocked)
                        .on_click(move |_, window, cx| on_run(plan.clone(), window, cx)),
                )
                .child(Button::new("import-cancel", "Cancel").ghost().small().on_click(move |_, _, cx| {
                    tr_cancel.update(cx, |t, cx| {
                        t.import_review = None;
                        cx.notify();
                    });
                })),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mapping_that_cannot_run_is_explained() {
        let column = |name: &str| dbx_core::db::ColumnInfo { name: name.into(), ..Default::default() };
        let names = |list: &[&str]| list.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let mut table = TransferColumns { table: "t".into(), source: vec![column("a"), column("b")], target: None };
        assert_eq!(mapping_problem(&table, &names(&["x", ""])), None);
        assert!(mapping_problem(&table, &names(&["", ""])).unwrap().contains("left out"));
        assert!(mapping_problem(&table, &names(&["x", "x"])).unwrap().contains("two columns"));
        table.target = Some(vec![column("X")]);
        assert_eq!(mapping_problem(&table, &names(&["x", ""])), None);
        assert!(mapping_problem(&table, &names(&["x", "b"])).unwrap().contains("no column b"));
    }

    #[gpui_kit::test]
    fn columns_are_mapped_in_the_window(cx: &mut gpui_kit::TestAppContext) {
        use crate::workspace::{DocumentTab, FixtureKind, ThopteraWorkspace};
        use std::{cell::RefCell, rc::Rc};

        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let workspace = Rc::new(RefCell::new(None));
        let slot = workspace.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let ws = cx.new(|cx| ThopteraWorkspace::with_fixture(FixtureKind::DataGridInspector, window, cx));
            *slot.borrow_mut() = Some(ws.clone());
            gpui_kit::component::Root::new(ws, window, cx)
        });
        let ws = workspace.borrow().clone().expect("workspace");
        let column = |name: &str| dbx_core::db::ColumnInfo { name: name.into(), ..Default::default() };
        let table = |name: &str, target| TransferColumns {
            table: name.into(),
            source: vec![column("id"), column("note"), column("extra")],
            target,
        };
        let tr = cx.update(|window, cx| {
            ws.update(cx, |ws, cx| ws.open_transfer_tab(window, cx));
            let Some(DocumentTab::Transfer(tr)) = ws.read(cx).tabs.last().cloned() else { panic!("no transfer tab") };
            tr.update(cx, |tr, cx| {
                tr.tables_input.update(cx, |input, cx| input.set_value("orders, lines", window, cx));
                tr.map_columns(
                    vec![table("orders", Some(vec![column("id"), column("remark")])), table("lines", None)],
                    window,
                    cx,
                );
            });
            tr
        });
        cx.run_until_parked();
        // Replaces what a field holds, as a user would.
        let mut enter = |tr: &Entity<TransferWorkbenchState>, table: usize, row: usize, text: &str| {
            cx.update(|_, cx| {
                // Only the table on screen has fields to type into.
                tr.update(cx, |tr, cx| {
                    tr.column_map.as_mut().expect("a mapping").shown = table;
                    cx.notify();
                });
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let field = tr.read(cx).column_map.as_ref().expect("a mapping").fields[table][row].clone();
                field.update(cx, |field, cx| field.focus(window, cx));
            });
            cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-a backspace" } else { "ctrl-a backspace" });
            if !text.is_empty() {
                cx.simulate_input(text);
            }
            cx.run_until_parked();
            cx.update(|_, cx| (tr.read(cx).mapping_problem(cx), tr.read(cx).column_mapping(cx)))
        };

        // The target has "remark" where the source has "note", and nothing for "extra".
        let (problem, _) = enter(&tr, 0, 1, "remark");
        assert!(problem.unwrap().contains("no column extra"));
        let (problem, mapping) = enter(&tr, 0, 2, "");
        assert_eq!(problem, None);
        let orders = HashMap::from([("note".to_string(), "remark".to_string()), ("extra".into(), String::new())]);
        assert_eq!(mapping, HashMap::from([("orders".to_string(), orders.clone())]), "lines is unchanged");
        assert!(enter(&tr, 1, 1, "id").0.unwrap().contains("two columns are mapped to id"));
        // It still stands in the way while the first table is shown again.
        assert!(enter(&tr, 0, 1, "remark").0.unwrap().starts_with("lines"));
        assert_eq!(enter(&tr, 1, 1, "note").0, None);

        cx.update(|window, cx| {
            tr.update(cx, |tr, cx| {
                // A table that is no longer chosen has no say.
                tr.toggle_table("lines", window, cx);
                assert_eq!(tr.column_mapping(cx), HashMap::from([("orders".to_string(), orders)]));
                tr.target_scope.schema.update(cx, |schema, cx| schema.focus(window, cx));
            })
        });
        cx.simulate_input("x");
        cx.run_until_parked();
        assert!(cx.update(|_, cx| tr.read(cx).column_map.is_none()), "another schema has other columns");
    }
}
