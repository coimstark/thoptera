use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use dbx_core::data_compare::DataCompareFromTablesOptions;
use dbx_core::history::HistoryEntry;
use dbx_core::mcp_access::McpConfirmPolicy;
use dbx_sql::sql_risk::{SqlRisk, classify_sql_risk_for_database, is_dangerous_sql_for_database};
use dbx_types::models::connection::{ConnectionConfig, DatabaseType};
use gpui_kit::{Context, Entity, EntityId, Focusable as _, Window, prelude::*};
use prism_ui::prelude::*;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::app::parameters::QueryParameters;
use crate::app::{
    AppServices, DocsExportFormat, TablePageQuery, append_query_history, apply_grid_save, begin_manual_tx,
    build_table_page_sql, commit_manual_tx, compare_data_tables_live, compare_schemas, connect_connection,
    count_table_rows, databases_of, delete_connection, deploy_schema_diff, disconnect_connection, execute_bound_sql,
    execute_in_manual_tx, execute_multi_sql, explain_sql, export_database_docs, failed_statement, fetch_table_page,
    first_schema, get_all_columns, get_columns, get_table_ddl, list_foreign_keys, list_foreign_keys_for_database,
    list_functions, list_schemas, list_tables, load_builder_catalog, load_connections, load_query_history,
    load_saved_sql, load_session, load_table_structure, needs_password, rollback_manual_tx, rolled_back_notice,
    save_connection, save_session, start_backup_worker, test_connection, unlock_connection_writes,
};
use crate::components::toast;
use crate::components::{confirm_destructive_sql, install_secret_prompts, install_ssh_prompts, prompt_password};
use crate::features::connections::ConnectionTestOutcome;
use crate::features::data_grid::{DataGridViewState, GridLayout, PageTarget, ReferencedRow};
use crate::features::diagrams::ErDiagramState;
use crate::features::explorer::ExplorerQueryEntry;
use crate::features::query::QueryTabState;
use crate::features::query::completion::changes_structure;
use crate::features::schema::{DataCompareState, SchemaDiffState, TableStructureState};
use crate::persistence::{SafetyPreferences, SavedTab, WorkspaceSession};
use crate::platform::files::{choose_folder, unused_path};
use crate::tasks::{DbRuntime, TaskKind, TaskStatus};
use crate::theme::ThemePreference;

use super::fixtures::empty_query_result;
use super::routing_multi_model::{CapabilityWorkbench, unsaved_value, workbench_kind_for_db};
use super::{DocumentTab, RightDockMode, ThopteraWorkspace, WorkspaceSurface, in_own_window, succeeded};
use crate::features::schema::unread_parts;

const SESSION_AUTOSAVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

/// What a new query tab starts with. Oracle and Tibero want a table to select from.
fn sample_sql(db_type: DatabaseType) -> String {
    let from = if matches!(db_type, DatabaseType::Oracle | DatabaseType::Tibero) { " FROM DUAL" } else { "" };
    format!("-- Press {}↵ to run statement\nSELECT 1 AS ok{from};\n", crate::platform::mod_key_symbol())
}

/// What follows once a connection is open.
#[derive(Clone)]
enum After {
    Load(Entity<DataGridViewState>),
    OpenDefault,
    /// The tabs stay as they are.
    Stay,
}

impl ThopteraWorkspace {
    // Explorer tree actions are wired directly via ExplorerCallbacks on render.

    pub fn load_initial_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.report_unavailable_profile(window, cx) {
            return;
        }
        let Ok(state) = cx.global::<AppServices>().app_state() else {
            return;
        };
        let rt = cx.global::<DbRuntime>();
        let cancel = CancellationToken::new();
        let state_load = state.clone();
        let fut = rt.run(cancel, move |_| async move {
            let conns = load_connections(state_load.clone()).await?;
            let session = load_session(state_load).await;
            Ok::<_, String>((conns, session))
        });

