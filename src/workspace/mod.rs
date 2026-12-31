use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use dbx_ai_provider::ai::AiProvider;
use dbx_types::models::connection::{ConnectionConfig, DatabaseType};
use gpui_kit::component::input::InputState;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AsyncWindowContext, Context, Entity, EntityId, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, WeakEntity,
    Window, div, prelude::FluentBuilder as _, px,
};
use prism_ui::prelude::*;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::app::parameters::QueryParameters;
use crate::app::{AdminTab, default_ai_config, default_connection_config, ensure_real_services};
use crate::commands::{
    CancelQuery, CheckForUpdates, CloseTab, DismissModal, ExplainQuery, FindUsages, FocusNavigation, FormatSql,
    NewConnection, NewQueryTab, NextTab, OpenAbout, OpenAdministration, OpenAssistant, OpenBackup, OpenCommandPalette,
    OpenConnectionCenter, OpenDataCompare, OpenErDiagram, OpenMonitoring, OpenPlugins, OpenQuickOpen, OpenSchemaDiff,
    OpenSettings, OpenTransfer, PrevTab, RefreshExplorer, RunAllStatements, RunQuery, SaveOrApply, ToggleAssistant,
    ToggleInspector, ToggleSidebar, ToggleSplitPane,
};
use crate::components::list_cursor::ListCursor;
use crate::components::toast;
use crate::components::{
    DialogField, NavIconKind, StatusStripProps, TabIcon, TabItemView, ToolbarCategory, WorkspaceToolbarCallbacks,
    WorkspaceToolbarProps, confirm_destructive_sql, field_dialog, open_about, render_status_strip, render_tab_strip,
    render_workspace_toolbar,
};
use crate::features::administration::AdministrationState;
use crate::features::assistant::AssistantState;
use crate::features::backup::BackupWorkbenchState;
use crate::features::connections::{
    ConnectionCenterCallbacks, ConnectionCenterState, ConnectionEditorState, render_connection_center,
};
use crate::features::data_grid::{DataGridCallbacks, DataGridViewState, GridLayout, render_data_grid_view};
use crate::features::diagrams::{ErDiagramCallbacks, ErDiagramState, render_er_diagram_view};
use crate::features::explorer::{
    ExplorerCallbacks, ExplorerSidebarProps, ExplorerState, dialect_badge_name, render_explorer_sidebar,
};
use crate::features::info_pane::{InfoPaneCallbacks, InfoPaneProps, InfoPaneTab, render_info_pane};
use crate::features::messaging::MessagingWorkbenchState;
use crate::features::monitoring::MonitoringState;
use crate::features::nosql::{DocumentWorkbenchState, KvAdminState, RedisWorkbenchState, VectorWorkbenchState};
use crate::features::objects::{
    ObjectDetailItem, ObjectKey, ObjectsBrowserCallbacks, ObjectsBrowserProps, ObjectsViewMode,
    collect_category_objects, render_objects_browser,
};
use crate::features::plugins::PluginsWorkbenchState;
use crate::features::query::completion::Goto;
use crate::features::query::{QueryTabState, QueryViewCallbacks, render_query_workspace};
use crate::features::schema::{
    DataCompareCallbacks, DataCompareState, SchemaDiffCallbacks, SchemaDiffState, TableStructureCallbacks,
    TableStructureState, render_data_compare_view, render_schema_diff_view, render_table_structure_view,
};
use crate::features::settings::{SettingsCallbacks, SettingsSection, SettingsViewProps, render_settings_view};
use crate::features::tools::{OpenTool, ToolTab};
use crate::features::transfer::TransferWorkbenchState;
use crate::i18n::{Locale, tr};
use crate::persistence::{ConnectionGroupEntry, SafetyPreferences, Snippet};
use crate::tasks::TaskTracker;
use crate::theme::{ConnectionEnv, NavicatPalette};
use crate::update::UpdatePreferences;

pub mod commands;
pub mod fixtures;
mod master_password;
pub mod routing;
pub mod routing_ext;
pub mod routing_multi_model;
pub mod routing_ops;
mod saved_queries;
mod tools;
pub mod updates;
pub mod windows;

