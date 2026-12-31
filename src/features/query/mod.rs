use std::cell::RefCell;
use std::rc::Rc;

use dbx_core::db::QueryResult;
use dbx_core::query::ExecuteMultiResult;
use dbx_drivers::bound::BoundValue;
use dbx_sql::data_grid_sql::qualified_table_name;
use dbx_sql::query_execution_sql::supports_sql_query;
use dbx_types::models::connection::DatabaseType;
use gpui_kit::component::input::{EditorState, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::{
    AnyElement, Context, Entity, MouseButton, Role, Subscription, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use prism_ui::prelude::*;

use crate::app::failed_statement;
use crate::app::parameters::{bind, parameter_names};
use crate::components::{NavIcon, NavIconKind, ProviderIcon};
use crate::features::data_grid::selection::{copy_items, new_table, render_result_table};
use crate::features::data_grid::{GridTableDelegate, InspectedCell};
use crate::features::explorer::{DraggedTables, dialect_badge_name};
use crate::theme::NavicatPalette;

pub mod builder;
pub mod builder_view;
pub mod completion;
pub mod format;
pub mod parameters;
pub mod plan;

use parameters::ParameterForm;

pub use builder_view::QueryBuilderState;
pub use completion::SqlCompletionProvider;
pub use format::{extract_statement_at_cursor, format_sql};

pub struct QueryTabState {
    pub title: String,
    pub connection_id: Option<String>,
    pub db_type: DatabaseType,
    pub database: String,
    pub schema: String,
    pub editor: Entity<EditorState>,
    pub completion: Rc<SqlCompletionProvider>,
    pub completion_catalog: Rc<RefCell<completion::Catalog>>,
    /// Counts how often the catalog was started anew: what was read for an earlier one is dropped.
    completion_epoch: u64,
    checking: Option<gpui_kit::Task<()>>,
    /// The text whose statement the server refused, and where the mistake is.
    refused: Option<(String, completion::Finding)>,
    /// The user closed the connection. Typing must not open it again, running does.
    pub closed: bool,
    /// The template that is being filled in.
    fields: Option<completion::Fields>,
    guide: completion::Guide,
    /// The length of the text and the cursor when they were last looked at.
    seen: (usize, usize),
    pub execution_seq: u64,
    pub executed_sql: Option<String>,
    pub executed_connection_id: Option<String>,
    pub row_limit: Option<usize>,
    pub running: bool,
    pub drawer_tab: usize, // 0 = Data, 1 = Messages, 2 = Plan
    pub active_result_ix: usize,
    pub results: Vec<QueryResult>,
    pub result_tables: Vec<Option<Entity<TableState<GridTableDelegate>>>>,
    pub last_result: Option<QueryResult>,
    pub result_table: Option<Entity<TableState<GridTableDelegate>>>,
    pub logs: Rc<Vec<LogLine>>,
    pub plan_text: Option<String>,
    pub plan_steps: Vec<plan::PlanStep>,
    /// Shows what the server sent instead of the tree.
    pub plan_as_sent: bool,
    pub plan_table: Option<Entity<TableState<GridTableDelegate>>>,
    pub txn_session_id: Option<String>,
    pub error: Option<String>,
    pub elapsed_ms: Option<u128>,
    pub affected_rows: Option<u64>,
    pub dirty: bool,
    /// The text that is kept elsewhere: as it was opened or last saved.
    pub kept_sql: String,
    /// The saved query this tab shows, once it has a name.
    pub saved_id: Option<String>,
    pub inspected_cell: Option<InspectedCell>,
    pub details_search_input: Entity<InputState>,
    /// Kept while hidden, so that going back to the text loses nothing.
    pub builder: Option<Entity<QueryBuilderState>>,
    pub builder_open: bool,
    _result_sub: Option<Subscription>,
    /// The values for the places in the text.
    pub parameters: Entity<ParameterForm>,
    _subs: [Subscription; 2],
}

impl QueryTabState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        title: impl Into<String>,
        connection_id: Option<String>,
        db_type: DatabaseType,
        database: impl Into<String>,
        schema: impl Into<String>,
        initial_sql: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_sql = initial_sql.into();
        let completion_catalog = Rc::<RefCell<completion::Catalog>>::default();
        let tab = cx.weak_entity();
        let completion =
            Rc::new(SqlCompletionProvider::new(db_type, completion_catalog.clone(), move |needs, window, cx| {
                // The editor asks while it is being changed itself.
                let tab = tab.clone();
                window.defer(cx, move |window, cx| completion::load(&tab, needs, window, cx));
            }));
        let provider = completion.clone();
        let editor = code_editor_state("sql", initial_sql.clone(), window, cx);
        editor.update(cx, |ed, cx| {
            ed.set_folding(false, window, cx);
            let knows = Rc::new(completion::Knowledge(provider.clone()));
            ed.lsp_mut().hover_provider = Some(knows.clone());
            ed.lsp_mut().definition_provider = Some(knows.clone());
            ed.lsp_mut().code_action_providers = vec![knows];
            let shows = provider.clone();
            ed.lsp_mut().show_document =
                Some(Rc::new(move |params, window, cx| shows.show_document(params, window, cx)));
            ed.lsp_mut().completion_provider = Some(provider);
            ed.lsp_mut().set_completion_highlighter(Rc::new(|_, item| completion::matched(item)));
        });
        let parameters = cx.new(|_| ParameterForm::new(db_type));
        parameters.update(cx, |form, cx| form.follow(&initial_sql, window, cx));
        let editor_sub = cx.observe_in(&editor, window, |tab: &mut Self, editor, window, cx| {
            let before = tab.seen;
            tab.follow_editor(cx);
            if tab.seen != before {
                tab.check_soon(window, cx);
                let sql = editor.read(cx).value();
                tab.parameters.update(cx, |form, cx| form.follow(&sql, window, cx));
            }
        });
        let parameters_sub = cx.observe(&parameters, |_, _, cx| cx.notify());
        let guide = completion.guide(editor.read(cx).text(), editor.read(cx).cursor());
        let details_search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search for field…"));
        Self {
            title: title.into(),
            connection_id: connection_id.clone(),
            db_type,
            database: database.into(),
            schema: schema.into(),
            editor,
            completion,
            completion_catalog,
            completion_epoch: 0,
            checking: None,
            refused: None,
            closed: false,
            fields: None,
            guide,
            seen: (initial_sql.len(), 0),
            execution_seq: 0,
            executed_sql: Some(initial_sql.clone()),
            executed_connection_id: connection_id,
            row_limit: Some(2000),
            running: false,
            drawer_tab: 0,
            active_result_ix: 0,
            results: Vec::new(),
            result_tables: Vec::new(),
            last_result: None,
            result_table: None,
            logs: Rc::new(Vec::new()),
            plan_text: None,
            plan_steps: Vec::new(),
            plan_as_sent: false,
            plan_table: None,
            txn_session_id: None,
            error: None,
            elapsed_ms: None,
            affected_rows: None,
            dirty: false,
            kept_sql: initial_sql.clone(),
            saved_id: None,
            inspected_cell: None,
            details_search_input,
            builder: None,
            builder_open: false,
            _result_sub: None,
            parameters,
            _subs: [editor_sub, parameters_sub],
        }
    }

    /// The statement with the markers of its database, and the values for them. `None` without parameters.
    pub fn bound(&self, sql: &str, cx: &App) -> Result<Option<(String, Vec<BoundValue>)>, String> {
        if parameter_names(sql, self.db_type).is_empty() {
            return Ok(None);
        }
        if dbx_sql::sql::split_sql_statements(sql).len() > 1 {
            return Err("Statements with parameters run one at a time. Place the cursor in one of them.".into());
        }
        if self.txn_session_id.is_some() {
            return Err("Parameters cannot be sent inside a manual transaction. Commit or roll it back first.".into());
        }
        bind(sql, self.db_type, &self.parameters.read(cx).values(cx)?).map(Some)
    }

    /// The text that closing this tab would lose. What it started with is a sample or can be opened again.
    pub fn has_unsaved_sql(&self, cx: &App) -> bool {
        let sql = self.editor.read(cx).value();
        !sql.trim().is_empty() && sql.trim() != self.kept_sql.trim()
    }

    /// Marks the start of a query execution and returns the monotonic `execution_seq`
    /// used to discard stale or cross-connection async completions.
    pub fn begin_execution(&mut self, conn_id: String, sql: String) -> u64 {
        self.execution_seq = self.execution_seq.wrapping_add(1);
        self.running = true;
        self.closed = false;
        self.error = None;
        self.executed_connection_id = Some(conn_id);
        self.executed_sql = Some(sql);
        self.execution_seq
    }

    /// Returns `true` only if an async completion matches the active execution sequence
    /// and the tab's currently bound connection.
    pub fn accepts_execution_result(&self, seq: u64, conn_id: &str) -> bool {
        execution_result_matches(self.execution_seq, self.connection_id.as_deref(), seq, conn_id)
    }

    /// Whether statements of this tab can name these tables.
    pub fn is_place_of(&self, dragged: &DraggedTables) -> bool {
        self.connection_id.as_ref() == Some(&dragged.connection_id) && self.database == dragged.database
    }

    /// Writes the names of dropped tables at the cursor, with their schema where the tab has another.
    fn insert_names(&mut self, dragged: &DraggedTables, window: &mut Window, cx: &mut Context<Self>) {
        let schema = Some(dragged.schema.as_str()).filter(|schema| *schema != self.schema);
        let names = dragged.tables.iter().map(|table| qualified_table_name(Some(self.db_type), schema, table));
        let names = names.collect::<Vec<_>>().join(", ");
        self.editor.update(cx, |editor, cx| {
            editor.insert(names, window, cx);
            editor.focus(window, cx);
        });
        self.dirty = true;
        cx.notify();
    }

    pub fn supports_manual_tx(db_type: DatabaseType) -> bool {
        !matches!(db_type, DatabaseType::Sqlite | DatabaseType::Turso | DatabaseType::Rqlite | DatabaseType::DuckDb)
    }

    pub fn current_statement_sql(&self, cx: &App) -> String {
        let ed = self.editor.read(cx);
        let selected = ed.selected_text().to_string();
        if !selected.trim().is_empty() {
            return selected.trim().to_string();
        }
        let full = ed.value().to_string();
        let pos = ed.cursor_position();
        let offset = byte_offset_at_line_col(&full, pos.line as usize, pos.character as usize);
        extract_statement_at_cursor(&full, offset, self.db_type)
    }

    pub fn format_editor(&self, window: &mut Window, cx: &mut App) {
        let sql = self.editor.read(cx).value().to_string();
        let formatted = format_sql(&sql, self.db_type);
        if !formatted.is_empty() && formatted != sql {
            self.editor.update(cx, |ed, cx| ed.replace_all(formatted, window, cx));
        }
    }

    pub fn set_result(&mut self, result: QueryResult, window: &mut Window, cx: &mut Context<Self>) {
        self.set_results(vec![result], window, cx);
    }

    /// Shows the results of a batch. A failed statement is reported in Messages, where the
    /// user is taken; what ran before it stays available.
    pub fn set_batch(&mut self, results: Vec<ExecuteMultiResult>, window: &mut Window, cx: &mut Context<Self>) {
        let failure = failed_statement(&results);
        self.refused = None;
        if let Some((at, message)) = &failure {
            self.mark_refusal(&results[*at], *at, message, window, cx);
        }
        let done = results.into_iter().filter(|r| !r.execution_error).map(|r| r.result).collect();
        self.set_results(done, window, cx);
        if let Some((at, message)) = failure {
            self.set_error(format!("Statement {} failed: {message}", at + 1), cx);
        }
    }

    pub fn set_results(&mut self, results: Vec<QueryResult>, window: &mut Window, cx: &mut Context<Self>) {
        self.running = false;
        self.error = None;
        let total_ms: u128 = results.iter().map(|r| r.execution_time_ms).sum();
        let total_affected: u64 = results.iter().map(|r| r.affected_rows).sum();
        self.elapsed_ms = Some(total_ms);
        self.affected_rows = Some(total_affected);

        let mut log_lines: Vec<LogLine> = Rc::unwrap_or_clone(self.logs.clone());
        let mut tables = Vec::with_capacity(results.len());
        let mut first_with_rows = None;

        for (ix, result) in results.iter().enumerate() {
            log_lines.push(LogLine {
                time: now_hms().into(),
                level: LogLevel::Info,
                source: dialect_badge_name(self.db_type).into(),
                message: format!(
                    "Statement {}: {} ms ({} row(s), {} affected)",
                    ix + 1,
                    result.execution_time_ms,
                    result.rows.len(),
                    result.affected_rows
                )
                .into(),
            });
            for msg in &result.messages {
                log_lines.push(LogLine {
                    time: now_hms().into(),
                    level: LogLevel::Info,
                    source: "server".into(),
                    message: msg.message.clone().into(),
                });
            }
            if !result.columns.is_empty() {
                if first_with_rows.is_none() {
                    first_with_rows = Some(ix);
                }
                let mut delegate = GridTableDelegate::from_result(result).with_client_sort(true);
                delegate.database = Some(self.db_type);
                delegate.plain_menu = true;
                tables.push(Some(new_table(delegate, window, cx)));
            } else {
                tables.push(None);
            }
        }
        self.logs = Rc::new(log_lines);

        if let Some(ix) = first_with_rows {
            self.active_result_ix = ix;
            self.result_table = tables.get(ix).cloned().flatten();
            self.last_result = results.get(ix).cloned();
            self.drawer_tab = 0;
        } else {
            self.active_result_ix = 0;
            self.result_table = None;
            self.last_result = results.first().cloned();
            self.drawer_tab = 1;
        }
        self.results = results;
        self.result_tables = tables;
        self.subscribe_active_result_table(window, cx);
        cx.notify();
    }

    pub fn subscribe_active_result_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tbl) = &self.result_table {
            self.inspected_cell = tbl.read(cx).delegate().inspect_cell(0, 0);
            let sub = cx.subscribe_in(tbl, window, |this, table, event, _window, cx| match event {
                TableEvent::SelectCell(row, col) | TableEvent::DoubleClickedCell(row, col) => {
                    let del = table.read(cx).delegate();
                    let actual_col = del.data_col_ix(*col).unwrap_or(0);
                    this.inspected_cell = del.inspect_cell(*row, actual_col);
                    cx.notify();
                }
                TableEvent::SelectRow(row) => {
                    this.inspected_cell = table.read(cx).delegate().inspect_cell(*row, 0);
                    cx.notify();
                }
                _ => {}
            });
            self._result_sub = Some(sub);
        } else {
            self.inspected_cell = None;
            self._result_sub = None;
        }
    }

    pub fn set_plan(&mut self, result: QueryResult, window: &mut Window, cx: &mut Context<Self>) {
        self.running = false;
        self.error = None;
        let text = result
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|v| match v {
                        serde_json::Value::String(s) => s.clone(),
                        other => other.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join("  |  ")
            })
            .collect::<Vec<_>>()
            .join("\n");
        self.plan_text = Some(if text.is_empty() { "Empty execution plan returned by server.".into() } else { text });
        if !result.columns.is_empty() {
            let mut delegate = GridTableDelegate::from_result(&result);
            delegate.plain_menu = true;
            self.plan_table = Some(new_table(delegate, window, cx));
        } else {
            self.plan_table = None;
        }
        self.plan_steps = plan::plan_steps(&result);
        self.drawer_tab = 2;
        cx.notify();
    }

    pub fn set_error(&mut self, err: String, cx: &mut Context<Self>) {
        self.running = false;
        self.error = Some(err.clone());
        let mut log_lines: Vec<LogLine> = Rc::unwrap_or_clone(self.logs.clone());
        log_lines.push(LogLine {
            time: now_hms().into(),
            level: LogLevel::Error,
            source: dialect_badge_name(self.db_type).into(),
            message: err.replace('\n', " ").into(),
        });
        self.logs = Rc::new(log_lines);
        self.drawer_tab = 1;
        cx.notify();
    }

    /// Tells something in Messages without taking the user there.
    fn log_warning(&mut self, message: String, cx: &mut Context<Self>) {
        let source = dialect_badge_name(self.db_type).into();
        let line = LogLine { time: now_hms().into(), level: LogLevel::Warn, source, message: message.into() };
        Rc::make_mut(&mut self.logs).push(line);
        cx.notify();
    }
}