        cx.spawn_in(window, async move |this, cx| {
            let loaded = match fut.await {
                Ok(loaded) => loaded,
                Err(err) => {
                    let _ = in_own_window(&this, cx, |_, window, cx| {
                        toast(window, cx, Status::Danger, "Saved connections could not be loaded", Some(err.into()));
                    });
                    return;
                }
            };
            {
                let (conns, session) = loaded;
                let _ = in_own_window(&this, cx, |ws, window, cx| {
                    ws.connections = conns;
                    ws.favorites = session.favorites.into_iter().collect();
                    ws.recents = session.recent_connections;
                    ws.snippets = session.snippets;
                    ws.update_prefs = session.updates;
                    ws.share_snippets(cx);
                    ws.sidebar_collapsed = session.sidebar_collapsed;
                    if session.sidebar_width >= 180.0 {
                        ws.sidebar_width = session.sidebar_width;
                    }
                    if session.right_dock_width >= 280.0 {
                        ws.right_dock_width = session.right_dock_width;
                    }
                    ws.right_dock =
                        if session.inspector_open { RightDockMode::Inspector } else { RightDockMode::Closed };
                    ws.groups = session.groups;
                    ws.safety_prefs = session.safety;
                    ws.grid_column_widths = session.grid_column_widths;
                    ws.grid_layouts = session.grid_layouts;
                    ws.query_parameters = session.query_parameters;
                    ws.default_page_size = session.default_page_size.clamp(25, 1000);
                    ws.locale = session.locale;
                    let valid_active_id =
                        session.active_connection_id.filter(|id| ws.connections.iter().any(|c| &c.id == id));
                    ws.active_connection_id = valid_active_id.clone();
                    ws.active_database = if valid_active_id.is_some() { session.active_database } else { None };
                    let mut settings = session.theme.to_prism_settings();
                    if let Some(mode) = cx.try_global::<crate::theme::CliColorModeOverride>().and_then(|g| g.0) {
                        settings.color_mode = mode;
                    }
                    crate::platform::sync_platform_color_mode(settings.color_mode);
                    Prism::update(cx, |s| *s = settings);
                    let mut restored_active_tab = None;
                    for (saved_ix, saved) in session.tabs.into_iter().enumerate() {
                        let tabs_before = ws.tabs.len();
                        let mut saved = saved;
                        // Until 0.1.2 a tab of Tibero named a schema here.
                        let cfg = ws.connections.iter().find(|c| Some(&c.id) == saved.connection_id.as_ref());
                        if let Some(cfg) = cfg.filter(|c| c.db_type == DatabaseType::Tibero) {
                            saved.database = cfg.database.clone();
                        }
                        match saved.kind.as_str() {
                            "grid" => {
                                if let (Some(conn_id), Some(table)) = (saved.connection_id, saved.table) {
                                    ws.restore_table_tab(
                                        &conn_id,
                                        saved.database.unwrap_or_default(),
                                        saved.schema.unwrap_or_default(),
                                        table,
                                        window,
                                        cx,
                                    );
                                }
                            }
                            "query" => {
                                let db_type = saved
                                    .connection_id
                                    .as_deref()
                                    .and_then(|id| ws.connections.iter().find(|c| c.id == id))
                                    .map(|c| c.db_type)
                                    .unwrap_or(DatabaseType::Postgres);
                                let q = cx.new(|cx| {
                                    QueryTabState::new(
                                        saved.title,
                                        saved.connection_id,
                                        db_type,
                                        saved.database.unwrap_or_default(),
                                        saved.schema.unwrap_or_default(),
                                        saved.sql.unwrap_or_default(),
                                        window,
                                        cx,
                                    )
                                });
                                q.update(cx, |q, cx| {
                                    q.saved_id = saved.saved_id;
                                    if let Some(kept) = saved.parameters {
                                        q.parameters.update(cx, |form, cx| form.restore(kept, window, cx));
                                    }
                                    if saved.unsaved {
                                        q.kept_sql.clear();
                                    }
                                });
                                ws.tabs.push(DocumentTab::Query(q));
                            }
                            "assistant" => ws.open_assistant_tab(window, cx),
                            "monitoring" => ws.open_monitoring_tab(window, cx),
                            "transfer" => ws.open_transfer_tab(window, cx),
                            "backup" => ws.open_backup_tab(window, cx),
                            _ => {}
                        }
                        // Tabs whose connection no longer exists are skipped, so saved
                        // positions cannot be reused as indices directly.
                        if saved_ix == session.active_tab && ws.tabs.len() > tabs_before {
                            restored_active_tab = Some(tabs_before);
                        }
                    }
                    if let Some(active) = restored_active_tab {
                        ws.active_tab = active;
                    }
                    ws.sync_assistant_context(cx);
                    ws.session_ready = true;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn persist_session(&self, cx: &App) {
        // Detached on purpose: the runtime finishes the write on its own.
        drop(self.save_session_snapshot(self.session_snapshot(cx), cx));
    }

    pub(super) fn save_session_snapshot(
        &self,
        session: WorkspaceSession,
        cx: &App,
    ) -> Option<impl std::future::Future<Output = ()> + use<>> {
        if !self.session_ready {
            return None;
        }
        let state = cx.global::<AppServices>().app_state().ok()?;
        let task = cx.global::<DbRuntime>().handle().spawn(async move {
            if let Err(err) = save_session(state, &session).await {
                tracing::warn!("the workspace session could not be saved: {err}");
            }
        });
        Some(async move {
            let _ = task.await;
        })
    }

    /// Keeps the session current without relying on the user to trigger a save:
    /// on a short interval, when the window closes and when the application quits.
    pub(super) fn install_lifecycle_handlers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let services = cx.global::<AppServices>();
        if let Ok(state) = services.app_state() {
            let data_dir = services.data_dir.clone();
            let storage = state.storage.clone();
            cx.global::<DbRuntime>()
                .handle()
                .spawn(async move { start_backup_worker(state, &data_dir, CancellationToken::new()) });
            install_ssh_prompts(window, cx);
            install_secret_prompts(&storage, window, cx);
        }

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SESSION_AUTOSAVE_INTERVAL).await;
                let alive = this.update(cx, |ws, cx| {
                    let snapshot = ws.session_snapshot(cx);
                    if ws.session_ready && ws.last_saved_session.as_ref() != Some(&snapshot) {
                        drop(ws.save_session_snapshot(snapshot.clone(), cx));
                        ws.last_saved_session = Some(snapshot);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        // Whatever took the text that had the keyboard away, shortcuts need somebody who has it.
        self._subs.push(cx.on_focus_lost(window, |ws, window, cx| {
            if !gpui_kit::component::WindowExt::has_active_dialog(window, cx) {
                ws.focus_document(window, cx);
            }
        }));
        self._subs.push(cx.on_app_quit(|ws, cx| {
            let save = ws.save_session_snapshot(ws.session_snapshot(cx), cx);
            async move {
                if let Some(save) = save {
                    save.await;
                }
            }
        }));

        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let Some(ws) = weak.upgrade() else { return true };
            ws.update(cx, |ws, cx| ws.request_quit(window, cx));
            false
        });

        let weak = cx.entity().downgrade();
        App::on_action(cx, move |_: &crate::commands::Quit, cx| {
            let weak = weak.clone();
            // The window that dispatched the action is still borrowed here.
            cx.defer(move |cx| {
                let Some(ws) = weak.upgrade() else { return cx.quit() };
                let asked = ws.read(cx).main_window.is_some_and(|main| {
                    main.update(cx, |_, window, cx| {
                        window.activate_window();
                        ws.update(cx, |ws, cx| ws.request_quit(window, cx));
                    })
                    .is_ok()
                });
                if !asked {
                    cx.quit();
                }
            });
        });
    }

    /// Quits, asking first when that would lose uncommitted work.
    pub fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let losses = self.losses(cx);
        if losses.is_empty() {
            cx.quit();
            return;
        }
        confirm(window, cx, "Quit and lose uncommitted work?", losses.join("\n"), "Quit", true, |_, cx| cx.quit());
    }

    /// Describes work in `tab` that closing it would throw away.
    pub(super) fn pending_work(tab: &DocumentTab, cx: &App) -> Option<String> {
        match tab {
            DocumentTab::DataGrid(grid) => {
                let grid = grid.read(cx);
                let staged = grid.staged_count(cx);
                (staged > 0).then(|| format!("{}: {staged} uncommitted row change(s)", grid.table))
            }
            DocumentTab::Query(query) => {
                let query = query.read(cx);
                let running =
                    query.running.then_some("a statement is still running (it is stopped; what it did may stay)");
                let open = query.txn_session_id.is_some().then_some("open transaction (will be rolled back)");
                let losses: Vec<_> =
                    running.into_iter().chain(open).map(|loss| format!("{}: {loss}", query.title)).collect();
                (!losses.is_empty()).then(|| losses.join("\n"))
            }
            DocumentTab::Document(doc) => {
                let doc = doc.read(cx);
                let collection = doc.selected_collection.as_deref().unwrap_or_default();
                doc.has_unsaved_edit(cx).then(|| format!("{collection}: a changed document"))
            }
            DocumentTab::Redis(redis) => unsaved_value(redis, cx),
            DocumentTab::Tool(tool) => tool.busy(cx).map(|busy| format!("{}: {busy}", tool.title)),
            _ => None,
        }
    }

    /// Closes a tab, asking first when it holds uncommitted changes and rolling back
    /// its manual transaction so that no locks stay behind on the server.
    pub fn request_close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else { return };
        // The session keeps the text of open queries, so only closing one can lose it.
        let unsaved = match tab {
            DocumentTab::Query(query) if query.read(cx).has_unsaved_sql(cx) => {
                Some(format!("{}: SQL that is not saved", query.read(cx).title))
            }
            _ => None,
        };
        let Some(loss) = Self::pending_work(tab, cx).into_iter().chain(unsaved).reduce(|a, b| format!("{a}\n{b}"))
        else {
            self.close_tab_at(ix, cx);
            // The text that had the keyboard may be gone, and shortcuts need somebody who has it.
            self.focus_document(window, cx);
            return;
        };
        let id = tab.entity_id();
        let this = cx.entity().downgrade();
        confirm(window, cx, "Close and lose this work?", loss, "Discard and Close", true, move |window, cx| {
            let _ = this.update(cx, |ws, cx| {
                // Other tabs may have been opened or closed while the dialog was up.
                let Some(ix) = ws.tabs.iter().position(|tab| tab.entity_id() == id) else { return };
                if let Some(DocumentTab::Query(query)) = ws.tabs.get(ix).cloned() {
                    ws.rollback_query_tx(query, window, cx);
                }
                ws.close_tab_at(ix, cx);
                // The dialog gives the keyboard back to the text that is gone, so this comes after it.
                cx.defer_in(window, |ws, window, cx| ws.focus_document(window, cx));
            });
        });
    }

    pub(super) fn session_snapshot(&self, cx: &App) -> WorkspaceSession {
        let tabs: Vec<SavedTab> = self
            .tabs
            .iter()
            .filter_map(|tab| match tab {
                DocumentTab::Query(q) => {
                    let st = q.read(cx);
                    Some(SavedTab {
                        kind: "query".into(),
                        title: st.title.clone(),
                        connection_id: st.connection_id.clone(),
                        database: Some(st.database.clone()),
                        schema: Some(st.schema.clone()),
                        table: None,
                        sql: Some(st.editor.read(cx).value().to_string()),
                        unsaved: st.has_unsaved_sql(cx),
                        saved_id: st.saved_id.clone(),
                        parameters: Some(st.parameters.read(cx).kept()).filter(|kept| *kept != Default::default()),
                    })
                }
                DocumentTab::DataGrid(g) => {
                    let st = g.read(cx);
                    Some(SavedTab {
                        kind: "grid".into(),
                        title: st.table.clone(),
                        connection_id: Some(st.connection_id.clone()),
                        database: Some(st.database.clone()),
                        schema: Some(st.schema.clone()),
                        table: Some(st.table.clone()),
                        sql: None,
                        unsaved: false,
                        saved_id: None,
                        parameters: None,
                    })
                }
                DocumentTab::Monitoring(_) => {
                    Some(SavedTab { kind: "monitoring".into(), title: "Monitor".into(), ..Default::default() })
                }
                DocumentTab::Transfer(_) => {
                    Some(SavedTab { kind: "transfer".into(), title: "Transfer".into(), ..Default::default() })
                }
                DocumentTab::Backup(_) => {
                    Some(SavedTab { kind: "backup".into(), title: "Backups".into(), ..Default::default() })
                }
                DocumentTab::Assistant(_) => {
                    Some(SavedTab { kind: "assistant".into(), title: "AI Assistant".into(), ..Default::default() })
                }
                DocumentTab::Structure(_)
                | DocumentTab::SchemaDiff(_)
                | DocumentTab::DataCompare(_)
                | DocumentTab::ErDiagram(_)
                | DocumentTab::Redis(_)
                | DocumentTab::Document(_)
                | DocumentTab::Vector(_)
                | DocumentTab::KvAdmin(_)
                | DocumentTab::Messaging(_)
                | DocumentTab::Tool(_)
                | DocumentTab::Administration(_) => None,
            })
            .collect();

        WorkspaceSession {
            sidebar_collapsed: self.sidebar_collapsed,
            sidebar_width: self.sidebar_width,
            right_dock_width: self.right_dock_width,
            inspector_open: self.right_dock == RightDockMode::Inspector,
            active_connection_id: self.active_connection_id.clone(),
            active_database: self.active_database.clone(),
            active_tab: self.active_tab,
            tabs,
            favorites: self.favorites.iter().cloned().collect(),
            recent_connections: self.recents.clone(),
            groups: self.groups.clone(),
            theme: ThemePreference::from_prism_settings(cx.prism().settings()),
            locale: self.locale,
            safety: self.safety_prefs.clone(),
            grid_column_widths: self.grid_column_widths.clone(),
            grid_layouts: self.current_grid_layouts(cx),
            query_parameters: self.current_query_parameters(cx),
            default_page_size: self.default_page_size,
            snippets: self.snippets.clone(),
            updates: self.update_prefs.clone(),
        }
    }

    pub fn connect_and_open(&mut self, cfg: ConnectionConfig, window: &mut Window, cx: &mut Context<Self>) {
        self.connect_then(cfg, After::OpenDefault, window, cx);
    }

    /// Loads a grid, opening its connection first if this session has not done so.
    pub fn connect_and_reload_grid(
        &mut self,
        grid: &Entity<DataGridViewState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let conn_id = grid.read(cx).connection_id.clone();
        let closed = !self.connected_ids.contains(&conn_id);
        match self.connections.iter().find(|c| c.id == conn_id).cloned().filter(|_| closed) {
            Some(cfg) => self.connect_then(cfg, After::Load(grid.clone()), window, cx),
            None => self.reload_grid(grid, window, cx),
        }
    }

    /// Closes the connection to the server. Tabs and their text stay; what the server would undo is
    /// named first. With `reopen` a new connection takes its place.
    pub fn request_close_connection(&mut self, id: String, reopen: bool, window: &mut Window, cx: &mut Context<Self>) {
        let of_connection = |tab: &&DocumentTab| matches!(tab, DocumentTab::Query(q) if q.read(cx).connection_id.as_deref() == Some(id.as_str()));
        let losses: Vec<_> =
            self.tabs.iter().filter(of_connection).filter_map(|tab| Self::pending_work(tab, cx)).collect();
        if losses.is_empty() {
            self.close_connection(id, reopen, window, cx);
            return;
        }
        let (question, verb) = if reopen {
            ("Reconnect and lose uncommitted work?", "Reconnect")
        } else {
            ("Close the connection and lose uncommitted work?", "Close Connection")
        };
        let this = cx.entity().downgrade();
        confirm(window, cx, question, losses.join("\n"), verb, true, move |window, cx| {
            let _ = this.update(cx, |ws, cx| ws.close_connection(id.clone(), reopen, window, cx));
        });
    }

    fn close_connection(&mut self, id: String, reopen: bool, window: &mut Window, cx: &mut Context<Self>) {
        let closed = move |ws: &mut Self, id: &str, cx: &mut Context<Self>| {
            ws.connected_ids.remove(id);
            if !reopen && ws.active_connection_id.as_deref() == Some(id) {
                ws.active_connection_id = None;
                ws.active_database = None;
            }
            ws.sync_assistant_context(cx);
            ws.persist_session(cx);
            cx.notify();
        };
        let Ok(state) = cx.global::<AppServices>().app_state() else {
            closed(self, &id, cx);
            return;
        };
        let queries: Vec<_> = self
            .tabs
            .iter()
            .filter_map(|tab| match tab {
                DocumentTab::Query(query) if query.read(cx).connection_id.as_deref() == Some(id.as_str()) => {
                    Some(query.clone())
                }
                _ => None,
            })
            .collect();
        for query in &queries {
            self.cancel_query(query.entity_id());
            query.update(cx, |query, _| query.closed = true);
        }
        let connection = id.clone();
        let fut =
            cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| disconnect_connection(state, connection));
        cx.spawn_in(window, async move |this, cx| {
            let Some(()) = succeeded(fut.await, "The connection was not closed", cx) else {
                let _ = in_own_window(&this, cx, |_, _, cx| {
                    for query in queries {
                        query.update(cx, |query, _| query.closed = false);
                    }
                });
                return;
            };
            let _ = in_own_window(&this, cx, |ws, window, cx| {
                // The server has rolled back what was open.
                for query in queries {
                    query.update(cx, |query, cx| {
                        query.txn_session_id = None;
                        cx.notify();
                    });
                }
                closed(ws, &id, cx);
                if let Some(cfg) = ws.connections.iter().find(|cfg| cfg.id == id).filter(|_| reopen).cloned() {
                    ws.connect_then(cfg, After::Stay, window, cx);
                }
            });
        })
        .detach();
    }

    /// Connects, then does what `after` says.
    fn connect_then(&mut self, cfg: ConnectionConfig, after: After, window: &mut Window, cx: &mut Context<Self>) {
        if self.report_unavailable_profile(window, cx) {
            return;
        }
        let Ok(state) = cx.global::<AppServices>().app_state() else {
            self.active_connection_id = Some(cfg.id.clone());
            self.connected_ids.insert(cfg.id.clone());
            self.active_surface = WorkspaceSurface::Workspace;
            let _ = self.explorer_for_connection(&cfg, window, cx);
            self.sync_assistant_context(cx);
            cx.notify();
            return;
        };
        let known =
            state.configs.try_read().is_ok_and(|live| live.get(&cfg.id).is_some_and(|c| !c.password.is_empty()));
        if needs_password(&cfg) && !known {
            let this = cx.entity().downgrade();
            let (name, account) = (cfg.name.clone(), cfg.username.clone());
            prompt_password(window, cx, name.into(), account.into(), move |password, window, cx| {
                let cfg = ConnectionConfig { password, ..cfg.clone() };
                let _ = this.update(cx, |ws, cx| ws.connect_then(cfg, after.clone(), window, cx));
            });
            return;
        }
        let task_id = Uuid::new_v4().to_string();
        let cancel =
            self.tracker.start(&task_id, format!("Connect {}", cfg.name), TaskKind::Connect, Some(cfg.id.clone()));
        let rt = cx.global::<DbRuntime>();
        let cfg_clone = cfg.clone();
        let fut = rt.run(cancel, move |_| connect_connection(state, cfg_clone));
        let front = self.front_document().map(DocumentTab::entity_id);
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res = fut.await;
            let _ = in_own_window(&this, cx, |ws, window, cx| {
                cx.notify();
                match res {
                    Ok(dbs) => {
                        ws.tracker.finish(&task_id, TaskStatus::Completed, None);
                        ws.connected_ids.insert(cfg.id.clone());
                        for tab in &ws.tabs {
                            let DocumentTab::Query(query) = tab else { continue };
                            query.update(cx, |query, _| {
                                query.closed &= query.connection_id.as_ref() != Some(&cfg.id);
                            });
                        }
                        ws.active_connection_id = Some(cfg.id.clone());
                        ws.recents.retain(|id| id != &cfg.id);
                        ws.recents.insert(0, cfg.id.clone());
                        ws.recents.truncate(12);
                        let default_db = cfg
                            .database
                            .clone()
                            .filter(|s| !s.is_empty())
                            .or_else(|| dbs.first().map(|d| d.name.clone()))
                            .unwrap_or_else(|| "main".into());
                        ws.active_database = Some(default_db.clone());
                        let exp = ws.explorer_for_connection(&cfg, window, cx);
                        exp.update(cx, |exp, cx| {
                            exp.schemas_by_db.clear();
                            exp.tables_by_scope.clear();
                            exp.set_databases(dbs, cx);
                        });
                        match &after {
                            After::Load(grid) => {
                                let database = grid.read(cx).database.clone();
                                ws.active_database = Some(database.clone());
                                ws.reload_grid(grid, window, cx);
                                ws.fetch_schemas_for_connection(cfg.id.clone(), database, window, cx);
                            }
                            After::Stay => {
                                ws.fetch_schemas_for_connection(cfg.id.clone(), default_db.clone(), window, cx);
                            }
                            After::OpenDefault => {
                                // Whoever opened something else meanwhile keeps it in front.
                                let now = ws
                                    .front_document()
                                    .map(DocumentTab::entity_id)
                                    .filter(|now| Some(now) != front.as_ref());
                                ws.open_default_tab_for_connection(&cfg, &default_db, window, cx);
                                if let Some(ix) = now.and_then(|id| ws.tabs.iter().position(|t| t.entity_id() == id)) {
                                    ws.active_tab = ix;
                                    ws.objects_tab_active = false;
                                }
                            }
                        }
                        ws.load_restored(window, cx);
                        ws.refresh_explorer_library(&cfg.id, window, cx);
                        ws.sync_assistant_context(cx);
                        ws.persist_session(cx);
                        toast(window, cx, Status::Success, format!("Connected to {}", cfg.name), None);
                    }
                    Err(err) => {
                        ws.tracker.finish(&task_id, TaskStatus::Failed, Some(err.clone()));
                        toast(window, cx, Status::Danger, "Connection failed", Some(err.into()));
                    }
                }
            });
        })
        .detach();
    }

    pub fn test_connection_cfg(&mut self, cfg: ConnectionConfig, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else {
            return;
        };
        let cfg_id = cfg.id.clone();
        self.connection_center.update(cx, |cc, cx| {
            cc.testing_ids.insert(cfg_id.clone());
            cx.notify();
        });
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| test_connection(state, cfg));
        let editor_opt = self.connection_center.read(cx).editor.clone();
        let standalone_editor_opt = self.standalone_editor.clone();
        let center = self.connection_center.clone();

        cx.spawn_in(window, async move |this, cx| {
            let res = fut.await;
            let _ = in_own_window(&this, cx, |_, window, cx| match res {
                Ok(out) => {
                    let msg = format!("{} ({} ms)", out.message, out.elapsed_ms);
                    center.update(cx, |cc, cx| {
                        cc.testing_ids.remove(&cfg_id);
                        cc.test_outcomes.insert(
                            cfg_id.clone(),
                            ConnectionTestOutcome {
                                ok: true,
                                latency_ms: out.elapsed_ms as u64,
                                summary: out.message.into(),
                            },
                        );
                        cx.notify();
                    });
                    for ed in [&editor_opt, &standalone_editor_opt].into_iter().flatten() {
                        ed.update(cx, |s, cx| {
                            s.testing = false;
                            s.test_result = Some((true, msg.clone().into()));
                            cx.notify();
                        });
                    }
                    toast(window, cx, Status::Success, "Test Connection", Some(msg.into()));
                }
                Err(err) => {
                    center.update(cx, |cc, cx| {
                        cc.testing_ids.remove(&cfg_id);
                        cc.test_outcomes.insert(
                            cfg_id.clone(),
                            ConnectionTestOutcome { ok: false, latency_ms: 0, summary: err.clone().into() },
                        );
                        cx.notify();
                    });
                    for ed in [&editor_opt, &standalone_editor_opt].into_iter().flatten() {
                        ed.update(cx, |s, cx| {
                            s.testing = false;
                            s.test_result = Some((false, err.clone().into()));
                            cx.notify();
                        });
                    }
                    toast(window, cx, Status::Danger, "Test Connection Failed", Some(err.into()));
                }
            });
        })
        .detach();
    }

    pub fn save_connection_cfg(&mut self, cfg: ConnectionConfig, window: &mut Window, cx: &mut Context<Self>) {
        if self.report_unavailable_profile(window, cx) {
            return;
        }
        let Ok(state) = cx.global::<AppServices>().app_state() else {
            if let Some(slot) = self.connections.iter_mut().find(|c| c.id == cfg.id) {
                *slot = cfg;
            } else {
                self.connections.push(cfg);
            }
            cx.notify();
            return;
        };
        let rt = cx.global::<DbRuntime>();
        let name = cfg.name.clone();
        let fut = rt.run(CancellationToken::new(), move |_| save_connection(state, cfg));
        cx.spawn_in(window, async move |this, cx| {
            let res = fut.await;
            let _ = in_own_window(&this, cx, |ws, window, cx| match res {
                Ok(list) => {
                    ws.connections = list;
                    toast(window, cx, Status::Success, format!("Saved {name}"), None);
                    cx.notify();
                }
                Err(err) => {
                    toast(window, cx, Status::Danger, "Save failed", Some(err.into()));
                }
            });
        })
        .detach();
    }

    pub fn delete_connection_id(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.report_unavailable_profile(window, cx) {
            return;
        }
        let Ok(state) = cx.global::<AppServices>().app_state() else {
            self.connections.retain(|c| c.id != id);
            self.connected_ids.remove(&id);
            if self.active_connection_id.as_deref() == Some(&id) {
                self.active_connection_id = None;
                self.active_database = None;
            }
            self.sync_assistant_context(cx);
            cx.notify();
            return;
        };
        let Some(name) = self.connections.iter().find(|c| c.id == id).map(|c| c.name.clone()) else { return };
        let this = cx.entity().downgrade();
        confirm_destructive_sql(
            window,
            cx,
            format!("Delete the connection {name}?"),
            "Its settings and saved password are removed from Thoptera. The database itself is not changed.",
            "Delete Connection",
            move |window, cx| {
                let _ = this.update(cx, |ws, cx| ws.delete_confirmed_connection(state.clone(), id.clone(), window, cx));
            },
        );
    }

    fn delete_confirmed_connection(
        &mut self,
        state: std::sync::Arc<dbx_core::connection::AppState>,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rt = cx.global::<DbRuntime>();
        let id_c = id.clone();
        let fut = rt.run(CancellationToken::new(), move |_| delete_connection(state, id_c));
        cx.spawn_in(window, async move |this, cx| {
            let deleted = fut.await;
            let _ = in_own_window(&this, cx, |ws, window, cx| match deleted {
                Ok(list) => {
                    ws.connections = list;
                    ws.connected_ids.remove(&id);
                    if ws.active_connection_id.as_deref() == Some(&id) {
                        ws.active_connection_id = None;
                        ws.active_database = None;
                    }
                    ws.sync_assistant_context(cx);
                    ws.persist_session(cx);
                    toast(window, cx, Status::Info, "Connection removed", None);
                    cx.notify();
                }
                Err(err) => toast(window, cx, Status::Danger, "Connection was not removed", Some(err.into())),
            });
        })
        .detach();
    }

    /// Reads again what the tree shows of the active connection: its databases, and what is open in them.
    pub(super) fn refresh_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cfg) = self.active_document_connection(cx).cloned() else { return };
        if !self.connected_ids.contains(&cfg.id) {
            return;
        }
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let config = cfg.clone();
        let fut = cx
            .global::<DbRuntime>()
            .run(CancellationToken::new(), move |_| async move { databases_of(&state, &config).await });
        let front = self.active_document_database(cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(databases) = succeeded(fut.await, "The databases could not be read", cx) else { return };
            let _ = in_own_window(&this, cx, |ws, window, cx| {
                let exp = ws.explorer_for_connection(&cfg, window, cx);
                let there = |name: &String| databases.iter().any(|db| db.name == *name);
                let mut open: Vec<String> = exp.read(cx).schemas_by_db.keys().filter(|db| there(db)).cloned().collect();
                open.extend(front.filter(|db| there(db) && !open.contains(db)));
                exp.update(cx, |exp, cx| {
                    exp.schemas_by_db.retain(|db, _| open.contains(db));
                    exp.tables_by_scope.retain(|(db, _), _| open.contains(db));
                    exp.set_databases(databases.clone(), cx);
                });
                match workbench_kind_for_db(cfg.db_type) {
                    CapabilityWorkbench::Sql => {
                        for database in open {
                            ws.fetch_schemas_for_connection(cfg.id.clone(), database, window, cx);
                        }
                    }
                    _ => ws.reload_workbench(&cfg.id, window, cx),
                }
            });
        })
        .detach();
    }

    pub fn fetch_schemas(&mut self, database: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(cfg) = self.active_document_connection(cx).cloned() {
            self.fetch_schemas_for_connection(cfg.id, database, window, cx);
        }
    }

    pub fn fetch_schemas_for_connection(
        &mut self,
        conn_id: String,
        database: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let rt = cx.global::<DbRuntime>();
        let cid_rt = conn_id.clone();
        let db = database.clone();
        let fut = rt.run(CancellationToken::new(), move |_| list_schemas(state, cid_rt, db));
        cx.spawn_in(window, async move |this, cx| {
            let schemas = succeeded(fut.await, "The schemas could not be loaded", cx).unwrap_or_default();
            let _ = in_own_window(&this, cx, |ws, window, cx| {
                let cfg = ws.connections.iter().find(|c| c.id == conn_id);
                let first_schema = first_schema(cfg, &schemas).cloned().unwrap_or_default();
                let exp = ws.explorers_by_conn.get(&conn_id).cloned().unwrap_or_else(|| ws.explorer.clone());
                // Those that were read before are read again. Where they are gone, so are their tables.
                let mut wanted = vec![first_schema];
                exp.update(cx, |exp, cx| {
                    exp.tables_by_scope.retain(|(db, schema), _| {
                        let known = *db == database && !wanted.contains(schema);
                        if known && schemas.contains(schema) {
                            wanted.push(schema.clone());
                        }
                        !known || schemas.contains(schema)
                    });
                    exp.set_schemas(database.clone(), schemas, cx);
                });
                ws.reload_completion(&conn_id, window, cx);
                for schema in wanted {
                    ws.fetch_tables_for_connection(conn_id.clone(), database.clone(), schema, window, cx);
                }
            });
        })
        .detach();
    }

    pub fn fetch_tables(&mut self, database: String, schema: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(cfg) = self.active_document_connection(cx).cloned() {
            self.fetch_tables_for_connection(cfg.id, database, schema, window, cx);
        }
    }

    pub fn fetch_tables_for_connection(
        &mut self,
        conn_id: String,
        database: String,
        schema: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let rt = cx.global::<DbRuntime>();
        let cid_rt = conn_id.clone();
        let db = database.clone();
        let sc = schema.clone();
        let fut = rt.run(CancellationToken::new(), move |_| async move {
            let tables = list_tables(state.clone(), cid_rt.clone(), db.clone(), sc.clone()).await?;
            let functions = list_functions(state, cid_rt, db, sc).await;
            Ok::<_, String>((tables, functions))
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Some((tables, functions)) = succeeded(fut.await, "The tables could not be loaded", cx) {
                let functions = succeeded(functions, "The functions could not be loaded", cx);
                let _ = in_own_window(&this, cx, |ws, _, cx| {
                    if ws.selected_objects.is_empty()
                        && let Some(first_tbl) = tables.first()
                    {
                        ws.selected_objects =
                            vec![crate::features::objects::ObjectKey::new(&database, &schema, &first_tbl.name)];
                    }
                    let exp = ws.explorers_by_conn.get(&conn_id).cloned().unwrap_or_else(|| ws.explorer.clone());
                    exp.update(cx, |exp, cx| {
                        exp.set_tables(database.clone(), schema.clone(), tables, cx);
                        if let Some(functions) = functions {
                            exp.set_functions(database, schema, functions, cx);
                        }
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn open_table_tab(
        &mut self,
        database: String,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg) = self.active_document_connection(cx).cloned() else { return };
        self.open_table_tab_for_connection(cfg.id, database, schema, table, window, cx);
    }

    pub fn open_table_tab_for_connection(
        &mut self,
        conn_id: String,
        database: String,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let new = self.focus_or_create_table_tab(&conn_id, database, schema, table, window, cx);
        let Some(DocumentTab::DataGrid(grid)) = self.tabs.get(self.active_tab).cloned() else { return };
        self.focus_document(window, cx);
        // A tab of the last session is still empty.
        if !new && !(grid.read(cx).restored && self.connected_ids.contains(&conn_id)) {
            return;
        }
        self.reload_grid(&grid, window, cx);
        self.sync_assistant_context(cx);
        cx.notify();
    }

    /// Recreates a saved table tab without opening its connection: reconnecting at
    /// startup would use stored credentials before the user asked for anything.
    fn restore_table_tab(
        &mut self,
        conn_id: &str,
        database: String,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.focus_or_create_table_tab(conn_id, database, schema, table, window, cx)
            && let Some(DocumentTab::DataGrid(grid)) = self.tabs.get(self.active_tab)
        {
            grid.update(cx, |grid, cx| {
                grid.loading = false;
                grid.restored = true;
                cx.notify();
            });
        }
    }

    /// Activates the tab for exactly this table, creating it when needed.
    /// Returns `true` only when a new, still unloaded tab was created.
    fn focus_or_create_table_tab(
        &mut self,
        conn_id: &str,
        database: String,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(cfg) = self.connections.iter().find(|c| c.id == conn_id).cloned() else { return false };
        if let Some(pos) = self.tabs.iter().position(|t| {
            matches!(t, DocumentTab::DataGrid(g) if {
                let s = g.read(cx);
                s.connection_id == conn_id && s.database == database && s.schema == schema && s.table == table
            })
        }) {
            self.active_tab = pos;
            self.active_surface = WorkspaceSurface::Workspace;
            self.objects_tab_active = false;
            self.sync_assistant_context(cx);
            cx.notify();
            return false;
        }

        let table_key = if schema.is_empty() {
            format!("{}:{}:{}", cfg.id, database, table)
        } else {
            format!("{}:{}:{}.{}", cfg.id, database, schema, table)
        };
        let saved_widths = self.grid_column_widths.get(&table_key).cloned().unwrap_or_default();
        let layout = self.current_grid_layouts(cx).remove(&table_key);
        let page_size = self.default_page_size;

        let grid = cx.new(|cx| {
            let mut st = DataGridViewState::new_with_prefs(
                cfg.id.clone(),
                cfg.db_type,
                database.clone(),
                schema.clone(),
                table.clone(),
                cfg.read_only,
                cfg.is_production,
                page_size,
                HashSet::new(),
                saved_widths,
                empty_query_result(),
                window,
                cx,
            );
            st.loading = true;
            st.driver_profile = cfg.driver_profile.clone();
            if let Some(layout) = layout {
                st.table_state.update(cx, |table, _| table.delegate_mut().set_layout(layout));
            }
            st
        });
        self.tabs.push(DocumentTab::DataGrid(grid.clone()));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        let ws_weak = cx.entity().downgrade();
        let grid_weak = grid.downgrade();
        let ws_details = ws_weak.clone();
        let (ws_ref, ref_conn) = (ws_weak.clone(), conn_id.to_string());
        let (ws_page, grid_page) = (ws_weak.clone(), grid_weak.clone());
        grid.update(cx, |st, _| {
            st.on_open_details = Some(Rc::new(move |_, cx| {
                let _ = ws_details.update(cx, |ws, cx| {
                    ws.right_dock = RightDockMode::Inspector;
                    cx.notify();
                });
            }));
            st.on_open_referenced_row = Some(Rc::new(move |target, window, cx| {
                let _ = ws_ref.update(cx, |ws, cx| ws.open_referenced_row(&ref_conn, target, window, cx));
            }));
            st.on_page_entered = Some(Rc::new(move |target, window, cx| {
                if let Some(g) = grid_page.upgrade() {
                    let _ = ws_page.update(cx, |ws, cx| ws.go_to_grid_page(&g, target, window, cx));
                }
            }));
            st.on_reload_after_sort = Some(Rc::new(move |window, cx| {
                if let Some(g) = grid_weak.upgrade() {
                    let _ = ws_weak.update(cx, |ws, cx| ws.reload_grid(&g, window, cx));
                }
            }));
        });
        true
    }

    /// Opens the table a foreign key points to, filtered to the referenced row.
    pub(super) fn open_referenced_row(
        &mut self,
        conn_id: &str,
        target: ReferencedRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_or_create_table_tab(conn_id, target.database, target.schema, target.table, window, cx);
        let Some(DocumentTab::DataGrid(grid)) = self.tabs.get(self.active_tab).cloned() else { return };
        if self.grid_navigation_blocked(&grid, window, cx) {
            return;
        }
        grid.update(cx, |grid, cx| grid.set_filter(target.filter, window, cx));
        self.reload_grid(&grid, window, cx);
        self.sync_assistant_context(cx);
    }

    /// Loads the foreign keys of a table once. Without them the grid works, but offers no referenced rows.
    fn load_grid_foreign_keys(&self, grid: &Entity<DataGridViewState>, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let g = grid.read(cx);
        let (id, db, schema, table) = (g.connection_id.clone(), g.database.clone(), g.schema.clone(), g.table.clone());
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| list_foreign_keys(state, id, db, schema, table));
        let grid = grid.clone();
        cx.spawn_in(window, async move |_, cx| match fut.await {
            Ok(keys) => grid.update(cx, |grid, _| grid.set_foreign_keys(keys)),
            Err(error) => tracing::warn!(%error, "the foreign keys of a table could not be read"),
        })
        .detach();
    }

    /// Reports a profile that failed to open. Without storage nothing can be
    /// saved or connected, and pretending otherwise would lose the user's input.
    fn report_unavailable_profile(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(error) = cx.global::<AppServices>().startup_error.clone() else { return false };
        // Also called while the window is still being built, when it cannot show a notice yet.
        window.defer(cx, move |window, cx| {
            toast(window, cx, Status::Danger, "Profile unavailable", Some(error.into()));
        });
        true
    }

    /// Blocks navigation that would silently drop uncommitted row changes.
    pub fn grid_navigation_blocked(
        &self,
        grid: &Entity<DataGridViewState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let staged = grid.read(cx).staged_count(cx);
        if staged == 0 {
            return false;
        }
        toast(
            window,
            cx,
            Status::Warning,
            "Uncommitted changes",
            Some(format!("Commit or discard {staged} staged change(s) first.").into()),
        );
        true
    }

    pub fn go_to_grid_page(
        &mut self,
        grid: &Entity<DataGridViewState>,
        target: PageTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.grid_navigation_blocked(grid, window, cx) {
            grid.update(cx, |g, cx| g.show_page_number(window, cx));
            return;
        }
        let page = match target {
            PageTarget::First => 0,
            PageTarget::Page(page) => page,
            PageTarget::Last => return self.go_to_last_grid_page(grid, window, cx),
        };
        grid.update(cx, |g, cx| g.enter_page(page, cx));
        self.reload_grid(grid, window, cx);
    }

    /// Counts the filtered rows first: no other way finds the last page reliably.
    fn go_to_last_grid_page(&mut self, grid: &Entity<DataGridViewState>, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let st = grid.read(cx);
        let filter = st.effective_where_clause(cx);
        let query = TablePageQuery {
            db_type: Some(st.db_type),
            driver_profile: st.driver_profile.clone(),
            database: st.database.clone(),
            schema: st.schema.clone(),
            table: st.table.clone(),
            where_clause: Some(filter).filter(|f| !f.trim().is_empty()),
            order_by: None,
            primary_keys: Vec::new(),
            limit: st.page_size,
            offset: 0,
        };
        let (conn_id, page_size) = (st.connection_id.clone(), st.page_size);
        let task_id = Uuid::new_v4().to_string();
        let label = format!("Count {}", query.table);
        let cancel = self.tracker.start(&task_id, label, TaskKind::Query, Some(conn_id.clone()));
        let fut = cx.global::<DbRuntime>().run(cancel, move |tok| count_table_rows(state, conn_id, query, tok));
        let grid = grid.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = fut.await;
            let _ = in_own_window(&this, cx, |ws, window, cx| match res {
                Ok(rows) => {
                    ws.tracker.finish(&task_id, TaskStatus::Completed, None);
                    grid.update(cx, |g, cx| g.enter_page((rows as usize).saturating_sub(1) / page_size.max(1), cx));
                    ws.reload_grid(&grid, window, cx);
                }
                Err(error) => {
                    ws.tracker.finish(&task_id, TaskStatus::Failed, Some(error.clone()));
                    toast(window, cx, Status::Danger, "Rows could not be counted", Some(error.into()));
                }
            });
        })
        .detach();
    }

    pub fn reload_grid(&mut self, grid: &Entity<DataGridViewState>, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let st = grid.read(cx);
        let conn_id = st.connection_id.clone();
        let db_type = st.db_type;
        let database = st.database.clone();
        let schema = st.schema.clone();
        let table = st.table.clone();
        let raw_where = st.effective_where_clause(cx);
        let mut page = TablePageQuery {
            db_type: Some(db_type),
            driver_profile: st.driver_profile.clone(),
            database: database.clone(),
            schema: schema.clone(),
            table: table.clone(),
            where_clause: (!raw_where.trim().is_empty()).then_some(raw_where),
            order_by: st.order_by.clone(),
            primary_keys: Vec::new(),
            limit: st.page_size,
            offset: st.page * st.page_size,
        };

        let task_id = Uuid::new_v4().to_string();
        let cancel = self.tracker.start(&task_id, format!("Load {table}"), TaskKind::Query, Some(conn_id.clone()));
        let load_seq = grid.update(cx, |g, cx| {
            let seq = g.begin_load(cancel.clone());
            cx.notify();
            seq
        });
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(cancel, move |tok| async move {
            // Browsing works without metadata, editing does not: a failed lookup is
            // kept so that saving can refuse instead of guessing the row identity.
            let metadata = get_columns(state.clone(), conn_id.clone(), database, schema, table).await;
            if let Ok(columns) = &metadata {
                page.primary_keys = columns.iter().filter(|c| c.is_primary_key).map(|c| c.name.clone()).collect();
            }
            let mut result = fetch_table_page(state, conn_id, page, tok).await?;
            if let Ok(columns) = &metadata {
                if result.columns.is_empty() && result.rows.is_empty() {
                    // Some drivers only describe columns together with the first row.
                    result.columns = columns.iter().map(|c| c.name.clone()).collect();
                }
                // The catalog type is authoritative for a table column; drivers may
                // only know a transport type.
                result.column_types.resize(result.columns.len(), String::new());
                for (name, shown) in result.columns.iter().zip(result.column_types.iter_mut()) {
                    if let Some(column) = columns.iter().find(|c| &c.name == name)
                        && !column.data_type.trim().is_empty()
                    {
                        *shown = column.data_type.clone();
                    }
                }
            }
            Ok::<_, String>((metadata, result))
        });

        let grid_c = grid.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = fut.await;
            let _ = in_own_window(&this, cx, |ws, window, cx| {
                let current = grid_c.read(cx).accepts_load(load_seq);
                match res {
                    Ok((metadata, result)) => {
                        let ms = result.execution_time_ms as f32;
                        ws.tracker.finish(&task_id, TaskStatus::Completed, None);
                        if !current {
                            return;
                        }
                        ws.record_monitoring_sample(ms, "grid", format!("Grid page loaded in {ms:.0} ms"), cx);
                        let first_load = grid_c.read(cx).column_metadata.is_err();
                        grid_c.update(cx, |g, cx| {
                            g.set_column_metadata(metadata, cx);
                            g.set_result(result, window, cx);
                            if first_load {
                                g.select_first_cell(cx);
                            }
                        });
                        if first_load {
                            ws.load_grid_foreign_keys(&grid_c, window, cx);
                        }
                    }
                    Err(err) => {
                        ws.tracker.finish(&task_id, TaskStatus::Failed, Some(err.clone()));
                        if !current {
                            return;
                        }
                        grid_c.update(cx, |g, cx| {
                            g.loading = false;
                            g.error = Some(err);
                            cx.notify();
                        });
                    }
                }
            });
        })
        .detach();
    }

    pub fn apply_grid_edits(&mut self, grid: &Entity<DataGridViewState>, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        if grid.read(cx).loading {
            return;
        }
        let save = grid.read(cx).prepare_save(cx);
        if let Some(error) = save.validation_error {
            toast(window, cx, Status::Danger, "Changes were not applied", Some(error.into()));
            return;
        }
        if save.statements.is_empty() {
            return;
        }
        let conn_id = grid.read(cx).connection_id.clone();
        let conn = self.connections.iter().find(|c| c.id == conn_id).cloned();
        if conn.as_ref().is_some_and(|c| c.read_only) {
            toast(window, cx, Status::Warning, "Connection is read-only", Some("Data edits are blocked.".into()));
            return;
        }
        let is_prod = conn.as_ref().is_some_and(|c| c.is_production);
        let database = grid.read(cx).database.clone();
        let grid_c = grid.clone();
        let this = cx.entity().downgrade();
        let preview = save.statements.join("\n");
        let run = move |window: &mut Window, cx: &mut App| {
            let rt = cx.global::<DbRuntime>();
            let st_r = state.clone();
            let cid_r = conn_id.clone();
            let db_r = database.clone();
            let save_r = save.clone();
            // A block of Oracle or Tibero, which large values need, checks its row itself and reports none.
            let counted = |sql: &&String| !dbx_sql::sql::starts_with_oracle_plsql_block(sql);
            let expected = save.statements.iter().filter(counted).count() as u64;
            let fut = rt.run(CancellationToken::new(), move |_| apply_grid_save(st_r, cid_r, db_r, save_r));
            let grid_in = grid_c.clone();
            let this_in = this.clone();
            // No editing until the answer is here: the reload after it would drop what is staged meanwhile.
            grid_in.update(cx, |g, cx| {
                g.loading = true;
                cx.notify();
            });
            window
                .spawn(cx, async move |cx| {
                    let res = fut.await;
                    let _ = cx.update(|window, cx| match res {
                        Ok(affected) => {
                            if affected < expected {
                                toast(
                                    window,
                                    cx,
                                    Status::Warning,
                                    "Committed, but some rows did not change",
                                    Some(
                                        format!(
                                            "The server reported {affected} affected row(s) for {expected} \
                                             statement(s). A row may have been changed or removed by someone else."
                                        )
                                        .into(),
                                    ),
                                );
                            } else {
                                toast(window, cx, Status::Success, "Changes committed", None);
                            }
                            grid_in.update(cx, |g, cx| g.discard_staged(window, cx));
                            let _ = this_in.update(cx, |ws, cx| ws.reload_grid(&grid_in, window, cx));
                        }
                        Err(err) => {
                            grid_in.update(cx, |g, cx| {
                                g.loading = false;
                                cx.notify();
                            });
                            toast(window, cx, Status::Danger, "Commit failed", Some(err.into()));
                        }
                    });
                })
                .detach();
        };

        if self.safety_prefs.requires_confirmation(is_prod, true) {
            confirm_destructive_sql(
                window,
                cx,
                "Confirm Data Changes",
                format!("Run these statements in one transaction on this production connection?\n\n{preview}"),
                "Commit Changes",
                run,
            );
        } else {
            run(window, cx);
        }
    }

    /// The keyboard goes with the tab: whoever chooses a query wants to write in it.
    pub fn focus_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_restored(window, cx);
        match self.tabs.get(self.active_tab).filter(|_| !self.objects_tab_active) {
            Some(DocumentTab::Query(query)) => {
                query.read(cx).editor.clone().update(cx, |editor, cx| editor.focus(window, cx));
            }
            Some(DocumentTab::DataGrid(grid)) => grid.read(cx).table_state.focus_handle(cx).focus(window, cx),
            _ => self.focus_handle.focus(window, cx),
        }
    }

    /// Reads the rows of a table of the last session when it is in front and its connection is open.
    fn load_restored(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for ix in [(!self.objects_tab_active).then_some(self.active_tab), self.split_tab].into_iter().flatten() {
            if let Some(DocumentTab::DataGrid(grid)) = self.tabs.get(ix).cloned() {
                let state = grid.read(cx);
                if state.restored && self.connected_ids.contains(&state.connection_id) {
                    self.reload_grid(&grid, window, cx);
                }
            }
        }
    }

    pub fn open_new_query_tab(
        &mut self,
        initial_sql: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<QueryTabState>> {
        let cfg = self.active_document_connection(cx).cloned();
        let db_type = cfg.as_ref().map(|c| c.db_type).unwrap_or(DatabaseType::Postgres);
        let conn_id = cfg.as_ref().map(|c| c.id.clone()).unwrap_or_default();
        let db = match &initial_sql {
            None => self.database_for_query(cx),
            Some(_) => self.active_document_database(cx), // It was written for what is in front.
        };
        let db = db.unwrap_or_default();
        if conn_id.is_empty() {
            let title = self.new_query_title("", cx);
            let sql = initial_sql.unwrap_or_else(|| sample_sql(db_type));
            let q = cx.new(|cx| QueryTabState::new(title, None, db_type, db, "", sql, window, cx));
            q.read(cx).editor.clone().update(cx, |editor, cx| editor.focus(window, cx));
            self.tabs.push(DocumentTab::Query(q.clone()));
            self.active_tab = self.tabs.len() - 1;
            self.active_surface = WorkspaceSurface::Workspace;
            self.objects_tab_active = false;
            cx.notify();
            return Some(q);
        }
        self.open_new_query_tab_for_connection(conn_id, db, initial_sql, window, cx)
    }

    /// A query that reads the first rows of a table, in the words of its server.
    pub fn open_query_on_table(
        &mut self,
        database: String,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg) = self.active_document_connection(cx).cloned() else { return };
        let page = TablePageQuery {
            db_type: Some(cfg.db_type),
            driver_profile: cfg.driver_profile,
            database: database.clone(),
            schema,
            table,
            limit: 100,
            ..Default::default()
        };
        self.open_new_query_tab_for_connection(cfg.id, database, Some(build_table_page_sql(&page)), window, cx);
    }

    pub fn open_new_query_tab_for_connection(
        &mut self,
        conn_id: String,
        db: String,
        initial_sql: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<QueryTabState>> {
        let db_type =
            self.connections.iter().find(|c| c.id == conn_id).map(|c| c.db_type).unwrap_or(DatabaseType::Postgres);
        let title = self.new_query_title(&conn_id, cx);
        let sql = initial_sql.unwrap_or_else(|| sample_sql(db_type));
        let q = cx.new(|cx| QueryTabState::new(title, Some(conn_id), db_type, db, "", sql, window, cx));
        q.read(cx).editor.clone().update(cx, |editor, cx| editor.focus(window, cx));
        q.update(cx, |q, cx| q.reload_completion(window, cx));
        self.tabs.push(DocumentTab::Query(q.clone()));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        self.sync_assistant_context(cx);
        cx.notify();
        Some(q)
    }

    /// What the suggestions know about a database is read again after its structure changed.
    pub fn reload_completion(&self, conn_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            if let DocumentTab::Query(q) = tab
                && q.read(cx).connection_id.as_deref() == Some(conn_id)
            {
                q.update(cx, |q, cx| q.reload_completion(window, cx));
            }
        }
    }

    pub fn load_query_builder(&self, query: &Entity<QueryTabState>, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let tab = query.read(cx);
        let (Some(conn), Some(builder)) = (tab.connection_id.clone(), tab.builder.clone()) else { return };
        let (db, db_type) = (tab.database.clone(), tab.db_type);
        let (seq, wanted) = builder.update(cx, |builder, cx| builder.begin_loading(cx));
        let fut = cx
            .global::<DbRuntime>()
            .run(CancellationToken::new(), move |_| load_builder_catalog(state, conn, db_type, db, wanted));
        cx.spawn_in(window, async move |_, cx| {
            let loaded = fut.await;
            builder.update(cx, |builder, cx| builder.loaded(seq, loaded, cx));
        })
        .detach();
    }

    pub fn refresh_explorer_library(&self, conn_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let rt = cx.global::<DbRuntime>();
        let cid = conn_id.to_string();
        let fut = rt.run(CancellationToken::new(), move |_| async move {
            let hist = load_query_history(state.clone(), 200).await.unwrap_or_default();
            let saved = load_saved_sql(state).await.map(|l| l.files).unwrap_or_default();
            Ok::<_, String>((hist, saved))
        });
        let exp = self.explorers_by_conn.get(conn_id).cloned().unwrap_or_else(|| self.explorer.clone());
        cx.spawn_in(window, async move |_, cx| {
            if let Ok((hist, saved)) = fut.await {
                exp.update(cx, |e, cx| {
                    e.saved_queries = saved
                        .into_iter()
                        .filter(|f| f.connection_id.is_empty() || f.connection_id == cid)
                        .map(|f| ExplorerQueryEntry {
                            id: f.id,
                            title: f.name,
                            sql: f.sql,
                            subtitle: f.database,
                            success: true,
                        })
                        .collect();
                    e.history_entries = hist
                        .into_iter()
                        .filter(|h| h.connection_id.is_empty() || h.connection_id == cid)
                        .map(|h| ExplorerQueryEntry {
                            id: h.id,
                            title: h.connection_name,
                            sql: h.sql,
                            subtitle: format!("{} ms · {}", h.execution_time_ms, h.database),
                            success: h.success,
                        })
                        .collect();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn load_grid_structure(&self, grid: &Entity<DataGridViewState>, window: &mut Window, cx: &mut Context<Self>) {
        let (existing, cid, db_type, database, schema, table, read_only, is_production) = {
            let st = grid.read(cx);
            (
                st.structure_state.clone(),
                st.connection_id.clone(),
                st.db_type,
                st.database.clone(),
                st.schema.clone(),
                st.table.clone(),
                st.read_only,
                st.is_production,
            )
        };
        let st_entity = if let Some(existing) = existing {
            existing
        } else {
            let created = cx.new(|cx| {
                TableStructureState::new(cid, db_type, database, schema, table, read_only, is_production, window, cx)
            });
            grid.update(cx, |g, cx| {
                g.structure_state = Some(created.clone());
                cx.notify();
            });
            created
        };
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let st = st_entity.read(cx);
        let conn_id = st.connection_id.clone();
        let db = st.database.clone();
        let sc = st.schema.clone();
        let tbl = st.table.clone();
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| load_table_structure(state, conn_id, db, sc, tbl));
        let st_c = st_entity.clone();
        let grid_c = grid.clone();
        cx.spawn_in(window, async move |_, cx| {
            let loaded = succeeded(fut.await, "The table structure could not be loaded", cx);
            if let Some(structure) = loaded {
                let _ = cx.update(|window, cx| {
                    let ddl = structure.ddl.clone();
                    st_c.update(cx, |s, cx| s.load_metadata(structure, window, cx));
                    grid_c.update(cx, |g, cx| {
                        g.sync_ddl_preview(ddl, window, cx);
                        cx.notify();
                    });
                });
            }
        })
        .detach();
    }

    pub fn run_active_query(&mut self, run_all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(DocumentTab::Query(q_entity)) = self.tabs.get(self.active_tab).cloned() else {
            return;
        };
        let sql = if run_all {
            q_entity.read(cx).editor.read(cx).value().to_string()
        } else {
            q_entity.read(cx).current_statement_sql(cx)
        };
        self.run_query_entity(q_entity, sql, window, cx);
    }

    pub fn run_query_entity(
        &mut self,
        q_entity: Entity<QueryTabState>,
        sql: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if sql.trim().is_empty() {
            return;
        }
        let q = q_entity.read(cx);
        // A second press of the shortcut must not do the same work twice.
        if q.running {
            toast(
                window,
                cx,
                Status::Info,
                "This query is still running",
                Some("Stop it first to run another.".into()),
            );
            return;
        }
        let Some(conn_id) = q.connection_id.clone() else {
            toast(window, cx, Status::Warning, "Select a connection first", None);
            return;
        };
        if let Err(problem) = q.bound(&sql, cx) {
            let form = q.parameters.clone();
            return crate::features::query::parameters::report(&form, problem, window, cx);
        }
        let db_type = q.db_type;
        let conn = self.connections.iter().find(|c| c.id == conn_id).cloned();
        let read_only = conn.as_ref().is_some_and(|c| c.read_only);
        let is_prod = conn.as_ref().is_some_and(|c| c.is_production);
        let risk = classify_sql_risk_for_database(&sql, db_type).unwrap_or(SqlRisk::Write);
        let dangerous = is_dangerous_sql_for_database(&sql, db_type);

        if read_only && risk != SqlRisk::ReadOnly {
            let this = cx.entity().downgrade();
            let q_c = q_entity.clone();
            let cid = conn_id.clone();
            let sql_u = sql.clone();
            confirm_destructive_sql(
                window,
                cx,
                "Read-Only Connection",
                "This connection is set to read-only. Unlock writes for 5 minutes and run this statement?",
                "Unlock 5m & Run",
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.unlock_and_execute_query(cid.clone(), q_c.clone(), sql_u.clone(), window, cx);
                    });
                },
            );
            return;
        }

        if (dangerous && self.safety_prefs.confirm_high_risk_sql)
            || self.safety_prefs.requires_confirmation(is_prod, risk != SqlRisk::ReadOnly)
        {
            let this = cx.entity().downgrade();
            let label = if is_prod { "Production Write Guard" } else { "Confirm Destructive SQL" };
            let sql_exec = sql.clone();
            confirm_destructive_sql(
                window,
                cx,
                label,
                format!("Execute potentially destructive {} SQL ({risk})?", db_type.as_str()),
                "Execute SQL",
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.execute_query_entity(q_entity.clone(), sql_exec.clone(), window, cx);
                    });
                },
            );
            return;
        }

        self.execute_query_entity(q_entity, sql, window, cx);
    }

    fn unlock_and_execute_query(
        &mut self,
        conn_id: String,
        q_entity: Entity<QueryTabState>,
        sql: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let rt = cx.global::<DbRuntime>();
        let cid = conn_id.clone();
        let fut = rt.run(CancellationToken::new(), move |_| unlock_connection_writes(state, cid, 300));
        cx.spawn_in(window, async move |this, cx| match fut.await {
            Ok(_) => {
                let _ = in_own_window(&this, cx, |ws, window, cx| {
                    toast(window, cx, Status::Warning, "Writes unlocked for 5 minutes", None);
                    ws.execute_query_entity(q_entity, sql, window, cx);
                });
            }
            Err(err) => {
                let _ = in_own_window(&this, cx, |_, window, cx| {
                    toast(window, cx, Status::Danger, "Write unlock failed", Some(err.into()));
                });
            }
        })
        .detach();
    }

    pub fn execute_query_entity(
        &mut self,
        q_entity: Entity<QueryTabState>,
        sql: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let services = cx.global::<AppServices>().clone();
        let Ok(state) = services.app_state() else { return };
        let q = q_entity.read(cx);
        let q_title = q.title.clone();
        let Some(conn_id) = q.connection_id.clone() else {
            return;
        };
        let conn_name = self
            .connections
            .iter()
            .find(|c| c.id == conn_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| conn_id.clone());
        let database = q.database.clone();
        let schema = (!q.schema.is_empty()).then(|| q.schema.clone());
        let txn_id = q.txn_session_id.clone();
        let row_limit = q.row_limit;
        let bound = match q.bound(&sql, cx) {
            Ok(bound) => bound,
            Err(problem) => {
                let form = q.parameters.clone();
                return crate::features::query::parameters::report(&form, problem, window, cx);
            }
        };

        let conn_id_for_check = conn_id.clone();
        let seq = q_entity.update(cx, |st, cx| {
            let seq = st.begin_execution(conn_id.clone(), sql.clone());
            cx.notify();
            seq
        });

        let task_id = Uuid::new_v4().to_string();
        let cancel = self.tracker.start(&task_id, format!("Run {q_title}"), TaskKind::Query, Some(conn_id.clone()));
        self.active_query_cancels.insert(q_entity.entity_id(), cancel.clone());
        let rt = cx.global::<DbRuntime>();
        let history = state.clone();
        let sql_hist = sql.clone();
        let changes_structure = changes_structure(&sql, q_entity.read(cx).db_type);
        let db_hist = database.clone();
        let cid_hist = conn_id.clone();
        let fut = rt.run(cancel, move |tok| async move {
            let started = std::time::Instant::now();
            let res = if let Some(bound) = bound {
                execute_bound_sql(state, conn_id, database, schema, bound, row_limit, tok).await
            } else if let Some(tx) = txn_id {
                execute_in_manual_tx(state, tx, database, schema, sql).await
            } else {
                execute_multi_sql(state, conn_id, database, schema, sql, row_limit, tok).await
            };
            let elapsed = started.elapsed().as_millis();
            let error = match &res {
                Ok(results) => failed_statement(results).map(|(_, message)| message),
                Err(error) => Some(error.clone()),
            };
            let entry = HistoryEntry {
                id: Uuid::new_v4().to_string(),
                connection_id: cid_hist,
                connection_name: conn_name,
                database: db_hist,
                sql: sql_hist,
                executed_at: chrono::Utc::now().to_rfc3339(),
                execution_time_ms: elapsed,
                success: error.is_none(),
                error,
                activity_kind: "query".into(),
                operation: "execute".into(),
                target: String::new(),
                affected_rows: res.as_ref().ok().map(|v| v.iter().map(|r| r.result.affected_rows as i64).sum()),
                rollback_sql: None,
                details_json: None,
                source: "sql".into(),
                mcp_tool_name: None,
                mcp_request_json: None,
                mcp_response_json: None,
                mcp_session_id: None,
            };
            if let Err(error) = append_query_history(&history, entry).await {
                tracing::warn!("the query was not added to the history: {error}");
            }
            res
        });

        cx.spawn_in(window, async move |this, cx| {
            let res = fut.await;
            let _ = in_own_window(&this, cx, |ws, window, cx| {
                ws.active_query_cancels.remove(&q_entity.entity_id());
                let still_valid = q_entity.read(cx).accepts_execution_result(seq, &conn_id_for_check);
                match res {
                    Ok(results) => {
                        let failure = failed_statement(&results);
                        let status = if failure.is_some() { TaskStatus::Failed } else { TaskStatus::Completed };
                        ws.tracker.finish(&task_id, status, failure.map(|(_, message)| message));
                        if let Some(notice) = rolled_back_notice(&results) {
                            toast(window, cx, Status::Warning, "Changes were rolled back", Some(notice.into()));
                        }
                        let total_ms = results.iter().map(|r| r.result.execution_time_ms).sum::<u128>() as f32;
                        let n_stmts = results.len();
                        ws.record_monitoring_sample(
                            total_ms,
                            "query",
                            format!("Executed {n_stmts} SQL statement(s) in {total_ms:.0} ms"),
                            cx,
                        );
                        if still_valid {
                            q_entity.update(cx, |st, cx| st.set_batch(results, window, cx));
                        }
                    }
                    Err(err) => {
                        ws.tracker.finish(&task_id, TaskStatus::Failed, Some(err.clone()));
                        if still_valid {
                            q_entity.update(cx, |st, cx| st.set_error(err, cx));
                        }
                    }
                }
                ws.refresh_explorer_library(&conn_id_for_check, window, cx);
                if changes_structure {
                    ws.reload_completion(&conn_id_for_check, window, cx);
                }
            });
        })
        .detach();
    }

    pub fn explain_query_entity(
        &mut self,
        q_entity: Entity<QueryTabState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.plan_query(q_entity, false, window, cx);
    }

    /// Runs the statement and shows how long each step took. It runs, so this is asked first.
    pub fn measure_query_entity(
        &mut self,
        q_entity: Entity<QueryTabState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ws = cx.weak_entity();
        confirm(
            window,
            cx,
            "Run and measure?",
            "The server runs this statement completely to measure its steps, and its rows are thrown away. It takes as long as the statement does. Functions that it calls run too.",
            "Run and Measure",
            false,
            move |window, cx| {
                let query = q_entity.clone();
                let _ = ws.update(cx, |ws, cx| ws.plan_query(query, true, window, cx));
            },
        );
    }

    fn plan_query(
        &mut self,
        q_entity: Entity<QueryTabState>,
        measure: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let q = q_entity.read(cx);
        if q.running {
            toast(
                window,
                cx,
                Status::Info,
                "This query is still running",
                Some("Stop it first to run another.".into()),
            );
            return;
        }
        let Some(conn_id) = q.connection_id.clone() else {
            toast(window, cx, Status::Warning, "Select a connection first", None);
            return;
        };
        let database = q.database.clone();
        let schema = (!q.schema.is_empty()).then(|| q.schema.clone());
        let sql = q.current_statement_sql(cx);
        if sql.trim().is_empty() {
            return;
        }
        let bound = match q.bound(&sql, cx) {
            Ok(bound) => bound,
            Err(problem) => {
                let form = q.parameters.clone();
                return crate::features::query::parameters::report(&form, problem, window, cx);
            }
        };
        if bound.is_some() && !crate::app::parameters::explains(q.db_type) {
            let detail = "Replace the parameters with values to see the plan.";
            toast(window, cx, Status::Warning, "No plan with parameters on this database", Some(detail.into()));
            return;
        }
        let measured = measure.then(|| {
            let sent = bound.as_ref().map_or(sql.as_str(), |(sql, _)| sql.as_str());
            crate::app::query_ops::measuring_sql(sent, q.db_type, q.completion_catalog.borrow().mariadb)
        });
        let measured = match measured.transpose() {
            Ok(measured) => measured,
            Err(problem) => {
                toast(window, cx, Status::Warning, "This cannot be measured", Some(problem.into()));
                return;
            }
        };
        let conn_id_for_check = conn_id.clone();
        let seq = q_entity.update(cx, |st, cx| {
            let seq = st.begin_execution(conn_id.clone(), sql.clone());
            cx.notify();
            seq
        });
        let task_id = Uuid::new_v4().to_string();
        let cancel = self.tracker.start(&task_id, "Explain SQL", TaskKind::Query, Some(conn_id.clone()));
        self.active_query_cancels.insert(q_entity.entity_id(), cancel.clone());
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(cancel, move |tok| async move {
            match (bound, measured) {
                (None, Some(sql)) => crate::app::execute_sql(state, conn_id, database, schema, sql, None, tok).await,
                (Some((_, values)), Some(sql)) => {
                    let plan = crate::app::execute_sql(state, conn_id, database, schema, sql, None, tok);
                    dbx_drivers::bound::with_bound_values(values, plan).await
                }
                (None, None) => explain_sql(state, conn_id, database, schema, sql, tok).await,
                (Some((sql, values)), None) => {
                    let plan = explain_sql(state, conn_id, database, schema, sql, tok);
                    dbx_drivers::bound::with_bound_values(values, plan).await
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let res = fut.await;
            let _ = in_own_window(&this, cx, |ws, window, cx| {
                ws.active_query_cancels.remove(&q_entity.entity_id());
                let still_valid = q_entity.read(cx).accepts_execution_result(seq, &conn_id_for_check);
                match res {
                    Ok(plan) => {
                        ws.tracker.finish(&task_id, TaskStatus::Completed, None);
                        if still_valid {
                            q_entity.update(cx, |st, cx| st.set_plan(plan, window, cx));
                        }
                    }
                    Err(err) => {
                        ws.tracker.finish(&task_id, TaskStatus::Failed, Some(err.clone()));
                        if still_valid {
                            q_entity.update(cx, |st, cx| st.set_error(err, cx));
                        }
                    }
                }
            });
        })
        .detach();
    }

    pub fn begin_query_tx(&mut self, q_entity: Entity<QueryTabState>, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let q = q_entity.read(cx);
        let Some(conn_id) = q.connection_id.clone() else { return };
        let database = q.database.clone();
        let schema = (!q.schema.is_empty()).then(|| q.schema.clone());
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| begin_manual_tx(state, conn_id, database, schema));
        cx.spawn_in(window, async move |_, cx| match fut.await {
            Ok(tx_id) => {
                q_entity.update(cx, |st, cx| {
                    st.txn_session_id = Some(tx_id);
                    cx.notify();
                });
            }
            Err(err) => {
                q_entity.update(cx, |st, cx| st.set_error(err, cx));
            }
        })
        .detach();
    }

    pub fn commit_query_tx(&mut self, q_entity: Entity<QueryTabState>, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let Some(tx_id) = q_entity.read(cx).txn_session_id.clone() else { return };
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| commit_manual_tx(state, tx_id));
        cx.spawn_in(window, async move |_, cx| match fut.await {
            Ok(_) => {
                q_entity.update(cx, |st, cx| {
                    st.txn_session_id = None;
                    cx.notify();
                });
            }
            Err(err) => {
                q_entity.update(cx, |st, cx| st.set_error(err, cx));
            }
        })
        .detach();
    }

    pub fn rollback_query_tx(&mut self, q_entity: Entity<QueryTabState>, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let Some(tx_id) = q_entity.read(cx).txn_session_id.clone() else { return };
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| rollback_manual_tx(state, tx_id));
        cx.spawn_in(window, async move |_, cx| match fut.await {
            Ok(_) => {
                q_entity.update(cx, |st, cx| {
                    st.txn_session_id = None;
                    cx.notify();
                });
            }
            Err(err) => {
                q_entity.update(cx, |st, cx| st.set_error(err, cx));
            }
        })
        .detach();
    }

    /// Stops what the query of this tab is running, and nothing of the others.
    pub fn cancel_query(&mut self, tab: EntityId) {
        if let Some(cancel) = self.active_query_cancels.get(&tab) {
            cancel.cancel();
        }
    }

    pub fn open_connections_surface(&mut self, cx: &mut Context<Self>) {
        self.open_connections_window(cx);
    }

    pub fn open_settings_surface(&mut self, cx: &mut Context<Self>) {
        self.open_settings_window(cx);
    }

    pub fn update_safety_preferences(
        &mut self,
        safety: SafetyPreferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut pol = self.mcp_policy.clone();
        pol.prompt_high_risk_sql = safety.confirm_high_risk_sql;
        pol.call_confirmation = Some(if safety.confirm_high_risk_sql {
            if pol.call_confirmation == Some(McpConfirmPolicy::Full) {
                McpConfirmPolicy::Full
            } else {
                McpConfirmPolicy::HighRisk
            }
        } else {
            McpConfirmPolicy::Off
        });
        self.safety_prefs = safety;
        self.save_mcp_policy_action(pol, window, cx);
    }

    /// The arrangement of the columns of every table, as the open tabs show it now.
    fn current_grid_layouts(&self, cx: &App) -> HashMap<String, GridLayout> {
        let mut layouts = self.grid_layouts.clone();
        for tab in &self.tabs {
            let DocumentTab::DataGrid(grid) = tab else { continue };
            let grid = grid.read(cx);
            let layout = grid.table_state.read(cx).delegate().layout();
            if layout == GridLayout::default() {
                layouts.remove(&grid.persistence_table_key());
            } else {
                layouts.insert(grid.persistence_table_key(), layout);
            }
        }
        layouts
    }

    /// What the saved queries know about their parameters, as the open tabs show it now.
    fn current_query_parameters(&self, cx: &App) -> HashMap<String, QueryParameters> {
        let mut all = self.query_parameters.clone();
        for tab in &self.tabs {
            let DocumentTab::Query(query) = tab else { continue };
            let query = query.read(cx);
            let Some(id) = &query.saved_id else { continue };
            let kept = query.parameters.read(cx).kept();
            if kept == QueryParameters::default() {
                all.remove(id);
            } else {
                all.insert(id.clone(), kept);
            }
        }
        all
    }

    pub fn close_tab_at(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.grid_layouts = self.current_grid_layouts(cx);
        self.query_parameters = self.current_query_parameters(cx);
        if ix >= self.tabs.len() {
            return;
        }
        let closed = self.tabs.remove(ix);
        if let Some(cancel) = self.active_query_cancels.remove(&closed.entity_id()) {
            cancel.cancel();
        }
        if ix < self.active_tab {
            // The active document moved one position to the left.
            self.active_tab -= 1;
        }
        if self.tabs.is_empty() {
            self.active_tab = 0;
            self.split_tab = None;
            self.objects_tab_active = true;
            self.active_surface = WorkspaceSurface::Workspace;
        } else if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        if let Some(sp) = self.split_tab {
            if sp == ix {
                self.split_tab = None;
            } else if sp > ix {
                self.split_tab = Some(sp - 1);
            }
        }
        self.sync_assistant_context(cx);
        self.persist_session(cx);
        cx.notify();
    }

    pub fn open_structure_tab(
        &mut self,
        database: String,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg) = self.active_document_connection(cx).cloned() else { return };
        let st_entity = cx.new(|cx| {
            TableStructureState::new(
                cfg.id.clone(),
                cfg.db_type,
                database,
                schema,
                table,
                cfg.read_only,
                cfg.is_production,
                window,
                cx,
            )
        });
        self.reload_structure_tab(&st_entity, window, cx);
        self.tabs.push(DocumentTab::Structure(st_entity));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        cx.notify();
    }

    pub fn reload_structure_tab(
        &self,
        st_entity: &Entity<TableStructureState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let was_loading = st_entity.update(cx, |s, cx| {
            cx.notify();
            std::mem::replace(&mut s.loading, true)
        });
        let st = st_entity.read(cx);
        let conn_id = st.connection_id.clone();
        let db = st.database.clone();
        let sc = st.schema.clone();
        let tbl = st.table.clone();
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| load_table_structure(state, conn_id, db, sc, tbl));
        let st_c = st_entity.clone();
        cx.spawn_in(window, async move |_, cx| {
            let loaded = succeeded(fut.await, "The table structure could not be loaded", cx);
            let _ = cx.update(|window, cx| {
                st_c.update(cx, |s, cx| match loaded {
                    Some(structure) => s.load_metadata(structure, window, cx),
                    // What was read before can still be worked with.
                    None => {
                        s.loading = was_loading;
                        cx.notify();
                    }
                });
            });
        })
        .detach();
    }

    pub fn open_table_ddl_tab(
        &mut self,
        database: String,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg) = self.active_document_connection(cx).cloned() else { return };
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let rt = cx.global::<DbRuntime>();
        let cid = cfg.id.clone();
        let db = database.clone();
        let sc = schema.clone();
        let tbl = table.clone();
        let fut = rt.run(CancellationToken::new(), move |_| get_table_ddl(state, cid, db, sc, tbl));
        cx.spawn_in(window, async move |this, cx| {
            if let Some(ddl) = succeeded(fut.await, "The DDL could not be loaded", cx) {
                let _ = in_own_window(&this, cx, |ws, window, cx| {
                    ws.open_new_query_tab(Some(format!("-- DDL for {table}\n{ddl}\n")), window, cx);
                });
            }
        })
        .detach();
    }

    pub fn open_schema_diff_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pos) = self.tabs.iter().position(|t| matches!(t, DocumentTab::SchemaDiff(_))) {
            self.active_tab = pos;
            self.active_surface = WorkspaceSurface::Workspace;
            self.objects_tab_active = false;
            cx.notify();
            return;
        }
        let active = self.active_document_connection_id(cx);
        let sd = cx.new(|cx| SchemaDiffState::new(&self.connections, active.as_deref(), window, cx));
        self.tabs.push(DocumentTab::SchemaDiff(sd));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        cx.notify();
    }

    pub fn run_schema_diff(&mut self, sd_entity: Entity<SchemaDiffState>, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let Some(compared) = sd_entity.read(cx).sides(&self.connections, cx) else { return };
        let [src_cfg, tgt_cfg] = compared.clone();

        sd_entity.update(cx, |s, cx| {
            s.running = true;
            s.error = None;
            cx.notify();
        });

        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| compare_schemas(state, src_cfg, tgt_cfg));

        cx.spawn_in(window, async move |this, cx| {
            let res = fut.await;
            let chosen = this.read_with(cx, |ws, cx| sd_entity.read(cx).sides(&ws.connections, cx)).ok().flatten();
            sd_entity.update(cx, |s, cx| match res {
                // Another connection or schema was chosen meanwhile.
                _ if chosen.as_ref() != Some(&compared) => {
                    s.running = false;
                    cx.notify();
                }
                Ok(prep) => s.set_preparation(prep, cx),
                Err(err) => {
                    s.running = false;
                    s.error = Some(err);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn deploy_schema_diff_stmts(
        &self,
        sd_entity: Entity<SchemaDiffState>,
        stmts: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let Some([_, tgt_cfg]) = sd_entity.read(cx).sides(&self.connections, cx) else { return };
        let tgt_id = tgt_cfg.id.clone();
        if tgt_cfg.read_only {
            toast(
                window,
                cx,
                Status::Warning,
                "Target connection is read-only",
                Some("Schema deployment is blocked.".into()),
            );
            return;
        }
        let risky = stmts.iter().filter(|sql| is_dangerous_sql_for_database(sql, tgt_cfg.db_type)).count();
        let db = tgt_cfg.database.unwrap_or_else(|| "main".into());
        let sc = tgt_cfg.default_schema;
        let run_deploy = move |window: &mut Window, cx: &mut App| {
            let (state, tgt_id, db, stmts, sc) = (state.clone(), tgt_id.clone(), db.clone(), stmts.clone(), sc.clone());
            let rt = cx.global::<DbRuntime>();
            let fut = rt.run(CancellationToken::new(), move |_| async move {
                Ok::<_, String>(deploy_schema_diff(state, tgt_id, db, stmts, sc, true).await)
            });
            // The script leaves the tab as it starts: running it twice is never right, also not
            // when it stopped halfway. Comparing again shows what is left.
            let sd = sd_entity.clone();
            sd.update(cx, |s, cx| {
                s.discard_result(cx);
                s.deploying = true;
            });
            window
                .spawn(cx, async move |cx| {
                    let (status, error) = match fut.await {
                        Ok(res) => (res.status, res.error),
                        Err(error) => ("unknown".into(), Some(error)),
                    };
                    let _ = cx.update(|window, cx| {
                        sd.update(cx, |s, cx| {
                            s.deploying = false;
                            cx.notify();
                        });
                        if status == "committed" {
                            let next = "Compare again to check the result.".into();
                            toast(window, cx, Status::Success, "Schema diff deployed", Some(next));
                        } else {
                            let title = format!("Deploy status: {status}");
                            toast(window, cx, Status::Danger, title, error.map(Into::into));
                        }
                    });
                })
                .detach();
        };
        if risky > 0 || self.safety_prefs.requires_confirmation(tgt_cfg.is_production, true) {
            let mut question = format!("Deploy schema changes to target \"{}\"?", tgt_cfg.name);
            if risky > 0 {
                question =
                    format!("{question} Statements that change or drop what is there: {risky}. This cannot be undone.");
            }
            confirm_destructive_sql(window, cx, "Deploy Structure Sync", question, "Deploy", run_deploy);
        } else {
            run_deploy(window, cx);
        }
    }

    pub fn record_monitoring_sample(&self, duration_ms: f32, source: &str, message: String, cx: &mut App) {
        let now = chrono::Local::now().format("%H:%M:%S").to_string();
        for tab in &self.tabs {
            if let super::DocumentTab::Monitoring(mon) = tab {
                let line = prism_ui::LogLine {
                    time: now.clone().into(),
                    level: prism_ui::LogLevel::Info,
                    source: source.to_string().into(),
                    message: message.clone().into(),
                };
                mon.update(cx, |m, cx| {
                    m.record_sample(duration_ms, Some(line));
                    cx.notify();
                });
            }
        }
    }

    pub fn open_data_compare_tab(
        &mut self,
        _database: String,
        _schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cid = self.active_document_connection_id(cx);
        let conns = self.connections.clone();
        let dc = cx.new(|cx| DataCompareState::new(&conns, cid.as_deref(), table, window, cx));
        self.tabs.push(DocumentTab::DataCompare(dc));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        cx.notify();
    }

    pub fn run_data_compare(&self, dc_entity: Entity<DataCompareState>, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let st = dc_entity.read(cx);
        let src_id = st.source_conn_id.clone();
        let tgt_id = st.target_conn_id.clone();
        let src_table = st.source_table.clone();
        let tgt_table = st.target_table.clone();
        let keys: Vec<String> =
            st.key_columns_csv.split(',').map(str::trim).filter(|s| !s.is_empty()).map(ToOwned::to_owned).collect();
        let src_cfg = self.connections.iter().find(|c| c.id == src_id).cloned();
        let tgt_cfg = self.connections.iter().find(|c| c.id == tgt_id).cloned();
        let (Some(src_cfg), Some(tgt_cfg)) = (src_cfg, tgt_cfg) else { return };

        dc_entity.update(cx, |s, cx| {
            s.running = true;
            s.error = None;
            cx.notify();
        });

        let rt = cx.global::<DbRuntime>();
        let compared = (src_cfg.id.clone(), tgt_cfg.id.clone());
        let fut = rt.run(CancellationToken::new(), move |_| async move {
            let src_db = src_cfg.database.unwrap_or_else(|| "main".into());
            let tgt_db = tgt_cfg.database.unwrap_or_else(|| "main".into());
            let src_sc = src_cfg.default_schema.unwrap_or_default();
            let tgt_sc = tgt_cfg.default_schema.unwrap_or_default();
            let cols =
                get_columns(state.clone(), src_cfg.id.clone(), src_db.clone(), src_sc.clone(), src_table.clone())
                    .await?;
            let col_names: Vec<String> = cols.into_iter().map(|c| c.name).collect();
            let opts = DataCompareFromTablesOptions {
                source_connection_id: src_cfg.id,
                source_database: src_db,
                source_schema: src_sc,
                source_table: src_table,
                target_connection_id: tgt_cfg.id,
                target_database: tgt_db,
                target_schema: tgt_sc,
                target_table: tgt_table,
                columns: col_names,
                key_columns: keys,
                ignored_columns: Vec::new(),
                source_columns: None,
                fetch_batch_size: Some(2000),
                degradation_threshold: None,
                sampling_strategy: None,
                enable_checksum: None,
            };
            compare_data_tables_live(state, opts).await
        });

        cx.spawn_in(window, async move |_, cx| {
            let res = fut.await;
            let _ = cx.update(|window, cx| {
                dc_entity.update(cx, |s, cx| match res {
                    // Another connection was chosen meanwhile.
                    _ if (&s.source_conn_id, &s.target_conn_id) != (&compared.0, &compared.1) => {
                        s.running = false;
                        cx.notify();
                    }
                    Ok(prep) => s.set_result(prep, window, cx),
                    Err(err) => {
                        s.running = false;
                        s.error = Some(err);
                        cx.notify();
                    }
                });
            });
        })
        .detach();
    }

    pub fn open_er_diagram_tab(
        &mut self,
        database: String,
        schema: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg) = self.active_document_connection(cx).cloned() else { return };
        let er = cx.new(|_| ErDiagramState::new(cfg.id.clone(), database, schema));
        self.reload_er_diagram(&er, window, cx);
        self.tabs.push(DocumentTab::ErDiagram(er));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        self.sync_assistant_context(cx);
        cx.notify();
    }

    pub fn reload_er_diagram(&self, er_entity: &Entity<ErDiagramState>, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let st = er_entity.read(cx);
        let conn_id = st.connection_id.clone();
        let db = st.database.clone();
        let sc = st.schema.clone();
        let rt = cx.global::<DbRuntime>();
        let fut = rt.run(CancellationToken::new(), move |_| async move {
            let (cols, mut problems) = get_all_columns(state.clone(), conn_id.clone(), db.clone(), sc.clone()).await?;
            let tables = list_tables(state.clone(), conn_id.clone(), db.clone(), sc.clone()).await?;
            let views = tables.into_iter().filter(|table| table.table_type.to_uppercase().contains("VIEW"));
            let views: std::collections::HashSet<_> = views.map(|view| view.name).collect();
            let (fks, unread) = list_foreign_keys_for_database(state, conn_id, db, sc).await?;
            problems.extend(unread);
            Ok::<_, String>((cols, views, fks, problems))
        });
        let er_c = er_entity.clone();
        cx.spawn_in(window, async move |_, cx| {
            let res = fut.await;
            er_c.update(cx, |s, cx| {
                match res {
                    Ok((cols, views, fks, problems)) => {
                        s.views = views;
                        s.load_schema_graph(cols, fks);
                        s.error = unread_parts(&problems);
                    }
                    Err(err) => {
                        s.loading = false;
                        s.error = Some(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn export_docs_prompt(
        &self,
        database: String,
        schema: String,
        format: DocsExportFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(conn_id) = self.active_document_connection_id(cx) else { return };
        self.export_docs_prompt_for_connection(conn_id, database, schema, format, window, cx);
    }

    pub fn export_docs_prompt_for_connection(
        &self,
        conn_id: String,
        database: String,
        schema: String,
        format: DocsExportFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let ext = match format {
            DocsExportFormat::Html => "html",
            DocsExportFormat::Dbml => "dbml",
            DocsExportFormat::Markdown => "md",
        };
        let chosen = choose_folder("Select destination directory for database docs", window, cx);
        let rt = cx.global::<DbRuntime>();
        let handle = rt.handle();
        cx.spawn_in(window, async move |_, cx| {
            if let Some(dir) = chosen.await {
                let out_path = unused_path(&dir, &format!("{database}-docs"), ext);
                let schema_opt = (!schema.is_empty()).then_some(schema);
                let res = handle
                    .spawn(export_database_docs(state, conn_id, database, schema_opt, out_path.clone(), format))
                    .await;
                let _ = cx.update(|window, cx| match res {
                    Ok(Ok(count)) => toast(
                        window,
                        cx,
                        Status::Success,
                        format!("Exported {count} tables"),
                        Some(out_path.to_string_lossy().to_string().into()),
                    ),
                    Ok(Err(err)) => toast(window, cx, Status::Danger, "Docs export failed", Some(err.into())),
                    Err(err) => toast(window, cx, Status::Danger, "Docs export failed", Some(err.to_string().into())),
                });
            }
        })
        .detach();
    }
}