pub use fixtures::FixtureKind;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorkspaceSurface {
    #[default]
    Connections,
    Workspace,
    Plugins,
    Settings,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RightDockMode {
    #[default]
    Closed,
    Inspector,
    Assistant,
}

#[derive(Clone)]
pub enum DocumentTab {
    Query(Entity<QueryTabState>),
    DataGrid(Entity<DataGridViewState>),
    Structure(Entity<TableStructureState>),
    SchemaDiff(Entity<SchemaDiffState>),
    DataCompare(Entity<DataCompareState>),
    ErDiagram(Entity<ErDiagramState>),
    Redis(Entity<RedisWorkbenchState>),
    Document(Entity<DocumentWorkbenchState>),
    Vector(Entity<VectorWorkbenchState>),
    KvAdmin(Entity<KvAdminState>),
    Messaging(Entity<MessagingWorkbenchState>),
    Administration(Entity<AdministrationState>),
    Monitoring(Entity<MonitoringState>),
    Transfer(Entity<TransferWorkbenchState>),
    Backup(Entity<BackupWorkbenchState>),
    Assistant(Entity<AssistantState>),
    Tool(ToolTab),
}

impl DocumentTab {
    pub fn entity_id(&self) -> gpui_kit::EntityId {
        match self {
            Self::Query(tab) => tab.entity_id(),
            Self::DataGrid(tab) => tab.entity_id(),
            Self::Structure(tab) => tab.entity_id(),
            Self::SchemaDiff(tab) => tab.entity_id(),
            Self::DataCompare(tab) => tab.entity_id(),
            Self::ErDiagram(tab) => tab.entity_id(),
            Self::Redis(tab) => tab.entity_id(),
            Self::Document(tab) => tab.entity_id(),
            Self::Vector(tab) => tab.entity_id(),
            Self::KvAdmin(tab) => tab.entity_id(),
            Self::Messaging(tab) => tab.entity_id(),
            Self::Administration(tab) => tab.entity_id(),
            Self::Monitoring(tab) => tab.entity_id(),
            Self::Transfer(tab) => tab.entity_id(),
            Self::Backup(tab) => tab.entity_id(),
            Self::Assistant(tab) => tab.entity_id(),
            Self::Tool(tab) => tab.view.entity_id(),
        }
    }
}

pub struct ThopteraWorkspace {
    pub focus_handle: FocusHandle,
    menu_bar: Option<Entity<gpui_kit::component::menu::AppMenuBar>>,
    /// Set once the saved session was read. Before that, and for one-off windows,
    /// writing would replace the user's session with an incomplete one.
    session_ready: bool,
    last_saved_session: Option<crate::persistence::WorkspaceSession>,
    pub active_surface: WorkspaceSurface,
    pub right_dock: RightDockMode,
    pub right_dock_width: f32,
    pub objects_tab_active: bool,
    pub object_category: ToolbarCategory,
    pub objects_view_mode: ObjectsViewMode,
    pub objects_filter_input: Entity<InputState>,
    /// The first is the one that the information pane describes.
    pub selected_objects: Vec<ObjectKey>,
    pub info_pane_tab: InfoPaneTab,
    pub nav_active_only: bool,
    pub nav_favorites_only: bool,
    pub connections: Vec<ConnectionConfig>,
    pub groups: Vec<ConnectionGroupEntry>,
    pub connected_ids: HashSet<String>,
    pub favorites: HashSet<String>,
    pub snippets: Vec<Snippet>,
    pub recents: Vec<String>,
    pub active_connection_id: Option<String>,
    pub active_database: Option<String>,
    /// The database that was chosen in the tree while this document was in front, for the next query.
    chosen_database: Option<(gpui_kit::EntityId, String)>,
    pub sidebar_collapsed: bool,
    pub sidebar_width: f32,
    pub tree_cursor: Entity<ListCursor>,
    pub objects_cursor: Entity<ListCursor>,
    pub tabs: Vec<DocumentTab>,
    pub active_tab: usize,
    pub split_tab: Option<usize>,
    pub connection_center: Entity<ConnectionCenterState>,
    pub standalone_editor: Option<Entity<ConnectionEditorState>>,
    pub main_window: Option<AnyWindowHandle>,
    pub secondary_windows: windows::SecondaryWindows,
    pub explorer: Entity<ExplorerState>,
    pub explorers_by_conn: HashMap<String, Entity<ExplorerState>>,
    pub assistant: Entity<AssistantState>,
    pub plugins: Entity<PluginsWorkbenchState>,
    pub settings_section: SettingsSection,
    pub safety_prefs: SafetyPreferences,
    pub grid_column_widths: HashMap<String, HashMap<String, f32>>,
    pub grid_layouts: HashMap<String, GridLayout>,
    /// What saved queries know about their parameters, by the id of the query.
    pub query_parameters: HashMap<String, QueryParameters>,
    pub default_page_size: usize,
    pub tracker: TaskTracker,
    pub updates: Entity<updates::Updates>,
    pub update_prefs: UpdatePreferences,
    pub active_query_cancels: HashMap<EntityId, CancellationToken>,
    pub locale: Locale,
    pub mcp_policy: dbx_core::storage::McpGlobalPolicy,
    pub _subs: Vec<Subscription>,
}

impl Focusable for ThopteraWorkspace {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ThopteraWorkspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_session(true, window, cx)
    }

    fn new_with_session(load_session: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        ensure_real_services(cx);
        let connection_center = cx.new(|cx| ConnectionCenterState::new(window, cx));
        let nav_filter = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let explorer = cx.new(|cx| ExplorerState::new(nav_filter, cx));
        let assistant = cx.new(|cx| {
            AssistantState::new(String::new(), String::new(), None, default_ai_config(AiProvider::Openai), window, cx)
        });
        let plugins = cx.new(|cx| PluginsWorkbenchState::new(window, cx));
        let objects_filter_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let menu_bar = (!crate::platform::HAS_SYSTEM_MENU_BAR).then(|| gpui_kit::component::menu::AppMenuBar::new(cx));
        let mut ws = Self {
            focus_handle,
            menu_bar,
            session_ready: false,
            last_saved_session: None,
            active_surface: WorkspaceSurface::Workspace,
            right_dock: RightDockMode::Closed,
            right_dock_width: 276.0,
            objects_tab_active: true,
            object_category: ToolbarCategory::Table,
            objects_view_mode: ObjectsViewMode::Detail,
            objects_filter_input,
            selected_objects: Vec::new(),
            info_pane_tab: InfoPaneTab::General,
            nav_active_only: false,
            nav_favorites_only: false,
            connections: Vec::new(),
            groups: Vec::new(),
            connected_ids: HashSet::new(),
            favorites: HashSet::new(),
            snippets: Vec::new(),
            recents: Vec::new(),
            active_connection_id: None,
            active_database: None,
            chosen_database: None,
            sidebar_collapsed: false,
            sidebar_width: 220.0,
            tree_cursor: cx.new(ListCursor::new),
            objects_cursor: cx.new(ListCursor::new),
            tabs: Vec::new(),
            active_tab: 0,
            split_tab: None,
            connection_center,
            standalone_editor: None,
            main_window: Some(window.window_handle()),
            secondary_windows: Default::default(),
            explorer,
            explorers_by_conn: HashMap::new(),
            assistant,
            plugins,
            settings_section: SettingsSection::General,
            safety_prefs: SafetyPreferences::default(),
            grid_column_widths: HashMap::new(),
            grid_layouts: HashMap::new(),
            query_parameters: HashMap::new(),
            default_page_size: 1000,
            tracker: TaskTracker::default(),
            updates: {
                let this = cx.entity().downgrade();
                cx.new(|_| updates::Updates::new(this))
            },
            update_prefs: UpdatePreferences::default(),
            active_query_cancels: HashMap::new(),
            locale: Locale::default(),
            mcp_policy: Default::default(),
            _subs: Vec::new(),
        };
        if load_session {
            ws.load_initial_data(window, cx);
        }
        ws.install_lifecycle_handlers(window, cx);
        ws.load_mcp_policy_on_boot(window, cx);
        ws.load_assistant_saved_config(window, cx);
        ws.start_updates(window, cx);
        ws
    }

    /// The toolbar button that belongs to what is in front.
    fn toolbar_category(&self) -> ToolbarCategory {
        match self.tabs.get(self.active_tab).filter(|_| !self.objects_tab_active) {
            Some(DocumentTab::Transfer(_)) => ToolbarCategory::Transfer,
            Some(DocumentTab::ErDiagram(_)) => ToolbarCategory::Model,
            Some(DocumentTab::Monitoring(_)) => ToolbarCategory::Monitor,
            _ => self.object_category,
        }
    }

    pub fn with_fixture(kind: FixtureKind, window: &mut Window, cx: &mut Context<Self>) -> Self {
        fixtures::build_fixture_workspace(kind, window, cx)
    }

    pub fn open_sqlite_path(
        path: String,
        open_table: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut ws = Self::new_with_session(false, window, cx);
        let label = std::path::Path::new(&path)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("SQLite Database")
            .to_string();
        let mut cfg = crate::app::default_connection_config(DatabaseType::Sqlite, label);
        cfg.id = format!("cli-sqlite-{}", Uuid::new_v4());
        cfg.host = path;
        cfg.port = 0;
        cfg.database = Some("main".into());
        ws.connections.insert(0, cfg.clone());
        ws.active_surface = WorkspaceSurface::Workspace;
        ws.objects_tab_active = true;
        ws.right_dock = RightDockMode::Inspector;
        ws.right_dock_width = 276.0;
        if let Some(table_name) = open_table {
            let Ok(state) = cx.global::<crate::app::AppServices>().app_state() else {
                ws.connect_and_open(cfg, window, cx);
                return ws;
            };
            let rt = cx.global::<crate::tasks::DbRuntime>();
            let cfg_clone = cfg.clone();
            let fut = rt.run(CancellationToken::new(), move |_| crate::app::connect_connection(state, cfg_clone));
            cx.spawn_in(window, async move |this, cx| {
                if let Some(dbs) = succeeded(fut.await, "The database could not be opened", cx) {
                    let _ = in_own_window(&this, cx, |ws, window, cx| {
                        ws.connected_ids.insert(cfg.id.clone());
                        ws.active_connection_id = Some(cfg.id.clone());
                        let default_db = dbs.first().map(|d| d.name.clone()).unwrap_or_else(|| "main".into());
                        ws.active_database = Some(default_db.clone());
                        let exp = ws.explorer_for_connection(&cfg, window, cx);
                        exp.update(cx, |exp, cx| exp.set_databases(dbs, cx));
                        ws.fetch_schemas_for_connection(cfg.id.clone(), default_db.clone(), window, cx);
                        ws.open_table_tab_for_connection(
                            cfg.id.clone(),
                            default_db,
                            String::new(),
                            table_name,
                            window,
                            cx,
                        );
                    });
                }
            })
            .detach();
        } else {
            ws.connect_and_open(cfg, window, cx);
        }
        ws
    }

    /// The document the user sees. While the Objects tab is in front, the open documents are hidden.
    fn front_document(&self) -> Option<&DocumentTab> {
        if self.objects_tab_active { None } else { self.tabs.get(self.active_tab) }
    }

    /// Brings the Objects tab forward for the connection the user is looking at.
    pub fn show_objects(&mut self, database: Option<String>, cx: &mut Context<Self>) {
        let database = database.or_else(|| self.active_document_database(cx));
        self.active_connection_id = self.active_document_connection_id(cx);
        self.active_database = database;
        self.objects_tab_active = true;
        self.sync_assistant_context(cx);
        cx.notify();
    }

    /// The list of objects follows the tree. A document in front stays, and keeps its own database.
    fn choose_database(&mut self, database: String, cx: &mut Context<Self>) {
        match self.front_document().map(DocumentTab::entity_id) {
            Some(front) => self.chosen_database = Some((front, database)),
            None => self.active_database = Some(database),
        }
        cx.notify();
    }

    /// The database that a new query is about: what was chosen last, in the tree or by its document.
    pub fn database_for_query(&self, cx: &App) -> Option<String> {
        let front = self.front_document().map(DocumentTab::entity_id);
        let chosen = self.chosen_database.clone().filter(|(document, _)| Some(*document) == front);
        chosen.map(|(_, database)| database).or_else(|| self.active_document_database(cx))
    }

    /// Makes a connection the active one. A document of another connection gives way to the Objects tab,
    /// because the tree and the toolbar follow the document in front.
    pub fn select_connection(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_document_connection_id(cx).is_some_and(|front| front != id) {
            self.objects_tab_active = true;
        }
        self.active_connection_id = Some(id.clone());
        if let Some(cfg) = self.connections.iter().find(|c| c.id == id).cloned() {
            let exp = self.explorer_for_connection(&cfg, window, cx);
            let known = exp.read(cx).databases.first().map(|db| db.name.clone());
            self.active_database = cfg.database.clone().filter(|db| !db.is_empty()).or(known);
            // Selecting is not connecting: that takes a double-click.
            if self.connected_ids.contains(&cfg.id)
                && let Some(db) = self.active_database.clone()
                && exp.read(cx).tables_by_scope.is_empty()
                && exp.read(cx).non_relational_groups.is_empty()
            {
                self.fetch_schemas_for_connection(cfg.id, db, window, cx);
            }
        }
        self.sync_assistant_context(cx);
        cx.notify();
    }

    /// The open diagram of the connection and database shown by the Objects tab.
    fn er_diagram_tab(&self, cx: &App) -> Option<usize> {
        let (connection, database) = (self.active_document_connection_id(cx)?, self.active_document_database(cx)?);
        self.tabs.iter().position(|tab| match tab {
            DocumentTab::ErDiagram(er) => {
                let er = er.read(cx);
                er.connection_id == connection && er.database == database
            }
            _ => false,
        })
    }

    /// Resolves the authoritative connection ID bound to the currently active document tab.
    pub fn active_document_connection_id(&self, cx: &App) -> Option<String> {
        let bound = match self.front_document() {
            Some(DocumentTab::Query(q)) => q.read(cx).connection_id.clone(),
            Some(DocumentTab::DataGrid(g)) => Some(g.read(cx).connection_id.clone()),
            Some(DocumentTab::Structure(s)) => Some(s.read(cx).connection_id.clone()),
            Some(DocumentTab::ErDiagram(er)) => Some(er.read(cx).connection_id.clone()),
            Some(DocumentTab::Redis(rd)) => Some(rd.read(cx).connection_id.clone()),
            Some(DocumentTab::Document(doc)) => Some(doc.read(cx).connection_id.clone()),
            Some(DocumentTab::Vector(v)) => Some(v.read(cx).connection_id.clone()),
            Some(DocumentTab::KvAdmin(kv)) => Some(kv.read(cx).connection_id.clone()),
            Some(DocumentTab::Messaging(mq)) => Some(mq.read(cx).connection_id.clone()),
            Some(DocumentTab::Administration(a)) => Some(a.read(cx).connection_id.clone()),
            Some(DocumentTab::Backup(b)) => b.read(cx).connection_id.clone(),
            Some(DocumentTab::Assistant(a)) => Some(a.read(cx).connection_id.clone()),
            Some(DocumentTab::Tool(tool)) => tool.connection_id.clone(),
            Some(DocumentTab::SchemaDiff(_))
            | Some(DocumentTab::DataCompare(_))
            | Some(DocumentTab::Monitoring(_))
            | Some(DocumentTab::Transfer(_))
            | None => None,
        };
        bound.filter(|s| !s.is_empty()).or_else(|| self.active_connection_id.clone())
    }

    pub fn active_document_connection(&self, cx: &App) -> Option<&ConnectionConfig> {
        self.active_document_connection_id(cx).and_then(|id| self.connections.iter().find(|c| c.id == id))
    }

    pub fn active_document_database(&self, cx: &App) -> Option<String> {
        let conn = self.active_document_connection(cx)?;
        let db = match self.front_document() {
            None => self.active_database.clone(),
            Some(DocumentTab::Query(q)) => Some(q.read(cx).database.clone()),
            Some(DocumentTab::DataGrid(g)) => Some(g.read(cx).database.clone()),
            Some(DocumentTab::Structure(s)) => Some(s.read(cx).database.clone()),
            Some(DocumentTab::ErDiagram(er)) => Some(er.read(cx).database.clone()),
            Some(DocumentTab::Redis(rd)) => Some(format!("db{}", rd.read(cx).selected_db)),
            Some(DocumentTab::Document(doc)) => Some(doc.read(cx).database.clone()),
            Some(DocumentTab::Vector(v)) => Some(v.read(cx).database.clone()),
            Some(DocumentTab::Administration(a)) => Some(a.read(cx).database.clone()),
            Some(DocumentTab::Assistant(a)) => Some(a.read(cx).database.clone()),
            Some(DocumentTab::Tool(tool)) => Some(tool.database.clone()),
            _ => None,
        };
        db.filter(|s| !s.is_empty()).or_else(|| conn.database.clone()).or_else(|| {
            // Another connection may be the active one.
            self.active_database.clone().filter(|_| self.active_connection_id.as_ref() == Some(&conn.id))
        })
    }

    pub fn active_explorer(&self, cx: &App) -> Entity<ExplorerState> {
        if let Some(cid) = self.active_document_connection_id(cx)
            && let Some(exp) = self.explorers_by_conn.get(&cid)
        {
            return exp.clone();
        }
        self.explorer.clone()
    }

    pub fn sync_assistant_context(&self, cx: &mut App) {
        let Some(conn) = self.active_document_connection(cx).cloned() else {
            self.assistant.update(cx, |asst, cx| {
                asst.clear_connection();
                cx.notify();
            });
            return;
        };
        let db = self.active_document_database(cx).unwrap_or_default();
        self.assistant.update(cx, |asst, cx| {
            asst.sync_connection(conn.id.clone(), conn.name.clone(), db, conn.db_type);
            cx.notify();
        });
    }

    pub fn explorer_for_connection(
        &mut self,
        conn: &ConnectionConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ExplorerState> {
        if let Some(existing) = self.explorers_by_conn.get(&conn.id).cloned() {
            return existing;
        }
        let filter = self.explorer.read(cx).filter_input.clone();
        let exp = cx.new(|cx| ExplorerState::new(filter, cx));
        exp.update(cx, |e, cx| e.set_db_type(conn.db_type, window, cx));
        self.explorers_by_conn.insert(conn.id.clone(), exp.clone());
        exp
    }

    pub fn toggle_split_pane(&mut self, cx: &mut Context<Self>) {
        if self.split_tab.is_some() {
            self.split_tab = None;
        } else if self.tabs.len() > 1 {
            // The document beside this one.
            self.split_tab = Some(self.active_tab.checked_sub(1).unwrap_or(1));
        }
        cx.notify();
    }

    pub fn toggle_right_dock(&mut self, mode: RightDockMode, window: &mut Window, cx: &mut Context<Self>) {
        self.right_dock = if self.right_dock == mode { RightDockMode::Closed } else { mode };
        if self.right_dock == RightDockMode::Assistant {
            self.sync_assistant_context(cx);
            self.assistant.read(cx).prompt_textarea.clone().update(cx, |prompt, cx| prompt.focus(window, cx));
        } else if mode == RightDockMode::Assistant {
            self.focus_document(window, cx);
        }
        self.persist_session(cx);
        cx.notify();
    }

    fn render_connection_center_surface(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let cb = ConnectionCenterCallbacks {
            on_connect: Rc::new({
                let this = this.clone();
                move |cfg, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.connect_and_open(cfg, window, cx));
                }
            }),
            on_test: Rc::new({
                let this = this.clone();
                move |cfg, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.test_connection_cfg(cfg, window, cx));
                }
            }),
            on_save: Rc::new({
                let this = this.clone();
                move |cfg, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.save_connection_cfg(cfg, window, cx));
                }
            }),
            on_delete: Rc::new({
                let this = this.clone();
                move |id, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.delete_connection_id(id, window, cx));
                }
            }),
            on_toggle_favorite: Rc::new({
                let this = this.clone();
                move |id, _, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        if !ws.favorites.remove(&id) {
                            ws.favorites.insert(id);
                        }
                        ws.persist_session(cx);
                        cx.notify();
                    });
                }
            }),
            on_duplicate: Rc::new({
                let this = this.clone();
                move |mut cfg, window, cx| {
                    cfg.id = Uuid::new_v4().to_string();
                    cfg.name = format!("{} Copy", cfg.name);
                    let _ = this.update(cx, |ws, cx| ws.save_connection_cfg(cfg, window, cx));
                }
            }),
            on_back_to_workspace: Rc::new({
                let this = this.clone();
                move |_, cx| {
                    let _ = this.update(cx, |ws, cx| ws.dismiss_modal_surface(cx));
                }
            }),
            on_open_plugins: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_plugins_surface(window, cx));
                }
            }),
            on_open_settings: Rc::new({
                let this = this.clone();
                move |_, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_settings_surface(cx));
                }
            }),
            on_open_editor: Some(Rc::new({
                let this = this.clone();
                move |cfg, is_new, _, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_connection_editor_window(cfg, is_new, cx));
                }
            })),
            has_workspace_tabs: true,
        };
        render_connection_center(
            &self.connection_center,
            &self.connections,
            &self.groups,
            &self.connected_ids,
            &self.favorites,
            &self.recents,
            cb,
            window,
            cx,
        )
    }

    pub(crate) fn render_settings_surface(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let props = SettingsViewProps {
            section: self.settings_section,
            locale: self.locale,
            mcp_policy: self.mcp_policy.clone(),
            safety: self.safety_prefs.clone(),
            uses_master_password: self.uses_master_password(cx),
            saved_passwords_locked: self.saved_passwords_locked(cx),
            default_page_size: self.default_page_size,
            custom_width_tables: self.grid_column_widths.len(),
            has_workspace_tabs: true,
            automatic_updates: self.update_prefs.automatic,
        };
        let cb = SettingsCallbacks {
            on_select_section: Rc::new({
                let this = this.clone();
                move |sec, _, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.settings_section = sec;
                        cx.notify();
                    });
                }
            }),
            on_theme_changed: Rc::new({
                let this = this.clone();
                move |_, _, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.persist_session(cx);
                        cx.notify();
                    });
                }
            }),
            on_locale_changed: Rc::new({
                let this = this.clone();
                move |loc, _, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.locale = loc;
                        ws.persist_session(cx);
                        cx.notify();
                    });
                }
            }),
            on_mcp_changed: Rc::new({
                let this = this.clone();
                move |pol, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.save_mcp_policy_action(pol, window, cx));
                }
            }),
            on_safety_changed: Rc::new({
                let this = this.clone();
                move |safety, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.update_safety_preferences(safety, window, cx));
                }
            }),
            on_set_master_password: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.ask_new_master_password(window, cx));
                }
            }),
            on_remove_master_password: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.remove_master_password(window, cx));
                }
            }),
            on_lock_saved_passwords: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.lock_saved_passwords(window, cx));
                }
            }),
            on_delete_saved_passwords: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.delete_saved_passwords(window, cx));
                }
            }),
            on_page_size_changed: Rc::new({
                let this = this.clone();
                move |sz, _, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.default_page_size = sz;
                        ws.persist_session(cx);
                        cx.notify();
                    });
                }
            }),
            on_automatic_updates_changed: Rc::new({
                let this = this.clone();
                move |on, _, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.update_prefs.automatic = on;
                        ws.persist_session(cx);
                        cx.notify();
                    });
                }
            }),
            on_reset_column_widths: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.grid_column_widths.clear();
                        ws.grid_layouts.clear();
                        ws.persist_session(cx);
                        toast(window, cx, Status::Info, "Reset saved column widths", None);
                        cx.notify();
                    });
                }
            }),
            on_open_connections: Rc::new({
                let this = this.clone();
                move |_, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_connections_surface(cx));
                }
            }),
            on_open_workspace: Rc::new({
                let this = this.clone();
                move |_, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        if let Some(h) = ws.secondary_windows.preferences.take() {
                            let _ = h.update(cx, |_, win, _| win.remove_window());
                        }
                        ws.dismiss_modal_surface(cx);
                    });
                }
            }),
        };
        render_settings_view(props, cb, cx)
    }

    /// `table@database.schema (connection)`, so that equal names stay distinguishable.
    fn object_title(&self, connection_id: &str, name: &str, database: &str, schema: &str) -> SharedString {
        let place = [database, schema].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(".");
        let connection = self.connections.iter().find(|c| c.id == connection_id).map(|c| c.name.as_str());
        let place = if place.is_empty() { String::new() } else { format!("@{place}") };
        match connection {
            Some(connection) => format!("{name}{place} ({connection})").into(),
            None => format!("{name}{place}").into(),
        }
    }

    pub fn dismiss_modal_surface(&mut self, cx: &mut Context<Self>) {
        if self.active_surface != WorkspaceSurface::Workspace {
            self.connection_center.update(cx, |cc, cx| {
                cc.editor = None;
                cx.notify();
            });
            self.active_surface = WorkspaceSurface::Workspace;
            cx.notify();
        }
    }

    fn render_document_tab(&self, tab_ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        match self.tabs.get(tab_ix).cloned() {
            None => div()
                .flex_1()
                .h_full()
                .child(
                    EmptyState::new(IconName::Database, "No open document")
                        .message("Open a table from the explorer or start a SQL query.")
                        .action(Button::new("empty-open-q", "New SQL Query").primary().on_click({
                            let this = this.clone();
                            move |_, window, cx| {
                                let _ = this.update(cx, |ws, cx| ws.open_new_query_tab(None, window, cx));
                            }
                        })),
                )
                .into_any_element(),
            Some(DocumentTab::Query(q)) => {
                let q_run = q.clone();
                let q_run_all = q.clone();
                let q_exp = q.clone();
                let q_fmt = q.clone();
                let q_tx_b = q.clone();
                let q_tx_c = q.clone();
                let q_tx_r = q.clone();
                let q_ss = q.clone();
                let q_stop = q.clone();
                let cb = QueryViewCallbacks {
                    on_run: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let sql = q_run.read(cx).current_statement_sql(cx);
                            let _ = this.update(cx, |ws, cx| ws.run_query_entity(q_run.clone(), sql, window, cx));
                        }
                    }),
                    on_run_all: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let sql = q_run_all.read(cx).editor.read(cx).value().to_string();
                            let _ = this.update(cx, |ws, cx| {
                                ws.run_query_entity(q_run_all.clone(), sql, window, cx);
                            });
                        }
                    }),
                    on_measure: Rc::new({
                        let (this, query) = (this.clone(), q_exp.clone());
                        move |window, cx| {
                            let _ = this.update(cx, |ws, cx| ws.measure_query_entity(query.clone(), window, cx));
                        }
                    }),
                    on_explain: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let _ = this.update(cx, |ws, cx| ws.explain_query_entity(q_exp.clone(), window, cx));
                        }
                    }),
                    on_cancel: Rc::new({
                        let this = this.clone();
                        move |_, cx| {
                            let _ = this.update(cx, |ws, _| ws.cancel_query(q_stop.entity_id()));
                        }
                    }),
                    on_format: Rc::new(move |window, cx| {
                        q_fmt.update(cx, |st, cx| st.format_editor(window, cx));
                    }),
                    on_tx_begin: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let _ = this.update(cx, |ws, cx| ws.begin_query_tx(q_tx_b.clone(), window, cx));
                        }
                    }),
                    on_tx_commit: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let _ = this.update(cx, |ws, cx| ws.commit_query_tx(q_tx_c.clone(), window, cx));
                        }
                    }),
                    on_tx_rollback: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let _ = this.update(cx, |ws, cx| ws.rollback_query_tx(q_tx_r.clone(), window, cx));
                        }
                    }),
                    on_save: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let _ = this.update(cx, |ws, cx| ws.save_query(q_ss.clone(), window, cx));
                        }
                    }),
                    on_inspect_toggle: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let _ =
                                this.update(cx, |ws, cx| ws.toggle_right_dock(RightDockMode::Inspector, window, cx));
                        }
                    }),
                    on_builder_load: Rc::new({
                        let (this, q) = (this.clone(), q.clone());
                        move |window, cx| {
                            let _ = this.update(cx, |ws, cx| ws.load_query_builder(&q, window, cx));
                        }
                    }),
                };
                render_query_workspace(&q, cb, window, cx)
            }
            Some(DocumentTab::DataGrid(g)) => {
                let g_reload = g.clone();
                let g_page = g.clone();
                let g_apply = g.clone();
                let g_struct = g.clone();
                let g_ddl = g.clone();
                let cb = DataGridCallbacks {
                    on_reload: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let _ = this.update(cx, |ws, cx| {
                                if !ws.grid_navigation_blocked(&g_reload, window, cx) {
                                    ws.connect_and_reload_grid(&g_reload, window, cx);
                                }
                            });
                        }
                    }),
                    on_go_to_page: Rc::new({
                        let this = this.clone();
                        move |target, window, cx| {
                            let _ = this.update(cx, |ws, cx| ws.go_to_grid_page(&g_page, target, window, cx));
                        }
                    }),
                    on_apply_edits: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let _ = this.update(cx, |ws, cx| {
                                ws.apply_grid_edits(&g_apply, window, cx);
                            });
                        }
                    }),
                    on_load_structure: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let _ = this.update(cx, |ws, cx| ws.load_grid_structure(&g_struct, window, cx));
                        }
                    }),
                    on_apply_ddl: Rc::new({
                        let this = this.clone();
                        move |_, window, cx| {
                            let _ = this.update(cx, |ws, cx| {
                                if let Some(st_entity) = g_ddl.read(cx).structure_state.clone() {
                                    ws.apply_structure_ddl(&st_entity, window, cx);
                                }
                            });
                        }
                    }),
                    on_inspect_toggle: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let _ =
                                this.update(cx, |ws, cx| ws.toggle_right_dock(RightDockMode::Inspector, window, cx));
                        }
                    }),
                    on_open_inspector: Rc::new({
                        let this = this.clone();
                        move |_, cx| {
                            let _ = this.update(cx, |ws, cx| {
                                ws.right_dock = RightDockMode::Inspector;
                                cx.notify();
                            });
                        }
                    }),
                    on_save_column_widths: Rc::new({
                        let this = this.clone();
                        move |table_key, widths, _, cx| {
                            let _ = this.update(cx, |ws, cx| {
                                ws.grid_column_widths.insert(table_key, widths);
                                ws.persist_session(cx);
                            });
                        }
                    }),
                };
                render_data_grid_view(&g, cb, window, cx)
            }
            Some(DocumentTab::Structure(s)) => {
                let s_ref = s.clone();
                let s_app = s.clone();
                let cb = TableStructureCallbacks {
                    on_refresh: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let (this, table) = (this.clone(), s_ref.clone());
                            let reload = move |window: &mut Window, cx: &mut App| {
                                let _ = this.update(cx, |ws, cx| ws.reload_structure_tab(&table, window, cx));
                            };
                            let st = s_ref.read(cx);
                            if st.pending_statements.is_empty() {
                                return reload(window, cx);
                            }
                            let loss = format!("{}: changes that are not saved", st.table);
                            confirm(window, cx, "Read the table again?", loss, "Discard and Reload", true, reload);
                        }
                    }),
                    on_apply: Rc::new({
                        let this = this.clone();
                        move |_, window, cx| {
                            let _ = this.update(cx, |ws, cx| ws.apply_structure_ddl(&s_app, window, cx));
                        }
                    }),
                };
                render_table_structure_view(&s, cb, window, cx)
            }
            Some(DocumentTab::SchemaDiff(sd)) => {
                let sd_cmp = sd.clone();
                let sd_dep = sd.clone();
                let cb = SchemaDiffCallbacks {
                    on_compare: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let _ = this.update(cx, |ws, cx| ws.run_schema_diff(sd_cmp.clone(), window, cx));
                        }
                    }),
                    on_deploy: Rc::new({
                        let this = this.clone();
                        move |stmts, window, cx| {
                            let _ = this.update(cx, |ws, cx| {
                                ws.deploy_schema_diff_stmts(sd_dep.clone(), stmts, window, cx);
                            });
                        }
                    }),
                };
                render_schema_diff_view(&sd, cb, window, cx)
            }
            Some(DocumentTab::DataCompare(dc)) => {
                let dc_cmp = dc.clone();
                let dc_app = dc.clone();
                let cb = DataCompareCallbacks {
                    on_compare: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let _ = this.update(cx, |ws, cx| ws.run_data_compare(dc_cmp.clone(), window, cx));
                        }
                    }),
                    on_apply_sync: Rc::new({
                        let this = this.clone();
                        move |stmts, window, cx| {
                            let cid = dc_app.read(cx).target_conn_id.clone();
                            let _ = this.update(cx, |ws, cx| {
                                let Some(cfg) = ws.connections.iter().find(|c| c.id == cid).cloned() else { return };
                                if cfg.read_only {
                                    toast(window, cx, Status::Warning, "Target connection is read-only", None);
                                    return;
                                }
                                let run_sync = {
                                    let dc_app = dc_app.clone();
                                    let stmts = stmts.clone();
                                    let cid = cid.clone();
                                    let db = cfg.database.clone().unwrap_or_else(|| "main".into());
                                    let this_sync = this.clone();
                                    move |window: &mut Window, cx: &mut App| {
                                        let Ok(state) = cx.global::<crate::app::AppServices>().app_state() else {
                                            return;
                                        };
                                        let rt = cx.global::<crate::tasks::DbRuntime>();
                                        let cid_r = cid.clone();
                                        let db_r = db.clone();
                                        let stmts_r = stmts.clone();
                                        let fut = rt.run(CancellationToken::new(), move |_| {
                                            crate::app::apply_dml_statements(state, cid_r, db_r, stmts_r)
                                        });
                                        let dc_c = dc_app.clone();
                                        let this_in = this_sync.clone();
                                        window
                                            .spawn(cx, async move |cx| {
                                                if succeeded(fut.await, "The data was not synchronized", cx).is_some() {
                                                    let _ = cx.update(|window, cx| {
                                                        toast(window, cx, Status::Success, "Data synchronized", None);
                                                        let _ = this_in.update(cx, |ws, cx| {
                                                            ws.run_data_compare(dc_c, window, cx);
                                                        });
                                                    });
                                                }
                                            })
                                            .detach();
                                    }
                                };
                                let deletes = dc_app.read(cx).prep.as_ref().map_or(0, |p| p.result.removed.len());
                                if deletes > 0 || ws.safety_prefs.requires_confirmation(cfg.is_production, true) {
                                    let count = stmts.len();
                                    let mut question =
                                        format!("Apply {count} synchronization statement(s) to target {}?", cfg.name);
                                    if deletes > 0 {
                                        question = format!("{question} Rows that are deleted there: {deletes}.");
                                    }
                                    confirm_destructive_sql(
                                        window,
                                        cx,
                                        "Confirm Data Synchronization",
                                        question,
                                        "Apply Sync",
                                        run_sync,
                                    );
                                } else {
                                    run_sync(window, cx);
                                }
                            });
                        }
                    }),
                };
                render_data_compare_view(&dc, cb, window, cx)
            }
            Some(DocumentTab::ErDiagram(er)) => {
                let er_ref = er.clone();
                let er_open = er.clone();
                let er_exp = er.clone();
                let cb = ErDiagramCallbacks {
                    on_refresh: Rc::new({
                        let this = this.clone();
                        move |window, cx| {
                            let _ = this.update(cx, |ws, cx| ws.reload_er_diagram(&er_ref, window, cx));
                        }
                    }),
                    on_open_table: Rc::new({
                        let this = this.clone();
                        move |tbl, window, cx| {
                            let st = er_open.read(cx);
                            let (cid, db, sc) = (st.connection_id.clone(), st.database.clone(), st.schema.clone());
                            let _ = this.update(cx, |ws, cx| {
                                ws.open_table_tab_for_connection(cid, db, sc, tbl, window, cx);
                            });
                        }
                    }),
                    on_export_docs: Rc::new({
                        let this = this.clone();
                        move |fmt, window, cx| {
                            let st = er_exp.read(cx);
                            let (cid, db, sc) = (st.connection_id.clone(), st.database.clone(), st.schema.clone());
                            let _ = this.update(cx, |ws, cx| {
                                ws.export_docs_prompt_for_connection(cid, db, sc, fmt, window, cx);
                            });
                        }
                    }),
                };
                render_er_diagram_view(&er, cb, window, cx)
            }
            Some(DocumentTab::Redis(rd)) => self.render_redis_tab(&rd, window, cx),
            Some(DocumentTab::Document(doc)) => self.render_document_workbench_tab(&doc, window, cx),
            Some(DocumentTab::Vector(vec_st)) => self.render_vector_tab(&vec_st, window, cx),
            Some(DocumentTab::KvAdmin(kv)) => self.render_kv_tab(&kv, window, cx),
            Some(DocumentTab::Messaging(mq)) => self.render_messaging_tab(&mq, window, cx),
            Some(DocumentTab::Administration(adm)) => self.render_admin_tab(&adm, window, cx),
            Some(DocumentTab::Monitoring(mon)) => self.render_monitoring_tab(&mon, window, cx),
            Some(DocumentTab::Transfer(tr)) => self.render_transfer_tab(&tr, window, cx),
            Some(DocumentTab::Backup(bk)) => self.render_backup_tab(&bk, window, cx),
            Some(DocumentTab::Assistant(asst)) => self.render_assistant_panel(&asst, false, window, cx),
            Some(DocumentTab::Tool(tool)) => tool.view.into_any_element(),
        }
    }

    /// The connection of the active document, unless it only allows reading.
    fn writable_connection(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<ConnectionConfig> {
        let cfg = self.active_document_connection(cx).cloned()?;
        if cfg.read_only {
            toast(window, cx, Status::Warning, "Connection is read-only", None);
            return None;
        }
        Some(cfg)
    }

    fn confirm_drop(
        &mut self,
        database: String,
        items: Vec<ObjectDetailItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Saved queries are kept here and not in the database, so a read-only connection does not matter.
        if let Some(saved) = items.iter().map(|item| self.saved_query(item, cx)).collect::<Option<Vec<_>>>()
            && !saved.is_empty()
            && self.object_category == ToolbarCategory::Query
        {
            self.delete_saved_queries(saved, window, cx);
            return;
        }
        let Some(cfg) = self.writable_connection(window, cx) else { return };
        let mut statements = Vec::new();
        for item in &items {
            let Some(sql) = crate::features::objects::drop_object_sql(cfg.db_type, item) else {
                let detail = format!("{} is not a database object.", item.name);
                toast(window, cx, Status::Info, "Nothing to drop", Some(detail.into()));
                return;
            };
            statements.push(crate::app::ObjectStatement::new(cfg.db_type, item, sql));
        }
        self.confirm_object_change(&cfg, database, ["Drop", "Dropped"], items, statements, window, cx);
    }

    fn confirm_empty(
        &mut self,
        database: String,
        items: Vec<ObjectDetailItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg) = self.writable_connection(window, cx) else { return };
        let statement = |item| {
            let sql = crate::features::objects::empty_table_sql(cfg.db_type, item)?;
            Some(crate::app::ObjectStatement::new(cfg.db_type, item, sql))
        };
        let Some(statements) = items.iter().map(statement).collect() else { return };
        self.confirm_object_change(&cfg, database, ["Empty", "Emptied"], items, statements, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn confirm_object_change(
        &mut self,
        cfg: &ConnectionConfig,
        database: String,
        [verb, done]: [&'static str; 2],
        items: Vec<ObjectDetailItem>,
        statements: Vec<crate::app::ObjectStatement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let what = match items.as_slice() {
            [] => return,
            [item] => item.name.clone(),
            many => format!("{} objects", many.len()),
        };
        let effect =
            if verb == "Empty" { "This removes every row and cannot be undone." } else { "This cannot be undone." };
        let sql: Vec<String> = statements.iter().map(|statement| statement.sql.clone()).collect();
        let summary = format!("Connection: {}\n\n{}\n\n{effect}", cfg.name, statement_list(&sql));
        let run = object_change(&cfg.id, &database, format!("{done} {what}"), cx);
        confirm_destructive_sql(window, cx, format!("{verb} {what}"), summary, verb, move |window, cx| {
            run(statements.clone(), window, cx);
        });
    }

    fn ask_new_name(&mut self, database: String, item: ObjectDetailItem, window: &mut Window, cx: &mut Context<Self>) {
        if self.object_category == ToolbarCategory::Query
            && let Some(saved) = self.saved_query(&item, cx)
        {
            self.rename_saved_query(saved, window, cx);
            return;
        }
        let Some(cfg) = self.writable_connection(window, cx) else { return };
        let message =
            format!("Connection: {}\n\nQueries, views and programs that use the old name may stop working.", cfg.name);
        let run = object_change(&cfg.id, &database, format!("Renamed {}", item.name), cx);
        let field = DialogField::new("Name", item.name.clone());
        let renamed = cx.entity().downgrade();
        field_dialog(window, cx, "Rename", message, vec![field], "Rename", move |values, window, cx| {
            let sql = crate::features::objects::rename_object_sql(cfg.db_type, &item, &values[0])?;
            run(vec![crate::app::ObjectStatement::new(cfg.db_type, &item, sql)], window, cx);
            let key = ObjectKey { name: values[0].trim().to_string(), ..ObjectKey::of(&item) };
            let _ = renamed.update(cx, |ws, _| ws.selected_objects = vec![key]);
            Ok(())
        });
    }

    fn apply_structure_ddl(
        &mut self,
        s_app: &Entity<TableStructureState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let st = s_app.read(cx);
        let changes = st.changes.clone();
        let (schema, table) = (st.schema.clone(), st.table.clone());
        // A trigger that is replaced comes back, but the old one is gone all the same.
        let drops = stmts_drop(&changes.statements) + changes.replaced_triggers.len();
        let cid = st.connection_id.clone();
        let db = st.database.clone();
        let conn = self.connections.iter().find(|c| c.id == cid).cloned();
        if conn.as_ref().is_some_and(|c| c.read_only) {
            toast(window, cx, Status::Warning, "Connection is read-only", Some("DDL changes are blocked.".into()));
            return;
        }
        let is_prod = conn.as_ref().is_some_and(|c| c.is_production);
        let this = cx.entity().downgrade();
        let s_run = s_app.clone();
        let run = move |window: &mut Window, cx: &mut App| {
            let Ok(state) = cx.global::<crate::app::AppServices>().app_state() else { return };
            let rt = cx.global::<crate::tasks::DbRuntime>();
            let cid_r = cid.clone();
            let db_r = db.clone();
            let (schema_r, table_r, changes_r) = (schema.clone(), table.clone(), changes.clone());
            let fut = rt.run(CancellationToken::new(), move |_| {
                crate::app::apply_structure_changes(state, cid_r, db_r, schema_r, table_r, changes_r)
            });
            let s_c = s_run.clone();
            let this_c = this.clone();
            window
                .spawn(cx, async move |cx| {
                    if succeeded(fut.await, "The structure was not changed completely", cx).is_some() {
                        let _ = cx.update(|window, cx| {
                            toast(window, cx, Status::Success, "Structure updated", None);
                            let _ = this_c.update(cx, |ws, cx| ws.reload_structure_tab(&s_c, window, cx));
                        });
                    }
                })
                .detach();
        };
        if drops > 0 || self.safety_prefs.requires_confirmation(is_prod, true) {
            let summary = if drops > 0 {
                format!("Statements that drop a column, index, key, check or trigger: {drops}. This cannot be undone.")
            } else {
                "Apply pending DDL alterations to this table?".to_string()
            };
            confirm_destructive_sql(window, cx, "Confirm Schema Changes", summary, "Apply DDL", run);
        } else {
            run(window, cx);
        }
    }
}

/// The statements that a confirmation shows. A long list is cut, and says so.
fn statement_list(statements: &[String]) -> String {
    const SHOWN: usize = 12;
    let mut list = statements.iter().take(SHOWN).cloned().collect::<Vec<_>>().join("\n");
    if statements.len() > SHOWN {
        list.push_str(&format!("\n… and {} more, {} in all", statements.len() - SHOWN, statements.len()));
    }
    list
}

/// Runs statements that change database objects, reports `done` and reads the objects again, also after a
/// failure: on engines that commit each statement, those before the failed one took effect.
fn object_change(
    connection_id: &str,
    database: &str,
    done: String,
    cx: &Context<ThopteraWorkspace>,
) -> impl Fn(Vec<crate::app::ObjectStatement>, &mut Window, &mut App) + 'static {
    let (this, cid, database) = (cx.entity().downgrade(), connection_id.to_string(), database.to_string());
    move |statements, window, cx| {
        let Ok(state) = cx.global::<crate::app::AppServices>().app_state() else { return };
        let (cid_run, db_run) = (cid.clone(), database.clone());
        let task = cx
            .global::<crate::tasks::DbRuntime>()
            .run(CancellationToken::new(), move |_| crate::app::change_objects(state, cid_run, db_run, statements));
        let (this, cid, database, done) = (this.clone(), cid.clone(), database.clone(), done.clone());
        window
            .spawn(cx, async move |cx| {
                let changed = succeeded(task.await, "The change failed", cx).is_some();
                let _ = cx.update(|window, cx| {
                    if changed {
                        toast(window, cx, Status::Success, done, None);
                    }
                    let _ = this.update(cx, |ws, cx| ws.fetch_schemas_for_connection(cid, database, window, cx));
                });
            })
            .detach();
    }
}

impl Render for ThopteraWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        prism_ui::sync_window(window, cx);
        if self.main_window.is_none() {
            self.main_window = Some(window.window_handle());
        }
        let content_root = match self.active_surface {
            WorkspaceSurface::Workspace => self.render_database_workspace(window, cx),
            WorkspaceSurface::Connections => self.render_connection_center_surface(window, cx),
            WorkspaceSurface::Settings => self.render_settings_surface(cx),
            WorkspaceSurface::Plugins => self.render_plugins_view_panel(&self.plugins, window, cx),
        };

        div()
            .id("thoptera-workspace")
            .size_full()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|ws, _: &OpenCommandPalette, window, cx| {
                ws.open_command_palette_modal(window, cx);
            }))
            .on_action(cx.listener(|ws, _: &OpenQuickOpen, window, cx| {
                ws.open_quick_open_modal(window, cx);
            }))
            .on_action(cx.listener(|ws, _: &OpenConnectionCenter, _, cx| {
                ws.open_connections_surface(cx);
            }))
            .on_action(cx.listener(|ws, _: &NewConnection, _, cx| {
                let cfg = default_connection_config(DatabaseType::Postgres, "New Connection");
                ws.open_connection_editor_window(cfg, true, cx);
            }))
            .on_action(cx.listener(|ws, _: &NewQueryTab, window, cx| {
                ws.open_new_query_tab(None, window, cx);
            }))
            .on_action(cx.listener(|ws, _: &CloseTab, window, cx| {
                if ws.active_surface == WorkspaceSurface::Workspace && !ws.objects_tab_active {
                    let active = ws.active_tab;
                    ws.request_close_tab(active, window, cx);
                }
            }))
            .on_action(cx.listener(|ws, _: &NextTab, window, cx| {
                if ws.active_surface == WorkspaceSurface::Workspace && !ws.tabs.is_empty() {
                    if ws.objects_tab_active {
                        ws.objects_tab_active = false;
                        ws.active_tab = 0;
                    } else if ws.active_tab + 1 >= ws.tabs.len() {
                        ws.objects_tab_active = true;
                    } else {
                        ws.active_tab += 1;
                    }
                    ws.focus_document(window, cx);
                    ws.sync_assistant_context(cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|ws, _: &PrevTab, window, cx| {
                if ws.active_surface == WorkspaceSurface::Workspace && !ws.tabs.is_empty() {
                    if ws.objects_tab_active {
                        ws.objects_tab_active = false;
                        ws.active_tab = ws.tabs.len() - 1;
                    } else if ws.active_tab == 0 {
                        ws.objects_tab_active = true;
                    } else {
                        ws.active_tab -= 1;
                    }
                    ws.focus_document(window, cx);
                    ws.sync_assistant_context(cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|ws, _: &RunQuery, window, cx| {
                ws.run_active_query(false, window, cx);
            }))
            .on_action(cx.listener(|ws, _: &RunAllStatements, window, cx| {
                ws.run_active_query(true, window, cx);
            }))
            .on_action(cx.listener(|ws, _: &ExplainQuery, window, cx| {
                if let Some(DocumentTab::Query(q)) = ws.tabs.get(ws.active_tab).cloned() {
                    ws.explain_query_entity(q, window, cx);
                }
            }))
            .on_action(cx.listener(|ws, _: &FormatSql, window, cx| {
                if let Some(DocumentTab::Query(q)) = ws.tabs.get(ws.active_tab).cloned() {
                    q.update(cx, |st, cx| st.format_editor(window, cx));
                }
            }))
            .on_action(cx.listener(|ws, _: &CancelQuery, _, _| {
                if let Some(tab) = ws.tabs.get(ws.active_tab) {
                    ws.cancel_query(tab.entity_id());
                }
            }))
            .key_context(crate::commands::WORKSPACE_CONTEXT)
            .on_action(cx.listener(|ws, _: &DismissModal, _, cx| {
                ws.dismiss_modal_surface(cx);
            }))
            .on_action(cx.listener(|ws, _: &SaveOrApply, window, cx| match ws.tabs.get(ws.active_tab).cloned() {
                Some(DocumentTab::DataGrid(g)) => {
                    if g.read(cx).staged_count(cx) > 0 && !g.read(cx).read_only {
                        ws.apply_grid_edits(&g, window, cx);
                    }
                }
                Some(DocumentTab::Query(q)) => {
                    ws.save_query(q, window, cx);
                }
                _ => {}
            }))
            .on_action(cx.listener(|ws, _: &FocusNavigation, window, cx| {
                ws.sidebar_collapsed = false;
                ws.tree_cursor.read(cx).focus.clone().focus(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|ws, _: &ToggleSidebar, _, cx| {
                ws.sidebar_collapsed = !ws.sidebar_collapsed;
                ws.persist_session(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|ws, _: &ToggleSplitPane, _, cx| {
                ws.toggle_split_pane(cx);
            }))
            .on_action(cx.listener(|ws, _: &ToggleInspector, window, cx| {
                ws.toggle_right_dock(RightDockMode::Inspector, window, cx);
            }))
            .on_action(cx.listener(|ws, _: &ToggleAssistant, window, cx| {
                if ws.active_surface != WorkspaceSurface::Workspace && !ws.tabs.is_empty() {
                    ws.active_surface = WorkspaceSurface::Workspace;
                }
                ws.toggle_right_dock(RightDockMode::Assistant, window, cx);
            }))
            .on_action(cx.listener(|ws, _: &OpenSettings, _, cx| {
                ws.open_settings_surface(cx);
            }))
            .on_action(cx.listener(|ws, _: &RefreshExplorer, window, cx| {
                // What is in front: the rows of a table, or else the names in the tree.
                let front = ws.tabs.get(ws.active_tab).filter(|_| !ws.objects_tab_active);
                if let Some(DocumentTab::DataGrid(grid)) = front.cloned() {
                    if !ws.grid_navigation_blocked(&grid, window, cx) {
                        ws.reload_grid(&grid, window, cx);
                    }
                    return;
                }
                ws.refresh_connection(window, cx);
            }))
            .on_action(cx.listener(|ws, _: &OpenSchemaDiff, window, cx| {
                ws.open_schema_diff_tab(window, cx);
            }))
            .on_action(cx.listener(|ws, _: &OpenDataCompare, window, cx| {
                let db = ws.active_document_database(cx).unwrap_or_else(|| "main".into());
                ws.open_data_compare_tab(db, String::new(), String::new(), window, cx);
            }))
            .on_action(cx.listener(|ws, _: &OpenErDiagram, window, cx| {
                if let Some(db) = ws.active_document_database(cx) {
                    ws.open_er_diagram_tab(db, String::new(), window, cx);
                }
            }))
            .on_action(cx.listener(|ws, _: &OpenAdministration, window, cx| {
                ws.open_admin_tab(AdminTab::Sessions, window, cx);
            }))
            .on_action(cx.listener(|ws, _: &OpenMonitoring, window, cx| {
                ws.open_monitoring_tab(window, cx);
            }))
            .on_action(cx.listener(|ws, goto: &Goto, window, cx| ws.go_to_definition(goto, window, cx)))
            .on_action(cx.listener(|ws, _: &FindUsages, window, cx| ws.find_usages(window, cx)))
            .on_action(cx.listener(|ws, tool: &OpenTool, window, cx| ws.open_tool(tool.0, window, cx)))
            .on_action(cx.listener(|ws, _: &OpenTransfer, window, cx| {
                ws.open_transfer_tab(window, cx);
            }))
            .on_action(cx.listener(|ws, _: &OpenBackup, window, cx| {
                ws.open_backup_tab(window, cx);
            }))
            .on_action(cx.listener(|ws, _: &OpenAssistant, window, cx| {
                let _ = window;
                ws.open_assistant_surface(cx);
            }))
            .on_action(cx.listener(|ws, _: &OpenPlugins, window, cx| {
                ws.open_plugins_surface(window, cx);
            }))
            .on_action(|_: &OpenAbout, window, cx| open_about(window, cx))
            .on_action(cx.listener(|ws, _: &CheckForUpdates, window, cx| ws.check_for_updates(window, cx)))
            .child(content_root)
    }
}

impl ThopteraWorkspace {
    fn render_database_workspace(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let active_conn = self.active_document_connection(cx).cloned();
        let active_db = self.active_document_database(cx);
        let active_exp = self.active_explorer(cx);

        let explorer_cb = ExplorerCallbacks {
            on_open_connections: Rc::new({
                let this = this.clone();
                move |_, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_connections_surface(cx));
                }
            }),
            on_open_settings: Rc::new({
                let this = this.clone();
                move |_, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_settings_surface(cx));
                }
            }),
            on_refresh: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.refresh_connection(window, cx);
                    });
                }
            }),
            on_open_table: Rc::new({
                let this = this.clone();
                move |db, schema, table, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_table_tab(db, schema, table, window, cx));
                }
            }),
            on_open_non_relational: Rc::new({
                let this = this.clone();
                move |family, group, name, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_non_relational(family, &group, name, window, cx));
                }
            }),
            on_design_structure: Rc::new({
                let this = this.clone();
                move |db, schema, table, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_structure_tab(db, schema, table, window, cx));
                }
            }),
            on_view_ddl: Rc::new({
                let this = this.clone();
                move |db, schema, table, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_table_ddl_tab(db, schema, table, window, cx));
                }
            }),
            on_new_query_for_table: Rc::new({
                let this = this.clone();
                move |db, schema, table, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_query_on_table(db, schema, table, window, cx));
                }
            }),
            on_open_er_diagram: Rc::new({
                let this = this.clone();
                move |db, schema, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_er_diagram_tab(db, schema, window, cx));
                }
            }),
            on_open_schema_diff: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_schema_diff_tab(window, cx));
                }
            }),
            on_open_data_compare: Rc::new({
                let this = this.clone();
                move |db, schema, table, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_data_compare_tab(db, schema, table, window, cx));
                }
            }),
            on_drop_tables: Rc::new({
                let this = this.clone();
                move |dragged, place, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_transfer_of(&dragged, &place, window, cx));
                }
            }),
            on_open_sql: Rc::new({
                let this = this.clone();
                move |sql, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_new_query_tab(Some(sql), window, cx));
                }
            }),
            on_new_blank_query: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_new_query_tab(None, window, cx));
                }
            }),
            on_save_current_query: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        if let Some(DocumentTab::Query(q)) = ws.tabs.get(ws.active_tab).cloned() {
                            ws.save_query(q, window, cx);
                        }
                    });
                }
            }),
            on_select_connection: Rc::new({
                let this = this.clone();
                move |cid, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.select_connection(cid, window, cx));
                }
            }),
            on_select_database: Rc::new({
                let this = this.clone();
                move |database, _, cx| {
                    let _ = this.update(cx, |ws, cx| ws.choose_database(database, cx));
                }
            }),
            on_connect_connection: Rc::new({
                let this = this.clone();
                move |cfg, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.connect_and_open(cfg, window, cx));
                }
            }),
            on_edit_connection: Rc::new({
                let this = this.clone();
                move |cfg, _, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_connection_editor_window(cfg, false, cx));
                }
            }),
            on_select_category: Rc::new({
                let this = this.clone();
                move |db, cat, _, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.object_category = cat;
                        ws.show_objects(Some(db).filter(|db| !db.is_empty()), cx);
                    });
                }
            }),
            on_delete_objects: Rc::new({
                let this = this.clone();
                move |database, items, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.confirm_drop(database, items, window, cx));
                }
            }),
            on_empty_tables: Rc::new({
                let this = this.clone();
                move |database, items, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.confirm_empty(database, items, window, cx));
                }
            }),
            on_rename_object: Rc::new({
                let this = this.clone();
                move |database, item, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.ask_new_name(database, item, window, cx));
                }
            }),
            on_select_objects: Rc::new({
                let this = this.clone();
                move |keys, _, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.selected_objects = keys;
                        cx.notify();
                    });
                }
            }),
            on_toggle_active_only: Rc::new({
                let this = this.clone();
                move |_, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.nav_active_only = !ws.nav_active_only;
                        cx.notify();
                    });
                }
            }),
            on_toggle_favorites_only: Rc::new({
                let this = this.clone();
                move |_, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.nav_favorites_only = !ws.nav_favorites_only;
                        cx.notify();
                    });
                }
            }),
            on_refresh_library: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        if let Some(cid) = ws.active_document_connection_id(cx) {
                            ws.refresh_explorer_library(&cid, window, cx);
                        }
                    });
                }
            }),
            on_disconnect_connection: Rc::new({
                let this = this.clone();
                move |cid, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.request_close_connection(cid, false, window, cx));
                }
            }),
            on_reconnect_connection: Rc::new({
                let this = this.clone();
                move |cid, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.request_close_connection(cid, true, window, cx));
                }
            }),
            on_duplicate_connection: Rc::new({
                let this = this.clone();
                move |mut cfg, window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        cfg.id = format!("conn-{}", Uuid::new_v4());
                        cfg.name = format!("{} Copy", cfg.name);
                        ws.save_connection_cfg(cfg, window, cx);
                    });
                }
            }),
            on_delete_connection: Rc::new({
                let this = this.clone();
                move |cid, window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.delete_connection_id(cid, window, cx);
                    });
                }
            }),
            on_load_database: Rc::new({
                let this = this.clone();
                move |db, window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.fetch_schemas(db, window, cx);
                    });
                }
            }),
            on_load_schema: Rc::new({
                let this = this.clone();
                move |db, sc, window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.fetch_tables(db, sc, window, cx);
                    });
                }
            }),
        };

        let sidebar = render_explorer_sidebar(
            ExplorerSidebarProps {
                explorer: &active_exp,
                explorers: &self.explorers_by_conn,
                cursor: &self.tree_cursor,
                connections: &self.connections,
                groups: &self.groups,
                connected_ids: &self.connected_ids,
                favorites: &self.favorites,
                active_connection: active_conn.as_ref(),
                active_database: active_db.as_deref(),
                active_only: self.nav_active_only,
                favorites_only: self.nav_favorites_only,
                collapsed: self.sidebar_collapsed,
                width: self.sidebar_width,
            },
            explorer_cb,
            window,
            cx,
        );

        let toolbar = self.render_main_toolbar(window, cx);

        let tab_views: Vec<TabItemView> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, tab)| match tab {
                DocumentTab::Query(q) => {
                    let st = q.read(cx);
                    TabItemView {
                        id: format!("query-{ix}").into(),
                        title: st.title.clone().into(),
                        icon: TabIcon::Nav(NavIconKind::ObjQuery),
                        dirty: st.dirty,
                        active: ix == self.active_tab,
                        closable: true,
                    }
                }
                DocumentTab::DataGrid(g) => {
                    let st = g.read(cx);
                    TabItemView {
                        id: format!("grid-{ix}").into(),
                        title: self.object_title(&st.connection_id, &st.table, &st.database, &st.schema),
                        icon: TabIcon::Nav(NavIconKind::ObjTable),
                        dirty: st.staged_count(cx) > 0,
                        active: ix == self.active_tab,
                        closable: true,
                    }
                }
                DocumentTab::Structure(s) => {
                    let st = s.read(cx);
                    TabItemView {
                        id: format!("struct-{ix}").into(),
                        title: format!("Design: {}", st.table).into(),
                        icon: TabIcon::Nav(NavIconKind::ObjTable),
                        dirty: !st.pending_statements.is_empty(),
                        active: ix == self.active_tab,
                        closable: true,
                    }
                }
                DocumentTab::SchemaDiff(_) => TabItemView {
                    id: format!("sdiff-{ix}").into(),
                    title: "Structure Sync".into(),
                    icon: TabIcon::Nav(NavIconKind::Transfer),
                    dirty: false,
                    active: ix == self.active_tab,
                    closable: true,
                },
                DocumentTab::DataCompare(_) => TabItemView {
                    id: format!("dcmp-{ix}").into(),
                    title: "Data Sync".into(),
                    icon: TabIcon::Nav(NavIconKind::Transfer),
                    dirty: false,
                    active: ix == self.active_tab,
                    closable: true,
                },
                DocumentTab::ErDiagram(er) => TabItemView {
                    id: format!("er-{ix}").into(),
                    title: format!("ER · {}", er.read(cx).database).into(),
                    icon: TabIcon::Nav(NavIconKind::Model),
                    dirty: false,
                    active: ix == self.active_tab,
                    closable: true,
                },
                DocumentTab::Redis(rd) => TabItemView {
                    id: format!("redis-{ix}").into(),
                    title: format!("Redis db{}", rd.read(cx).selected_db).into(),
                    icon: TabIcon::Provider(DatabaseType::Redis),
                    dirty: false,
                    active: ix == self.active_tab,
                    closable: true,
                },
                DocumentTab::Document(doc) => TabItemView {
                    id: format!("doc-{ix}").into(),
                    title: format!("Docs · {}", doc.read(cx).database).into(),
                    icon: TabIcon::Provider(doc.read(cx).db_type),
                    dirty: false,
                    active: ix == self.active_tab,
                    closable: true,
                },
                DocumentTab::Vector(v) => TabItemView {
                    id: format!("vec-{ix}").into(),
                    title: format!("Vectors · {}", v.read(cx).database).into(),
                    icon: TabIcon::Nav(NavIconKind::VectorIndex),
                    dirty: false,
                    active: ix == self.active_tab,
                    closable: true,
                },
                DocumentTab::KvAdmin(_) => TabItemView {
                    id: format!("kv-{ix}").into(),
                    title: "KV Store".into(),
                    icon: TabIcon::Nav(NavIconKind::Schema),
                    dirty: false,
                    active: ix == self.active_tab,
                    closable: true,
                },
                DocumentTab::Messaging(_) => TabItemView {
                    id: format!("mq-{ix}").into(),
                    title: "Broker".into(),
                    icon: TabIcon::Nav(NavIconKind::Topic),
                    dirty: false,
                    active: ix == self.active_tab,
                    closable: true,
                },
                DocumentTab::Administration(a) => TabItemView {
                    id: format!("adm-{ix}").into(),
                    title: "Users & Roles".into(),
                    icon: TabIcon::Provider(a.read(cx).db_type),
                    dirty: false,
                    active: ix == self.active_tab,
                    closable: true,
                },
                DocumentTab::Monitoring(_) => TabItemView {
                    id: format!("mon-{ix}").into(),
                    title: "Monitor".into(),
                    icon: TabIcon::Nav(NavIconKind::Monitor),
                    dirty: false,
                    active: ix == self.active_tab,
                    closable: true,
                },
                DocumentTab::Transfer(_) => TabItemView {
                    id: format!("tr-{ix}").into(),
                    title: "Data Transfer".into(),
                    icon: TabIcon::Nav(NavIconKind::Transfer),
                    dirty: false,
                    active: ix == self.active_tab,
                    closable: true,
                },
                DocumentTab::Backup(_) => TabItemView {
                    id: format!("bk-{ix}").into(),
                    title: tr(self.locale, "backups").into(),
                    icon: TabIcon::Nav(NavIconKind::ObjBackup),
                    dirty: false,
                    active: ix == self.active_tab,
                    closable: true,
                },
                DocumentTab::Tool(tool) => TabItemView {
                    id: format!("tool-{ix}").into(),
                    title: tool.title.clone(),
                    icon: TabIcon::Nav(tool.kind.icon()),
                    dirty: false,
                    active: ix == self.active_tab,
                    closable: true,
                },
                DocumentTab::Assistant(_) => TabItemView {
                    id: format!("asst-{ix}").into(),
                    title: tr(self.locale, "assistant").into(),
                    icon: TabIcon::Nav(NavIconKind::Ai),
                    dirty: false,
                    active: ix == self.active_tab,
                    closable: true,
                },
            })
            .collect();

        let tab_strip = render_tab_strip(
            self.objects_tab_active,
            tab_views,
            {
                let this = this.clone();
                move |_, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.objects_tab_active = true;
                        ws.sync_assistant_context(cx);
                        cx.notify();
                    });
                }
            },
            {
                let this = this.clone();
                move |ix, window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.objects_tab_active = false;
                        ws.active_tab = ix;
                        ws.focus_document(window, cx);
                        // The press that chose the tab would take the keyboard to the workspace.
                        window.prevent_default();
                        ws.sync_assistant_context(cx);
                        cx.notify();
                    });
                }
            },
            {
                let this = this.clone();
                move |ix, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.request_close_tab(ix, window, cx));
                }
            },
            (self.right_dock != RightDockMode::Closed, self.sidebar_collapsed),
            window,
            cx,
        );

        let objects_filter_str = self.objects_filter_input.read(cx).value().to_string();
        let object_items = collect_category_objects(
            active_exp.read(cx),
            self.object_category,
            active_db.as_deref(),
            &objects_filter_str,
        );
        let selected_object =
            self.selected_objects.first().and_then(|key| key.find(&object_items)).map(|ix| object_items[ix].clone());

        let er_diagram_for_objects = if self.objects_tab_active && self.objects_view_mode == ObjectsViewMode::ErDiagram
        {
            self.er_diagram_tab(cx).map(|ix| self.render_document_tab(ix, window, cx))
        } else {
            None
        };

        let objects_body = if self.objects_tab_active {
            let db_for_er = active_db.clone().unwrap_or_else(|| "main".to_string());
            let obj_cb = ObjectsBrowserCallbacks {
                on_select_objects: Rc::new({
                    let this = this.clone();
                    move |keys, _, cx| {
                        let _ = this.update(cx, |ws, cx| {
                            ws.selected_objects = keys;
                            cx.notify();
                        });
                    }
                }),
                on_open_object: Rc::new({
                    let this = this.clone();
                    let active_db_o = active_db.clone().unwrap_or_else(|| "main".to_string());
                    move |it: ObjectDetailItem, window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.open_object(it, &active_db_o, window, cx));
                    }
                }),
                on_design_object: Rc::new({
                    let this = this.clone();
                    let active_db_d = active_db.clone().unwrap_or_else(|| "main".to_string());
                    move |it: ObjectDetailItem, window, cx| {
                        let _ = this.update(cx, |ws, cx| {
                            if matches!(ws.object_category, ToolbarCategory::Table | ToolbarCategory::View) {
                                ws.open_structure_tab(active_db_d.clone(), it.schema, it.name, window, cx);
                            } else {
                                ws.open_object(it, &active_db_d, window, cx);
                            }
                        });
                    }
                }),
                on_new_object: Rc::new({
                    let this = this.clone();
                    move |_, window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.open_new_query_tab(None, window, cx));
                    }
                }),
                on_delete_objects: Rc::new({
                    let this = this.clone();
                    let database = active_db.clone().unwrap_or_else(|| "main".to_string());
                    move |items, window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.confirm_drop(database.clone(), items, window, cx));
                    }
                }),
                on_rename_object: Rc::new({
                    let this = this.clone();
                    let database = active_db.clone().unwrap_or_else(|| "main".to_string());
                    move |item, window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.ask_new_name(database.clone(), item, window, cx));
                    }
                }),
                on_duplicate_table: Rc::new({
                    let this = this.clone();
                    let database = active_db.clone().unwrap_or_else(|| "main".to_string());
                    move |(it, with_data): (ObjectDetailItem, bool), window, cx| {
                        let _ =
                            this.update(cx, |ws, cx| ws.duplicate_table(it, database.clone(), with_data, window, cx));
                    }
                }),
                on_empty_tables: Rc::new({
                    let this = this.clone();
                    let database = active_db.clone().unwrap_or_else(|| "main".to_string());
                    move |items, window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.confirm_empty(database.clone(), items, window, cx));
                    }
                }),
                on_ask_ai: Rc::new({
                    let this = this.clone();
                    move |_, window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.toggle_right_dock(RightDockMode::Assistant, window, cx));
                    }
                }),
                on_import: Rc::new({
                    let this = this.clone();
                    move |_, window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.open_transfer_tab(window, cx));
                    }
                }),
                on_export: Rc::new({
                    let this = this.clone();
                    move |_, window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.open_transfer_tab(window, cx));
                    }
                }),
                on_refresh: Rc::new({
                    let this = this.clone();
                    move |_, window, cx| {
                        let _ = this.update(cx, |ws, cx| {
                            ws.refresh_connection(window, cx);
                        });
                    }
                }),
                on_set_view_mode: Rc::new({
                    let this = this.clone();
                    let db_for_er = db_for_er.clone();
                    move |mode, window, cx| {
                        let _ = this.update(cx, |ws, cx| {
                            ws.objects_view_mode = mode;
                            if mode == ObjectsViewMode::ErDiagram && ws.er_diagram_tab(cx).is_none() {
                                ws.open_er_diagram_tab(db_for_er.clone(), String::new(), window, cx);
                                ws.objects_tab_active = true;
                            }
                            cx.notify();
                        });
                    }
                }),
                on_open_connections: Rc::new({
                    let this = this.clone();
                    move |_, _, cx| {
                        let _ = this.update(cx, |ws, cx| {
                            if ws.connections.is_empty() {
                                let cfg = default_connection_config(DatabaseType::Postgres, "New Connection");
                                ws.open_connection_editor_window(cfg, true, cx);
                            } else {
                                ws.open_connections_window(cx);
                            }
                        });
                    }
                }),
            };
            Some(render_objects_browser(
                ObjectsBrowserProps {
                    connection: active_conn.as_ref(),
                    has_saved_connections: !self.connections.is_empty(),
                    connected: active_conn.as_ref().is_some_and(|c| self.connected_ids.contains(&c.id)),
                    active_database: active_db.as_deref(),
                    explorer: &active_exp,
                    cursor: &self.objects_cursor,
                    category: self.object_category,
                    view_mode: self.objects_view_mode,
                    selected: &self.selected_objects,
                    filter_input: &self.objects_filter_input,
                    er_diagram_body: er_diagram_for_objects,
                },
                obj_cb,
                window,
                cx,
            ))
        } else {
            None
        };

        let body: AnyElement = if let Some(obj_el) = objects_body {
            obj_el
        } else {
            let primary_body = self.render_document_tab(self.active_tab, window, cx);
            if let Some(split_ix) = self.split_tab.filter(|&i| i < self.tabs.len() && i != self.active_tab) {
                let secondary_body = self.render_document_tab(split_ix, window, cx);
                h_resizable("workspace-split")
                    .child(resizable_panel().child(div().size_full().min_w_0().child(primary_body)))
                    .child(resizable_panel().child(div().size_full().min_w_0().child(secondary_body)))
                    .into_any_element()
            } else {
                primary_body
            }
        };

        let active_grid = (!self.objects_tab_active)
            .then(|| match self.tabs.get(self.active_tab) {
                Some(DocumentTab::DataGrid(g)) => Some(g),
                _ => None,
            })
            .flatten();
        let query_inspected = (!self.objects_tab_active)
            .then(|| match self.tabs.get(self.active_tab) {
                Some(DocumentTab::Query(q)) => {
                    let qr = q.read(cx);
                    qr.inspected_cell.as_ref().map(|cell| (cell, &qr.details_search_input))
                }
                _ => None,
            })
            .flatten();
        let query_tab_active =
            !self.objects_tab_active && matches!(self.tabs.get(self.active_tab), Some(DocumentTab::Query(_)));

        let dark = cx.prism().is_dark();
        let c = *cx.prism().colors();
        let pal = NavicatPalette::for_theme(dark, &c);

        let right_dock_el: Option<AnyElement> = match self.right_dock {
            RightDockMode::Closed => None,
            mode @ (RightDockMode::Inspector | RightDockMode::Assistant) => {
                let body_el = if mode == RightDockMode::Assistant {
                    self.render_assistant_panel(&self.assistant, true, window, cx)
                } else {
                    let info_cb = InfoPaneCallbacks {
                        on_select_tab: Rc::new({
                            let this = this.clone();
                            move |tab, _, cx| {
                                let _ = this.update(cx, |ws, cx| {
                                    ws.info_pane_tab = tab;
                                    cx.notify();
                                });
                            }
                        }),
                        on_open_object: Rc::new({
                            let this = this.clone();
                            let db_o = active_db.clone().unwrap_or_else(|| "main".to_string());
                            move |it: ObjectDetailItem, window, cx| {
                                let _ = this.update(cx, |ws, cx| ws.open_object(it, &db_o, window, cx));
                            }
                        }),
                        on_design_object: Rc::new({
                            let this = this.clone();
                            let db_d = active_db.clone().unwrap_or_else(|| "main".to_string());
                            move |it: ObjectDetailItem, window, cx| {
                                let _ = this.update(cx, |ws, cx| {
                                    ws.open_structure_tab(db_d.clone(), it.schema, it.name, window, cx);
                                });
                            }
                        }),
                        on_insert_snippet: Rc::new({
                            let this = this.clone();
                            move |sql, window, cx| {
                                let _ = this.update(cx, |ws, cx| {
                                    if !ws.objects_tab_active
                                        && let Some(DocumentTab::Query(q)) = ws.tabs.get(ws.active_tab).cloned()
                                    {
                                        // At the cursor, and undoable like typed text.
                                        q.update(cx, |st, cx| st.insert_template(&sql, window, cx));
                                    } else if let Some(q) = ws.open_new_query_tab(Some(String::new()), window, cx) {
                                        q.update(cx, |st, cx| st.insert_template(&sql, window, cx));
                                    }
                                });
                            }
                        }),
                        on_add_snippet: Rc::new({
                            let this = this.clone();
                            move |window, cx| {
                                let _ = this.update(cx, |ws, cx| ws.add_snippet(window, cx));
                            }
                        }),
                        on_delete_snippet: Rc::new({
                            let this = this.clone();
                            move |snippet: Snippet, window, cx| {
                                let this = this.clone();
                                let summary = format!("{}\n\nThis cannot be undone.", snippet.name);
                                confirm_destructive_sql(
                                    window,
                                    cx,
                                    "Delete Snippet",
                                    summary,
                                    "Delete",
                                    move |_, cx| {
                                        let _ = this.update(cx, |ws, cx| {
                                            ws.snippets.retain(|s| *s != snippet);
                                            ws.share_snippets(cx);
                                            cx.notify();
                                        });
                                    },
                                );
                            }
                        }),
                        on_clear_history: Rc::new({
                            let this = this.clone();
                            move |window, cx| {
                                let _ = this.update(cx, |ws, cx| ws.clear_history(window, cx));
                            }
                        }),
                        on_open_sql: Rc::new({
                            let this = this.clone();
                            move |sql, window, cx| {
                                let _ = this.update(cx, |ws, cx| ws.open_new_query_tab(Some(sql), window, cx));
                            }
                        }),
                    };
                    render_info_pane(
                        InfoPaneProps {
                            active_tab: self.info_pane_tab,
                            connection: active_conn.as_ref(),
                            database: active_db.as_deref(),
                            selected_object: selected_object.as_ref(),
                            active_grid,
                            query_inspected,
                            query_tab_active,
                            snippets: &self.snippets,
                            explorer: &active_exp,
                        },
                        info_cb,
                        cx,
                    )
                };

                Some(
                    div()
                        .w(px(self.right_dock_width.clamp(260.0, 440.0)))
                        .flex_shrink_0()
                        .h_full()
                        .bg(pal.info_pane_bg.hsla())
                        .border_l_1()
                        .border_color(pal.separator.hsla())
                        .flex()
                        .flex_col()
                        .child(div().flex_1().min_h_0().flex().flex_col().child(body_el))
                        .into_any_element(),
                )
            }
        };

        let center_pane = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(pal.content_bg.hsla())
            .child(tab_strip)
            .child(div().flex_1().min_h_0().min_w_0().overflow_hidden().child(body));

        let status_summary: SharedString = if self.objects_tab_active {
            let count = object_items.len();
            if let Some(sel) = &selected_object {
                format!("{count} items · {} selected", sel.name).into()
            } else {
                format!("{count} item(s)").into()
            }
        } else {
            match self.tabs.get(self.active_tab) {
                Some(DocumentTab::DataGrid(g)) => {
                    let st = g.read(cx);
                    let row_len = st.table_state.read(cx).delegate().rows.len();
                    let refreshed =
                        st.refreshed_at.as_ref().map(|at| format!("   |   Last Refresh: {at}")).unwrap_or_default();
                    let (page, ms) = (st.page + 1, st.execution_ms);
                    let noun = if row_len == 1 { "record" } else { "records" };
                    format!("{row_len} {noun} in page {page}{refreshed}   |   {ms} ms").into()
                }
                Some(DocumentTab::Query(q)) => {
                    let st = q.read(cx);
                    if let Some(res) = st.results.get(st.active_result_ix) {
                        format!("{} rows · {} ms", res.rows.len(), res.execution_time_ms).into()
                    } else {
                        "Ready".into()
                    }
                }
                Some(DocumentTab::ErDiagram(er)) => er.read(cx).summary().into(),
                Some(DocumentTab::Redis(rd)) => {
                    let st = rd.read(cx);
                    format!("{} keys · db{}", st.keys.len(), st.selected_db).into()
                }
                _ => "Ready".into(),
            }
        };

        let in_tx = matches!(
            self.tabs.get(self.active_tab),
            Some(DocumentTab::Query(q)) if q.read(cx).txn_session_id.is_some()
        );
        let status_bar = render_status_strip(
            StatusStripProps {
                db_type: active_conn.as_ref().map(|c| c.db_type),
                connection_label: active_conn.as_ref().map(|c| c.name.clone().into()),
                environment: active_conn.as_ref().map(|c| ConnectionEnv::infer(c.is_production, &c.host, &c.name)),
                database: active_db.clone().map(Into::into),
                dialect: active_conn.as_ref().map(|c| dialect_badge_name(c.db_type).into()),
                read_only: active_conn.as_ref().is_some_and(|c| c.read_only),
                in_transaction: in_tx,
                summary_text: status_summary,
                metrics: String::new().into(),
                running_tasks: self.tracker.running_count(),
                update: self.updates.read(cx).label(),
            },
            {
                let this = this.clone();
                move |_, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_monitoring_tab(window, cx));
                }
            },
            {
                let this = this.clone();
                move |_, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.open_updates(window, cx));
                }
            },
            cx,
        );

        div()
            .id("thoptera-workspace-shell")
            .size_full()
            .flex()
            .flex_col()
            .bg(pal.content_bg.hsla())
            .child(toolbar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .child(sidebar)
                    .child(center_pane)
                    .when_some(right_dock_el, |d, dock| d.child(dock)),
            )
            .child(status_bar)
            .into_any_element()
    }

    fn render_main_toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let active_conn = self.active_document_connection(cx).cloned();
        let active_db = self.active_document_database(cx);

        let object_label: SharedString = match self.tabs.get(self.active_tab) {
            Some(DocumentTab::Query(q)) => q.read(cx).title.clone().into(),
            Some(DocumentTab::DataGrid(g)) => {
                let st = g.read(cx);
                if st.schema.is_empty() { st.table.clone() } else { format!("{}.{}", st.schema, st.table) }.into()
            }
            Some(DocumentTab::Structure(s)) => format!("Structure · {}", s.read(cx).table).into(),
            Some(DocumentTab::SchemaDiff(_)) => "Schema Compare".into(),
            Some(DocumentTab::DataCompare(_)) => "Data Compare".into(),
            Some(DocumentTab::ErDiagram(er)) => format!("ER Diagram · {}", er.read(cx).database).into(),
            Some(DocumentTab::Redis(rd)) => format!("db{}", rd.read(cx).selected_db).into(),
            Some(DocumentTab::Document(doc)) => format!("Collections · {}", doc.read(cx).database).into(),
            Some(DocumentTab::Vector(v)) => format!("Vectors · {}", v.read(cx).database).into(),
            Some(DocumentTab::KvAdmin(_)) => "KV Store".into(),
            Some(DocumentTab::Messaging(_)) => "Message Broker".into(),
            Some(DocumentTab::Administration(a)) => format!("Admin · {}", a.read(cx).database).into(),
            Some(DocumentTab::Monitoring(_)) => "Monitoring".into(),
            Some(DocumentTab::Transfer(_)) => tr(self.locale, "transfer").into(),
            Some(DocumentTab::Backup(_)) => tr(self.locale, "backups").into(),
            Some(DocumentTab::Assistant(_)) => tr(self.locale, "assistant").into(),
            Some(DocumentTab::Tool(tool)) => tool.title.clone(),
            None => String::new().into(),
        };

        let staged_count = match self.tabs.get(self.active_tab) {
            Some(DocumentTab::DataGrid(g)) => g.read(cx).staged_count(cx),
            Some(DocumentTab::Structure(s)) => s.read(cx).pending_statements.len(),
            _ => 0,
        };
        let in_tx = matches!(
            self.tabs.get(self.active_tab),
            Some(DocumentTab::Query(q)) if q.read(cx).txn_session_id.is_some()
        );

        render_workspace_toolbar(
            WorkspaceToolbarProps {
                menu_bar: self.menu_bar.clone().map(IntoElement::into_any_element),
                sidebar_collapsed: self.sidebar_collapsed,
                split_active: self.split_tab.is_some(),
                right_dock_open: self.right_dock != RightDockMode::Closed,
                assistant_open: self.right_dock == RightDockMode::Assistant,
                objects_tab_active: self.objects_tab_active,
                active_category: self.toolbar_category(),
                db_type: active_conn.as_ref().map(|c| c.db_type),
                connection_label: active_conn.as_ref().map(|c| c.name.clone().into()),
                environment: active_conn.as_ref().map(|c| ConnectionEnv::infer(c.is_production, &c.host, &c.name)),
                database: active_db.clone().map(Into::into),
                object_label,
                read_only: active_conn.as_ref().is_some_and(|c| c.read_only),
                staged_count,
                in_transaction: in_tx,
                running_tasks: self.tracker.running_count(),
            },
            WorkspaceToolbarCallbacks {
                on_toggle_sidebar: Rc::new({
                    let this = this.clone();
                    move |_, _, cx| {
                        let _ = this.update(cx, |ws, cx| {
                            ws.sidebar_collapsed = !ws.sidebar_collapsed;
                            ws.persist_session(cx);
                            cx.notify();
                        });
                    }
                }),
                on_open_connections: Rc::new({
                    let this = this.clone();
                    move |_, _, cx| {
                        let _ = this.update(cx, |ws, cx| ws.open_connections_surface(cx));
                    }
                }),
                on_new_connection_kind: Rc::new({
                    let this = this.clone();
                    move |db_type, _, cx| {
                        let _ = this.update(cx, |ws, cx| ws.open_new_connection_form(db_type, cx));
                    }
                }),
                on_new_query: Rc::new({
                    let this = this.clone();
                    move |window, cx| {
                        let _ = this.update(cx, |ws, cx| {
                            if let Some(conn) = ws.active_document_connection(cx).cloned()
                                && crate::features::explorer::ExplorerFamily::for_db_type(conn.db_type)
                                    != crate::features::explorer::ExplorerFamily::Relational
                            {
                                let db = ws
                                    .active_document_database(cx)
                                    .or_else(|| conn.database.clone())
                                    .unwrap_or_default();
                                ws.open_default_tab_for_connection(&conn, &db, window, cx);
                            } else {
                                ws.open_new_query_tab(None, window, cx);
                            }
                        });
                    }
                }),
                on_select_category: Rc::new({
                    let this = this.clone();
                    move |cat, window, cx| {
                        let _ = this.update(cx, |ws, cx| {
                            ws.active_surface = WorkspaceSurface::Workspace;
                            // The other categories open a tab and list no objects.
                            if !matches!(
                                cat,
                                ToolbarCategory::Transfer | ToolbarCategory::Monitor | ToolbarCategory::Model
                            ) {
                                ws.object_category = cat;
                            }
                            match cat {
                                ToolbarCategory::Transfer => ws.open_transfer_tab(window, cx),
                                ToolbarCategory::Monitor => ws.open_monitoring_tab(window, cx),
                                ToolbarCategory::Model => {
                                    if let Some(db) = ws.active_document_database(cx) {
                                        ws.open_er_diagram_tab(db, String::new(), window, cx);
                                    } else {
                                        ws.show_objects(None, cx);
                                    }
                                }
                                ToolbarCategory::User | ToolbarCategory::Backup if ws.active_is_connected(cx) => {
                                    ws.show_tool_tab(cat, window, cx)
                                }
                                _ => ws.show_objects(None, cx),
                            }
                            cx.notify();
                        });
                    }
                }),
                on_quick_open: Rc::new({
                    let this = this.clone();
                    move |_, window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.open_quick_open_modal(window, cx));
                    }
                }),
                on_refresh: Rc::new({
                    let this = this.clone();
                    move |_, window, cx| {
                        let _ = this.update(cx, |ws, cx| {
                            ws.refresh_connection(window, cx);
                        });
                    }
                }),
                on_command_palette: Rc::new({
                    let this = this.clone();
                    move |_, window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.open_command_palette_modal(window, cx));
                    }
                }),
                on_toggle_split: Rc::new({
                    let this = this.clone();
                    move |_, _, cx| {
                        let _ = this.update(cx, |ws, cx| ws.toggle_split_pane(cx));
                    }
                }),
                on_toggle_info_pane: Rc::new({
                    let this = this.clone();
                    move |window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.toggle_right_dock(RightDockMode::Inspector, window, cx));
                    }
                }),
                on_toggle_assistant_pane: Rc::new({
                    let this = this.clone();
                    move |window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.toggle_right_dock(RightDockMode::Assistant, window, cx));
                    }
                }),
                on_open_er_diagram: Rc::new({
                    let this = this.clone();
                    move |window, cx| {
                        let _ = this.update(cx, |ws, cx| {
                            if let Some(db) = ws.active_document_database(cx) {
                                ws.open_er_diagram_tab(db, String::new(), window, cx);
                            }
                        });
                    }
                }),
                on_open_schema_diff: Rc::new({
                    let this = this.clone();
                    move |window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.open_schema_diff_tab(window, cx));
                    }
                }),
                on_open_data_compare: Rc::new({
                    let this = this.clone();
                    move |window, cx| {
                        let _ = this.update(cx, |ws, cx| {
                            let db = ws.active_document_database(cx).unwrap_or_else(|| "main".into());
                            ws.open_data_compare_tab(db, String::new(), String::new(), window, cx);
                        });
                    }
                }),
                on_open_admin: Rc::new({
                    let this = this.clone();
                    move |window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.open_admin_tab(AdminTab::Sessions, window, cx));
                    }
                }),
                on_open_monitoring: Rc::new({
                    let this = this.clone();
                    move |window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.open_monitoring_tab(window, cx));
                    }
                }),
                on_open_transfer: Rc::new({
                    let this = this.clone();
                    move |window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.open_transfer_tab(window, cx));
                    }
                }),
                on_open_backup: Rc::new({
                    let this = this.clone();
                    move |window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.open_backup_tab(window, cx));
                    }
                }),
                on_open_plugins: Rc::new({
                    let this = this.clone();
                    move |window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.open_plugins_surface(window, cx));
                    }
                }),
                on_open_settings: Rc::new({
                    let this = this.clone();
                    move |_, cx| {
                        let _ = this.update(cx, |ws, cx| ws.open_settings_surface(cx));
                    }
                }),
            },
            window,
            cx,
        )
    }
}