pub struct QueryViewCallbacks {
    pub on_run: crate::features::UiFn,
    pub on_run_all: crate::features::UiFn,
    pub on_explain: crate::features::UiFn,
    /// Runs the statement for its plan, after asking.
    pub on_measure: crate::features::UiFn,
    pub on_cancel: crate::features::UiFn,
    pub on_format: crate::features::UiFn,
    pub on_tx_begin: crate::features::UiFn,
    pub on_tx_commit: crate::features::UiFn,
    pub on_tx_rollback: crate::features::UiFn,
    pub on_save: crate::features::UiFn,
    pub on_inspect_toggle: crate::features::UiFn,
    /// Reads the tables, columns and foreign keys the builder offers.
    pub on_builder_load: crate::features::UiFn,
}

#[allow(clippy::too_many_lines)]
pub fn render_query_workspace(
    query: &Entity<QueryTabState>,
    callbacks: QueryViewCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let space = tokens.spacing;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let state = query.read(cx);
    let in_tx = state.txn_session_id.is_some();
    let supports_tx = QueryTabState::supports_manual_tx(state.db_type);
    let cursor = state.editor.read(cx).cursor_position();
    let editor_val = state.editor.read(cx).value().to_string();
    let is_stale = state.last_result.is_some()
        && state.executed_sql.as_deref().is_some_and(|executed| executed.trim() != editor_val.trim());

    let on_run = callbacks.on_run.clone();
    let on_run_all = callbacks.on_run_all.clone();
    let on_explain = callbacks.on_explain.clone();
    let on_cancel = callbacks.on_cancel.clone();
    let on_format = callbacks.on_format.clone();
    let on_tx_begin = callbacks.on_tx_begin.clone();
    let on_tx_commit = callbacks.on_tx_commit.clone();
    let on_tx_rollback = callbacks.on_tx_rollback.clone();
    let on_save = callbacks.on_save.clone();
    let on_inspect = callbacks.on_inspect_toggle.clone();

    let limit_options: [(&str, Option<usize>); 4] =
        [("Limit 100", Some(100)), ("Limit 500", Some(500)), ("Limit 2000", Some(2000)), ("No Limit", None)];
    let selected_limit_ix = limit_options.iter().position(|(_, l)| *l == state.row_limit).unwrap_or(2);
    let limit_label = limit_options[selected_limit_ix].0;

    let limit_menu = MenuButton::new("q-limit-menu", Button::new("q-limit-btn", limit_label).ghost().small(), {
        let q_lim = query.clone();
        move |mut menu, _, _| {
            for (label, val) in limit_options {
                let q_c = q_lim.clone();
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                    q_c.update(cx, |s, cx| {
                        s.row_limit = val;
                        cx.notify();
                    });
                }));
            }
            menu
        }
    });

    let db_scope_label: String = match (state.database.is_empty(), state.schema.is_empty()) {
        (false, false) => format!("{} · {}", state.database, state.schema),
        (false, true) => state.database.clone(),
        _ => "SQL Editor".to_string(),
    };

    let _ = on_run_all;
    let on_explain_tb = on_explain.clone();
    let on_save_tb = on_save.clone();
    let on_format_tb = on_format.clone();
    let on_cancel_tb = on_cancel.clone();
    let on_tx_b = on_tx_begin.clone();
    let on_tx_c = on_tx_commit.clone();
    let on_tx_r = on_tx_rollback.clone();

    let query_top_toolbar = div()
        .id("navicat-query-top-toolbar")
        // A button here does something with the text, so the keyboard stays there.
        .capture_any_mouse_down(|_, window, _| window.prevent_default())
        .w_full()
        .min_h(px(32.0))
        .px(px(8.0))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .bg(pal.content_bg.hsla())
        .border_b_1()
        .border_color(pal.separator.hsla())
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                // Another line in a narrow window, so that Commit and Rollback are never out of reach.
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(pal.toolbar_bg.hsla())
                        .border_1()
                        .border_color(pal.separator.hsla())
                        .child(ProviderIcon::new(state.db_type).size(14.0).connected(state.connection_id.is_some()))
                        .child(Text::caption(db_scope_label).weight(prism_ui::tokens::Weight::MEDIUM).truncate()),
                )
                .child(div().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(pal.separator.hsla()))
                .child(
                    div()
                        .id("q-run-btn")
                        .role(Role::Button)
                        .aria_label("Run")
                        .test_support()
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .h(px(24.0))
                        .px(px(6.0))
                        .rounded(px(4.0))
                        .hover(|s| s.bg(pal.hover_bg.hsla()))
                        .when(state.connection_id.is_some() && !state.running, |d| {
                            d.on_mouse_down(MouseButton::Left, move |_, w, cx| on_run(w, cx))
                        })
                        .child(NavIcon::new(NavIconKind::Run).size(13.0).dimmed(state.connection_id.is_none()))
                        .child(Text::caption("Run").weight(prism_ui::tokens::Weight::MEDIUM)),
                )
                .child(
                    Button::new("q-explain-btn", "Explain")
                        .ghost()
                        .small()
                        .on_click(move |_, w, cx| on_explain_tb(w, cx)),
                )
                .when(state.running, |d| {
                    d.child(
                        Button::new("q-cancel-btn", "Stop")
                            .destructive()
                            .small()
                            .on_click(move |_, w, cx| on_cancel_tb(w, cx)),
                    )
                })
                .child(div().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(pal.separator.hsla()))
                .child(
                    Button::new("q-save-btn", "Save")
                        .ghost()
                        .small()
                        .icon(IconName::BookmarkPlus)
                        .on_click(move |_, w, cx| on_save_tb(w, cx)),
                )
                .child(
                    Button::new("q-format-btn", "Format").ghost().small().on_click(move |_, w, cx| on_format_tb(w, cx)),
                )
                .when(supports_sql_query(state.db_type), |d| {
                    let query = query.clone();
                    let on_load = callbacks.on_builder_load.clone();
                    d.child(
                        Button::new("q-builder-btn", "Builder")
                            .small()
                            .when_else(state.builder_open, |b| b.tonal(), |b| b.ghost())
                            .disabled(state.connection_id.is_none())
                            .on_click(move |_, window, cx| {
                                let first = query.update(cx, |st, cx| {
                                    st.builder_open = !st.builder_open;
                                    cx.notify();
                                    let (db_type, schema) = (st.db_type, st.schema.clone());
                                    let first = st.builder.is_none();
                                    st.builder.get_or_insert_with(|| {
                                        cx.new(|cx| QueryBuilderState::new(db_type, schema, window, cx))
                                    });
                                    first
                                });
                                if first {
                                    on_load(window, cx);
                                }
                            }),
                    )
                })
                .when(supports_tx && !in_tx, |d| {
                    d.child(
                        Button::new("q-tx-begin", "Tx")
                            .ghost()
                            .small()
                            .disabled(state.connection_id.is_none())
                            .on_click(move |_, w, cx| on_tx_b(w, cx)),
                    )
                })
                .when(in_tx, |d| {
                    d.child(Badge::new("In Tx").status(Status::Warning).dot())
                        .child(
                            Button::new("q-tx-commit", "Commit")
                                .tonal()
                                .small()
                                .on_click(move |_, w, cx| on_tx_c(w, cx)),
                        )
                        .child(
                            Button::new("q-tx-rollback", "Rollback")
                                .destructive()
                                .small()
                                .on_click(move |_, w, cx| on_tx_r(w, cx)),
                        )
                }),
        )
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(6.0))
                .when(is_stale, |d| d.child(Badge::new("Edited").status(Status::Warning).plain()))
                .child(limit_menu),
        );

    // Navicat centered result-pill bar matching queryNameResult.png (Message | Summary | Result 1..N | Explain)
    let mut result_pills = div()
        .id("navicat-result-pills")
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .h(px(30.0))
        .px(px(space.sm))
        .gap(px(8.0))
        .bg(pal.toolbar_bg.hsla())
        .border_t_1()
        .border_b_1()
        .border_color(pal.separator.hsla());

    let pill_btn = |id: (&'static str, usize), label: String, active: bool, on_tap: crate::features::UiFn| {
        div()
            .id(id)
            .cursor_pointer()
            .h(px(21.0))
            .px(px(10.0))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .bg(if active { pal.result_pill_active_bg } else { Rgba::TRANSPARENT }.hsla())
            .when(!active, |d| d.hover(move |s| s.bg(pal.hover_bg.with_alpha(0.55).hsla())))
            .on_mouse_down(MouseButton::Left, move |_, w, cx| on_tap(w, cx))
            .child(audited_text(
                div()
                    .text_size(px(11.5))
                    .font_weight(if active { gpui_kit::FontWeight::SEMIBOLD } else { gpui_kit::FontWeight::MEDIUM })
                    .text_color(if active { pal.result_pill_active_fg } else { c.text }.hsla()),
                label,
            ))
            .into_any_element()
    };

    result_pills = result_pills
        .child(pill_btn(
            ("q-pill-msg", 0),
            "Message".to_string(),
            state.drawer_tab == 1,
            Rc::new({
                let q_c = query.clone();
                move |_, cx| {
                    q_c.update(cx, |s, cx| {
                        s.drawer_tab = 1;
                        cx.notify();
                    });
                }
            }),
        ))
        .child(pill_btn(
            ("q-pill-plan", 0),
            "Summary / Plan".to_string(),
            state.drawer_tab == 2,
            Rc::new({
                let q_c = query.clone();
                move |_, cx| {
                    q_c.update(cx, |s, cx| {
                        s.drawer_tab = 2;
                        cx.notify();
                    });
                }
            }),
        ));

    if state.results.is_empty() {
        result_pills = result_pills.child(pill_btn(
            ("q-pill-res", 0),
            "Result".to_string(),
            state.drawer_tab == 0,
            Rc::new({
                let q_c = query.clone();
                move |_, cx| {
                    q_c.update(cx, |s, cx| {
                        s.drawer_tab = 0;
                        cx.notify();
                    });
                }
            }),
        ));
    } else {
        for (ix, res) in state.results.iter().enumerate() {
            let label = if state.results.len() == 1 {
                format!("Result ({})", res.rows.len())
            } else {
                format!("Result {} ({})", ix + 1, res.rows.len())
            };
            result_pills = result_pills.child(pill_btn(
                ("q-pill-res", ix),
                label,
                state.drawer_tab == 0 && state.active_result_ix == ix,
                Rc::new({
                    let q_c = query.clone();
                    move |w, cx| {
                        q_c.update(cx, |s, cx| {
                            s.drawer_tab = 0;
                            s.active_result_ix = ix;
                            s.last_result = s.results.get(ix).cloned();
                            s.result_table = s.result_tables.get(ix).cloned().flatten();
                            s.subscribe_active_result_table(w, cx);
                            cx.notify();
                        });
                    }
                }),
            ));
        }
    }

    let drawer_body: AnyElement = match state.drawer_tab {
        0 => {
            let active_tbl = state
                .result_tables
                .get(state.active_result_ix)
                .and_then(|t| t.as_ref())
                .or(state.result_table.as_ref());
            let body = div().flex_1().min_h_0().flex().flex_col();
            match active_tbl {
                Some(tbl) => body.child(div().flex_1().min_h_0().child(render_result_table(tbl))).into_any_element(),
                None => div()
                    .flex_1()
                    .min_h_0()
                    .child(EmptyState::new(IconName::Terminal, "Ready to execute").message(format!(
                        "Click Run or press {}↵ to execute the current SQL statement.",
                        crate::platform::mod_key_symbol()
                    )))
                    .into_any_element(),
            }
        }
        1 => div()
            .flex_1()
            .min_h_0()
            .p(px(space.xs))
            .child(LogView::new("query-log-view", state.logs.clone()).follow(true))
            .into_any_element(),
        _ => div()
            .flex_1()
            .min_h_0()
            .p(px(space.sm))
            .flex()
            .flex_col()
            .gap(px(space.xs))
            .when(!state.plan_steps.is_empty(), |d| {
                let entity = query.clone();
                let switch = SegmentedControl::new("q-plan-view")
                    .size(ControlSize::Small)
                    .options(["Tree", "As Sent"])
                    .selected(usize::from(state.plan_as_sent))
                    .on_select(move |ix, _, cx| {
                        entity.update(cx, |st, cx| {
                            st.plan_as_sent = ix == 1;
                            cx.notify();
                        });
                    });
                let measure = callbacks.on_measure.clone();
                let measures = matches!(state.db_type, DatabaseType::Postgres | DatabaseType::Mysql);
                d.child(div().flex().flex_shrink_0().gap(px(8.0)).child(switch).when(measures, |d| {
                    d.child(
                        Button::new("q-plan-measure", "Run and Measure…")
                            .outline()
                            .small()
                            .disabled(state.running)
                            .on_click(move |_, window, cx| measure(window, cx)),
                    )
                }))
            })
            .child(
                div().flex_1().min_h_0().child(match (&state.plan_table, &state.plan_text) {
                    _ if !state.plan_steps.is_empty() && !state.plan_as_sent => {
                        plan::render_plan_steps(&state.plan_steps, cx)
                    }
                    (Some(tbl), _) => render_result_table(tbl),
                    (None, Some(plan)) => audited_text(
                        div()
                            .font_family(cx.prism().mono_font())
                            .text_size(px(tokens.typography.mono.size))
                            .text_color(c.text.hsla()),
                        plan.clone(),
                    )
                    .into_any_element(),
                    (None, None) => EmptyState::new(IconName::GitBranch, "No execution plan")
                        .message("Click Explain in the toolbar to view query execution plan.")
                        .into_any_element(),
                }),
            )
            .into_any_element(),
    };

    let export_menu =
        state.result_table.clone().filter(|table| !table.read(cx).delegate().rows.is_empty()).map(|table| {
            MenuButton::new(
                "q-result-export",
                Button::new("q-result-export-btn", "Copy As").ghost().small().icon(IconName::Copy),
                move |menu, _, _| {
                    let table = table.clone();
                    copy_items(menu, move |cx| table.read(cx).delegate().block_in_use())
                },
            )
        });

    let selected = state.result_table.as_ref().and_then(|table| table.read(cx).delegate().summary());
    let metrics_text: SharedString = match (state.last_result.as_ref(), state.elapsed_ms) {
        _ if selected.is_some() => selected.unwrap_or_default(),
        (Some(r), Some(ms)) => format!("{} rows · {ms} ms", r.rows.len()).into(),
        _ if state.running => "Running…".into(),
        _ => String::new().into(),
    };

    let sub_bar = div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .h(px(28.0))
        .px(px(8.0))
        .gap(px(6.0))
        .bg(pal.content_bg.hsla())
        .border_b_1()
        .border_color(pal.separator.hsla())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    Button::new("q-sub-data", "Data")
                        .small()
                        .when_else(state.drawer_tab == 0, |b| b.tonal(), |b| b.ghost())
                        .on_click({
                            let q_c = query.clone();
                            move |_, _, cx| {
                                q_c.update(cx, |q, cx| {
                                    q.drawer_tab = 0;
                                    cx.notify();
                                });
                            }
                        }),
                )
                .child(
                    Button::new("q-sub-info", "Info")
                        .small()
                        .when_else(state.drawer_tab != 0, |b| b.tonal(), |b| b.ghost())
                        .on_click({
                            let q_c = query.clone();
                            move |_, _, cx| {
                                q_c.update(cx, |q, cx| {
                                    q.drawer_tab = 1;
                                    cx.notify();
                                });
                            }
                        }),
                ),
        )
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    Text::caption(format!("Ln {}, Col {}", cursor.line + 1, cursor.character + 1))
                        .tone(Tone::Secondary),
                )
                .child(Text::caption(metrics_text).tone(Tone::Secondary).truncate()),
        )
        .child(
            div().flex().flex_shrink_0().items_center().gap(px(4.0)).children(export_menu).child(
                IconButton::new("q-inspect-btn", IconName::PanelRight, "Inspect selected row")
                    .small()
                    .variant(ButtonVariant::Ghost)
                    .disabled(state.inspected_cell.is_none())
                    .on_click(move |_, window, cx| on_inspect(window, cx)),
            ),
        );

    let drawer = div()
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(result_pills)
        .when_some(state.error.clone(), |d, err| d.child(div().p(px(space.xs)).child(Banner::new(Status::Danger, err))))
        .child(sub_bar)
        .child(drawer_body);

    let builder = state.builder.clone().filter(|_| state.builder_open);
    let (place, names) = (query.clone(), query.clone());
    let text = div()
        .id("query-text")
        .debug_selector(|| "query-text".into())
        .size_full()
        .can_drop(move |dragged, _, cx| {
            dragged.downcast_ref().is_some_and(|dragged| place.read(cx).is_place_of(dragged))
        })
        .on_drop::<DraggedTables>(move |dragged, window, cx| {
            names.update(cx, |st, cx| st.insert_names(dragged, window, cx));
        })
        .child(CodeEditor::new(&state.editor));
    let text = completion::with_keys(text, query);
    let form = state.parameters.read(cx);
    let has_parameters = !form.is_empty();
    let alone = has_parameters && form.alone;
    let text = div()
        .size_full()
        .flex()
        .flex_col()
        .when(!alone, |d| d.child(div().flex_1().min_h_0().child(text)).child(completion::render_guide(query, cx)))
        .when(has_parameters, |d| d.child(state.parameters.clone()));
    let body = match builder {
        Some(builder) => builder_view::render_query_builder(query, &builder, callbacks.on_builder_load, cx),
        None => v_resizable("query-vsplit")
            .child(resizable_panel().child(text))
            .child(resizable_panel().size(px(280.0)).child(drawer))
            .into_any_element(),
    };

    div()
        .id("query-workspace-root")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(query_top_toolbar)
        .child(div().flex_1().min_h_0().child(body))
        .into_any_element()
}