/// Hands a finished task's result to the workspace, in the window that started the task or,
/// if that one was closed, in the main window.
///
/// Do not use `update_in` for this. It takes the window that last drew something from the
/// workspace. That may be a secondary window, and once that one closes the workspace has no
/// window until the next redraw: the result would be dropped without a word.
fn in_own_window<R>(
    this: &WeakEntity<ThopteraWorkspace>,
    cx: &mut AsyncWindowContext,
    apply: impl FnOnce(&mut ThopteraWorkspace, &mut Window, &mut Context<ThopteraWorkspace>) -> R,
) -> Option<R> {
    let ws = this.upgrade()?;
    let mut apply = Some(apply);
    let mut run = |window: &mut Window, cx: &mut App| {
        let apply = apply.take()?;
        Some(ws.update(cx, |ws, cx| apply(ws, window, cx)))
    };
    if let Ok(done) = cx.update(&mut run) {
        return done;
    }
    let main = ws.read_with(cx, |ws, _| ws.main_window)?;
    main.update(cx, |_, window, cx| run(window, cx)).ok().flatten()
}

/// Passes on what a database task returned, or tells the user why it failed.
fn succeeded<T>(res: Result<T, String>, failure: &'static str, cx: &mut AsyncWindowContext) -> Option<T> {
    match res {
        Ok(value) => Some(value),
        Err(error) => {
            let _ = cx.update(|window, cx| toast(window, cx, Status::Danger, failure, Some(error.into())));
            None
        }
    }
}