fn byte_offset_at_line_col(text: &str, line: usize, character: usize) -> usize {
    let mut cur_line = 0usize;
    let mut line_start = 0usize;
    for (ix, ch) in text.char_indices() {
        if cur_line == line {
            line_start = ix;
            break;
        }
        if ch == '\n' {
            cur_line += 1;
            line_start = ix + 1;
        }
    }
    if cur_line < line {
        return text.len();
    }
    let slice = &text[line_start..];
    slice.char_indices().nth(character).map(|(off, _)| line_start + off).unwrap_or(text.len())
}

pub fn execution_result_matches(
    active_seq: u64,
    tab_conn_id: Option<&str>,
    result_seq: u64,
    result_conn_id: &str,
) -> bool {
    active_seq == result_seq && tab_conn_id == Some(result_conn_id)
}

fn now_hms() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::execution_result_matches;

    #[test]
    fn sequence_and_connection_guard_rejects_stale_or_foreign_results() {
        assert!(execution_result_matches(2, Some("pg-1"), 2, "pg-1"));
        assert!(!execution_result_matches(2, Some("pg-1"), 1, "pg-1"));
        assert!(!execution_result_matches(2, Some("pg-2"), 2, "pg-1"));
        assert!(!execution_result_matches(2, None, 2, "pg-1"));
    }
}