/// How many of the statements remove something. Dropping a default or `NOT NULL` does not count.
fn stmts_drop(statements: &[String]) -> usize {
    let removes = |sql: &&String| {
        let sql = sql.to_uppercase();
        let words: Vec<_> = sql.split_whitespace().collect();
        words.windows(2).any(|pair| pair[0] == "DROP" && !matches!(pair[1], "NOT" | "DEFAULT" | "DEFAULT;"))
    };
    statements.iter().filter(removes).count()
}

#[cfg(test)]
mod tests {
    use super::{FixtureKind, ThopteraWorkspace, in_own_window, stmts_drop};

    #[gpui_kit::test]
    fn a_result_arrives_after_a_secondary_window_closed(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext as _, Context, Entity, IntoElement, Render, Window, div};

        struct Secondary(Entity<ThopteraWorkspace>);
        impl Render for Secondary {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let _ = self.0.read(cx).connections.len();
                div()
            }
        }

        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let main = cx.add_empty_window();
        let ws = main.update(|window, cx| {
            let ws = cx.new(|cx| ThopteraWorkspace::with_fixture(FixtureKind::Objects, window, cx));
            ws.update(cx, |ws, _| ws.main_window = Some(window.window_handle()));
            ws
        });
        let secondary = main.add_window(|_, _| Secondary(ws.clone()));
        main.run_until_parked();

        // One task belongs to the main window, the other to the window that is about to close.
        let start = |ws: &Entity<ThopteraWorkspace>, window: &mut Window, cx: &mut gpui_kit::App| {
            ws.update(cx, |_, cx| {
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(10)).await;
                    in_own_window(&this, cx, |ws, _, _| ws.recents.push("arrived".into()));
                })
                .detach();
            });
        };
        main.update(|window, cx| {
            ws.update(cx, |ws, _| ws.recents.clear());
            start(&ws, window, cx);
        });
        secondary
            .update(main, |_, window, cx| {
                start(&ws, window, cx);
                window.remove_window();
            })
            .expect("close");
        main.executor().advance_clock(std::time::Duration::from_millis(20));
        main.run_until_parked();
        assert_eq!(main.update(|_, cx| ws.read(cx).recents.len()), 2);
    }

    #[gpui_kit::test]
    fn the_toolbar_marks_the_tab_in_front(cx: &mut gpui_kit::TestAppContext) {
        use crate::components::ToolbarCategory;
        use gpui_kit::AppContext as _;

        cx.update(|cx| prism_ui::init(Default::default(), cx));
        cx.add_empty_window().update(|window, cx| {
            let ws = cx.new(|cx| ThopteraWorkspace::with_fixture(FixtureKind::ErDiagram, window, cx));
            ws.update(cx, |ws, cx| {
                assert!(ws.toolbar_category() == ToolbarCategory::Model);
                ws.open_new_query_tab(None, window, cx);
                assert!(ws.toolbar_category() == ToolbarCategory::Table);
            });
        });
    }

    /// The notice is requested while the window is still being built.
    #[gpui_kit::test]
    fn opening_a_file_without_a_profile_shows_why(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext as _, component::WindowExt as _};

        cx.update(|cx| {
            prism_ui::init(Default::default(), cx);
            let mut services = crate::app::AppServices::fixture();
            services.is_fixture = false;
            services.startup_error = Some("the key is missing".into());
            cx.set_global(services);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let ws = cx.new(|cx| ThopteraWorkspace::open_sqlite_path("/nowhere.db".into(), None, window, cx));
            gpui_kit::component::Root::new(ws, window, cx)
        });
        cx.run_until_parked();
        assert!(cx.update(|window, cx| !window.notifications(cx).is_empty()));
    }

    #[gpui_kit::test]
    fn an_engine_chosen_from_the_menu_is_not_asked_for_again(cx: &mut gpui_kit::TestAppContext) {
        use dbx_types::models::connection::DatabaseType;
        use gpui_kit::AppContext as _;

        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let main = cx.add_empty_window();
        let ws = main.update(|window, cx| {
            let ws = cx.new(|cx| ThopteraWorkspace::with_fixture(FixtureKind::Objects, window, cx));
            ws.update(cx, |ws, _| ws.main_window = Some(window.window_handle()));
            ws
        });
        main.update(|_, cx| ws.update(cx, |ws, cx| ws.open_new_connection_form(DatabaseType::Mysql, cx)));
        main.run_until_parked();
        let form = main.update(|_, cx| {
            let editor = ws.read(cx).standalone_editor.clone().expect("editor");
            let editor = editor.read(cx);
            (editor.choosing_type, editor.db_type, editor.port_input.read(cx).value().to_string())
        });
        assert_eq!(form, (false, DatabaseType::Mysql, "3306".into()));
        let config = crate::app::default_connection_config(DatabaseType::Postgres, "New Connection");
        main.update(|_, cx| ws.update(cx, |ws, cx| ws.open_connection_editor_window(config, true, cx)));
        main.run_until_parked();
        assert!(main.update(|_, cx| ws.read(cx).standalone_editor.clone().expect("editor").read(cx).choosing_type));
    }

    #[gpui_kit::test]
    fn the_objects_tab_follows_the_active_connection_not_a_hidden_document(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::AppContext as _;

        cx.update(|cx| prism_ui::init(Default::default(), cx));
        cx.add_empty_window().update(|window, cx| {
            let ws = cx.new(|cx| ThopteraWorkspace::with_fixture(FixtureKind::DataGridInspector, window, cx));
            ws.update(cx, |ws, cx| {
                let document = ws.active_document_connection_id(cx).expect("a document of a connection");
                let other = ws.connections.iter().find(|c| c.id != document).expect("a second connection").id.clone();

                // What connecting another server does while a document stays open behind the Objects tab.
                ws.objects_tab_active = true;
                ws.active_connection_id = Some(other.clone());
                ws.active_database = Some("elsewhere".into());
                assert_eq!(ws.active_document_connection_id(cx).as_deref(), Some(other.as_str()));
                assert_eq!(ws.active_document_database(cx).as_deref(), Some("elsewhere"));

                // The document in front decides again, and the toolbar opens the objects of its connection.
                ws.objects_tab_active = false;
                assert_eq!(ws.active_document_connection_id(cx).as_deref(), Some(document.as_str()));
                ws.show_objects(None, cx);
                assert_eq!(ws.active_connection_id.as_deref(), Some(document.as_str()));

                // Selecting a connection in the tree is visible even with another connection's document in front.
                ws.objects_tab_active = false;
                ws.select_connection(other.clone(), window, cx);
                assert!(ws.objects_tab_active);
                assert_eq!(ws.active_document_connection_id(cx).as_deref(), Some(other.as_str()));
            });
        });
    }

    #[gpui_kit::test]
    fn the_user_button_returns_to_the_accounts_that_are_open(cx: &mut gpui_kit::TestAppContext) {
        use crate::components::ToolbarCategory;
        use gpui_kit::AppContext as _;

        cx.update(|cx| prism_ui::init(Default::default(), cx));
        cx.add_empty_window().update(|window, cx| {
            let ws = cx.new(|cx| ThopteraWorkspace::with_fixture(FixtureKind::Accounts, window, cx));
            ws.update(cx, |ws, cx| {
                ws.objects_tab_active = true;
                ws.show_tool_tab(ToolbarCategory::User, window, cx);
                assert_eq!((ws.objects_tab_active, ws.active_tab, ws.tabs.len()), (false, 0, 1));
            });
        });
    }

    /// Sends real key presses through a rendered window, as a user without a mouse would.
    #[gpui_kit::test]
    fn the_cell_menu_works_from_the_keyboard(cx: &mut gpui_kit::TestAppContext) {
        use super::DocumentTab;
        use crate::features::data_grid::ReferencedRow;
        use dbx_core::db::ForeignKeyInfo;
        use gpui_kit::{AppContext as _, Focusable as _};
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
        let opened: Rc<RefCell<Vec<ReferencedRow>>> = Rc::default();
        let reloads = Rc::new(RefCell::new(0));
        let grid = cx.update(|window, cx| {
            let Some(DocumentTab::DataGrid(grid)) = ws.read(cx).tabs.first().cloned() else { panic!("no grid") };
            grid.update(cx, |grid, cx| {
                grid.set_foreign_keys(vec![ForeignKeyInfo {
                    name: "fk_company".into(),
                    column: "company".into(),
                    ref_schema: None,
                    ref_table: "companies".into(),
                    ref_column: "name".into(),
                    on_update: None,
                    on_delete: None,
                }]);
                let (opened, reloads) = (opened.clone(), reloads.clone());
                grid.on_open_referenced_row = Some(Rc::new(move |row, _, _| opened.borrow_mut().push(row)));
                grid.on_reload_after_sort = Some(Rc::new(move |_, _| *reloads.borrow_mut() += 1));
                // The third column of data, next to the row numbers.
                grid.table_state.update(cx, |table, cx| {
                    table.set_selected_cell(0, 3, cx);
                    table.focus_handle(cx).focus(window, cx);
                });
            });
            grid
        });
        cx.run_until_parked();

        cx.simulate_keystrokes("shift-f10");
        assert!(cx.update(|_, cx| grid.read(cx).cell_menu.is_some()), "the menu is open");
        cx.simulate_keystrokes("down enter");
        assert_eq!(opened.borrow().len(), 1);
        assert_eq!(opened.borrow()[0].table, "companies");
        assert!(opened.borrow()[0].filter.starts_with("\"name\" = '"));
        assert!(cx.update(|_, cx| grid.read(cx).cell_menu.is_none()), "choosing closes the menu");

        // The keyboard is back in the table, so the menu opens again without a click.
        cx.simulate_keystrokes("shift-f10");
        assert!(cx.update(|_, cx| grid.read(cx).cell_menu.is_some()), "the menu opens a second time");
        cx.simulate_keystrokes("escape");
        assert!(cx.update(|_, cx| grid.read(cx).cell_menu.is_none()), "escape closes the menu");

        // From the end: hide, freeze, leave out, show only.
        cx.simulate_keystrokes("shift-f10 up up enter");
        assert_eq!(cx.update(|_, cx| grid.read(cx).table_state.read(cx).delegate().frozen_columns), 3);
        cx.simulate_keystrokes("shift-f10 up up up up enter");
        let filter = cx.update(|_, cx| grid.read(cx).where_clause.clone());
        assert!(filter.starts_with("\"company\" = '"), "{filter}");
        assert_eq!(*reloads.borrow(), 1);
        cx.simulate_keystrokes("shift-f10 up enter");
        cx.update(|_, cx| {
            let del = grid.read(cx).table_state.read(cx).delegate();
            assert!(del.hidden_columns.contains(&2));
            assert_eq!(del.frozen_columns, 2);
        });
    }

    /// Tables leave the tree for the text, the query builder and other databases.
    #[gpui_kit::test]
    fn tables_are_dragged_out_of_the_tree(cx: &mut gpui_kit::TestAppContext) {
        use super::DocumentTab;
        use crate::app::BuilderCatalog;
        use crate::features::query::builder_view::{QueryBuilderState, tests::drag};
        use dbx_types::models::connection::DatabaseType;
        use gpui_kit::{AppContext as _, Modifiers, VisualTestContext, px, size};
        use std::{cell::RefCell, rc::Rc};

        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let workspace = Rc::new(RefCell::new(None));
        let slot = workspace.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let ws = cx.new(|cx| ThopteraWorkspace::with_fixture(FixtureKind::SqlWorkspace, window, cx));
            *slot.borrow_mut() = Some(ws.clone());
            gpui_kit::component::Root::new(ws, window, cx)
        });
        cx.simulate_resize(size(px(1400.0), px(900.0)));
        let ws = workspace.borrow().clone().expect("workspace");
        let query = cx.update(|_, cx| {
            let Some(DocumentTab::Query(query)) = ws.read(cx).tabs.first().cloned() else { panic!("no query") };
            query
        });
        cx.update(|window, cx| {
            query.update(cx, |st, cx| st.editor.update(cx, |ed, cx| ed.set_value("", window, cx)));
        });
        cx.run_until_parked();
        let center = |cx: &mut VisualTestContext, name: &'static str| cx.debug_bounds(name).expect(name).center();

        // One object into the text.
        let (from, text) = (center(cx, "nav-table-customers"), center(cx, "query-text"));
        drag(cx, from, text);
        let written =
            |cx: &mut VisualTestContext| cx.update(|_, cx| query.read(cx).editor.read(cx).value().to_string());
        let one = written(cx);
        assert!(one.contains("customers") && !one.contains("public"), "{one}");

        // Several selected ones into the builder.
        cx.update(|window, cx| {
            query.update(cx, |st, cx| {
                let builder = cx.new(|cx| QueryBuilderState::new(DatabaseType::Postgres, "public".into(), window, cx));
                builder.update(cx, |st, cx| {
                    let (seq, schema) = st.begin_loading(cx);
                    let columns = ["invoices", "customers"].map(|name| (name.to_string(), Vec::new())).into();
                    let schemas = vec![schema.clone()];
                    st.loaded(
                        seq,
                        Ok(BuilderCatalog { schemas, schema, columns, keys: Default::default(), problems: Vec::new() }),
                        cx,
                    );
                });
                st.builder = Some(builder);
                st.builder_open = true;
                cx.notify();
            });
        });
        cx.run_until_parked();
        let (first, second) = (center(cx, "nav-table-invoices"), center(cx, "nav-table-customers"));
        cx.simulate_click(first, Modifiers::default());
        let toggle = cx.update(|_, cx| Modifiers::secondary_key(cx));
        cx.simulate_click(second, toggle);
        cx.run_until_parked();
        let canvas = center(cx, "qb-drop");
        drag(cx, second, canvas);
        let corner = canvas - cx.debug_bounds("qb-drop").expect("a canvas").origin;
        let mut names = cx.update(|_, cx| {
            let builder = query.read(cx).builder.clone().expect("a builder");
            let tables = &builder.read(cx).model.tables;
            assert_eq!(
                (px(tables[0].x), px(tables[0].y)),
                (corner.x, corner.y),
                "the first is put where it was dropped"
            );
            assert!(tables[1].x > tables[0].x, "the others are put beside it");
            tables.iter().map(|table| table.name.clone()).collect::<Vec<_>>()
        });
        names.sort();
        assert_eq!(names, ["customers", "invoices"]);

        // Where they already are, nothing happens.
        let tabs = |cx: &mut VisualTestContext| cx.update(|_, cx| ws.read(cx).tabs.len());
        let before = tabs(cx);
        let home = center(cx, "nav-place-public");
        drag(cx, second, home);
        assert_eq!(tabs(cx), before);

        // Another schema, then another server: a transfer is filled in, and not started.
        for (place, target) in
            [("nav-place-audit", ("fx-pg", "billing", "audit")), ("nav-place-fx-mysql", ("fx-mysql", "catalog", ""))]
        {
            let to = center(cx, place);
            drag(cx, second, to);
            cx.update(|_, cx| {
                let Some(DocumentTab::Transfer(tr)) = ws.read(cx).tabs.last() else { panic!("no transfer") };
                let tr = tr.read(cx);
                let (source, to) = (tr.endpoint(false, cx).expect("source"), tr.endpoint(true, cx).expect("target"));
                assert_eq!((source.database.as_str(), source.schema.as_str()), ("billing", "public"));
                assert_eq!((to.connection_id.as_str(), to.database.as_str(), to.schema.as_str()), target);
                assert_eq!(tr.tables(cx).len(), 2);
                assert!(!tr.running);
            });
        }

        // The list of objects is a source too, with one object or the selection.
        cx.update(|_, cx| ws.update(cx, |ws, cx| ws.show_objects(None, cx)));
        cx.run_until_parked();
        for (grabbed, count) in [("object-subscriptions", 1), ("object-invoices", 2)] {
            cx.update(|_, cx| ws.update(cx, |ws, cx| ws.show_objects(None, cx)));
            cx.run_until_parked();
            let (from, to) = (center(cx, grabbed), center(cx, "nav-place-audit"));
            drag(cx, from, to);
            cx.update(|_, cx| {
                let Some(DocumentTab::Transfer(tr)) = ws.read(cx).tabs.last() else { panic!("no transfer") };
                assert_eq!(tr.read(cx).tables(cx).len(), count, "{grabbed}");
            });
        }
    }

    #[test]
    fn only_removals_count_as_drops() {
        let drops = |sql: &str| stmts_drop(&[sql.to_string()]);
        assert_eq!(drops("ALTER TABLE t DROP COLUMN a;"), 1);
        assert_eq!(drops("drop index i;"), 1);
        assert_eq!(drops("ALTER TABLE t ALTER COLUMN a DROP NOT NULL;"), 0);
        assert_eq!(drops("CREATE INDEX i ON t (a);"), 0);
    }
}
