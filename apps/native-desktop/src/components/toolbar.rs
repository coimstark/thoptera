use std::rc::Rc;

use dbx_types::models::connection::DatabaseType;
use gpui_kit::base::Selectable;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::{
    AnyElement, ClickEvent, Div, ElementId, InteractiveElement as _, Interactivity, IntoElement, ParentElement as _,
    RenderOnce, SharedString, Stateful, StyleRefinement, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use prism_ui::materials::{Material, SurfaceRole};
use prism_ui::prelude::*;

use crate::components::{NavIcon, NavIconKind};
use crate::features::explorer::ExplorerFamily;
use crate::features::{UiFn, UiFn1};
use crate::theme::{ConnectionEnv, NavicatPalette};

pub type ClickCb = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolbarCategory {
    #[default]
    Table,
    View,
    Function,
    User,
    Query,
    Backup,
    Transfer,
    Model,
    Monitor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderCapabilities {
    pub connected: bool,
    pub supports_new_query: bool,
    pub new_query_label: &'static str,
    pub new_query_tooltip: &'static str,
    pub primary_label: &'static str,
    pub primary_tooltip: &'static str,
    pub supports_tables: bool,
    pub supports_views: bool,
    pub supports_functions: bool,
    pub supports_users: bool,
    pub supports_backup: bool,
    pub supports_transfer: bool,
    pub supports_model: bool,
    pub supports_monitor: bool,
    pub supports_schema_diff: bool,
    pub supports_data_compare: bool,
}

impl ProviderCapabilities {
    pub fn for_db(db_type: Option<DatabaseType>) -> Self {
        let Some(dt) = db_type else {
            return Self {
                connected: false,
                supports_new_query: false,
                new_query_label: "New Query",
                new_query_tooltip: "Connect to a database first",
                primary_label: "Table",
                primary_tooltip: "Connect to a database first",
                supports_tables: false,
                supports_views: false,
                supports_functions: false,
                supports_users: false,
                supports_backup: false,
                supports_transfer: false,
                supports_model: false,
                supports_monitor: false,
                supports_schema_diff: false,
                supports_data_compare: false,
            };
        };
        match ExplorerFamily::for_db_type(dt) {
            ExplorerFamily::Relational => {
                let embedded = matches!(dt, DatabaseType::Sqlite | DatabaseType::DuckDb);
                Self {
                    connected: true,
                    supports_new_query: true,
                    new_query_label: "New Query",
                    new_query_tooltip: if cfg!(target_os = "macos") {
                        "Open a new SQL query tab (⌘N)"
                    } else {
                        "Open a new SQL query tab (Ctrl+N)"
                    },
                    primary_label: "Table",
                    primary_tooltip: "Browse database tables",
                    supports_tables: true,
                    supports_views: true,
                    supports_functions: !embedded,
                    supports_users: !embedded,
                    supports_backup: true,
                    supports_transfer: true,
                    supports_model: true,
                    supports_monitor: true,
                    supports_schema_diff: true,
                    supports_data_compare: true,
                }
            }
            ExplorerFamily::Redis => Self {
                connected: true,
                supports_new_query: true,
                new_query_label: "Console",
                new_query_tooltip: "Open Redis Workbench & Command Console",
                primary_label: "Keys",
                primary_tooltip: "Browse Redis Keyspaces",
                supports_tables: true,
                supports_views: false,
                supports_functions: false,
                supports_users: true,
                supports_backup: false,
                supports_transfer: false,
                supports_model: false,
                supports_monitor: true,
                supports_schema_diff: false,
                supports_data_compare: false,
            },
            ExplorerFamily::Document => Self {
                connected: true,
                supports_new_query: true,
                new_query_label: "Console",
                new_query_tooltip: "Open Document Query Console",
                primary_label: "Collections",
                primary_tooltip: "Browse Collections / Indexes",
                supports_tables: true,
                supports_views: false,
                supports_functions: false,
                supports_users: true,
                supports_backup: false,
                supports_transfer: false,
                supports_model: false,
                supports_monitor: true,
                supports_schema_diff: false,
                supports_data_compare: false,
            },
            ExplorerFamily::Vector => Self {
                connected: true,
                supports_new_query: true,
                new_query_label: "Search",
                new_query_tooltip: "Open Vector Search Console",
                primary_label: "Indexes",
                primary_tooltip: "Browse Vector Collections",
                supports_tables: true,
                supports_views: false,
                supports_functions: false,
                supports_users: false,
                supports_backup: false,
                supports_transfer: false,
                supports_model: false,
                supports_monitor: true,
                supports_schema_diff: false,
                supports_data_compare: false,
            },
            ExplorerFamily::KvAdmin => Self {
                connected: true,
                supports_new_query: true,
                new_query_label: "Console",
                new_query_tooltip: "Open Key-Value Workbench",
                primary_label: "Prefixes",
                primary_tooltip: "Browse Key Prefixes",
                supports_tables: true,
                supports_views: false,
                supports_functions: false,
                supports_users: false,
                supports_backup: false,
                supports_transfer: false,
                supports_model: false,
                supports_monitor: true,
                supports_schema_diff: false,
                supports_data_compare: false,
            },
            ExplorerFamily::Messaging => Self {
                connected: true,
                supports_new_query: true,
                new_query_label: "Publish",
                new_query_tooltip: "Open Message Broker Workbench",
                primary_label: "Topics",
                primary_tooltip: "Browse Topics & Queues",
                supports_tables: true,
                supports_views: false,
                supports_functions: false,
                supports_users: false,
                supports_backup: false,
                supports_transfer: false,
                supports_model: false,
                supports_monitor: true,
                supports_schema_diff: false,
                supports_data_compare: false,
            },
        }
    }
}

pub struct WorkspaceToolbarProps {
    /// In-window menu bar, on platforms without a system one.
    pub menu_bar: Option<AnyElement>,
    pub sidebar_collapsed: bool,
    pub split_active: bool,
    pub right_dock_open: bool,
    pub assistant_open: bool,
    pub objects_tab_active: bool,
    pub active_category: ToolbarCategory,
    pub db_type: Option<DatabaseType>,
    pub connection_label: Option<SharedString>,
    pub environment: Option<ConnectionEnv>,
    pub database: Option<SharedString>,
    pub object_label: SharedString,
    pub read_only: bool,
    pub staged_count: usize,
    pub in_transaction: bool,
    pub running_tasks: usize,
}

pub struct WorkspaceToolbarCallbacks {
    pub on_toggle_sidebar: ClickCb,
    pub on_open_connections: ClickCb,
    pub on_new_connection_kind: UiFn1<DatabaseType>,
    pub on_new_query: UiFn,
    pub on_select_category: UiFn1<ToolbarCategory>,
    pub on_quick_open: ClickCb,
    pub on_refresh: ClickCb,
    pub on_command_palette: ClickCb,
    pub on_toggle_split: ClickCb,
    pub on_toggle_info_pane: UiFn,
    pub on_toggle_assistant_pane: UiFn,
    pub on_open_er_diagram: UiFn,
    pub on_open_schema_diff: UiFn,
    pub on_open_data_compare: UiFn,
    pub on_open_admin: UiFn,
    pub on_open_monitoring: UiFn,
    pub on_open_transfer: UiFn,
    pub on_open_backup: UiFn,
    pub on_open_plugins: UiFn,
    pub on_open_settings: UiFn,
}

#[derive(IntoElement)]
struct ToolbarMenuButton {
    base: Stateful<Div>,
    open: bool,
    icon: NavIconKind,
    label: &'static str,
    show_caret: bool,
    selected_bg: Rgba,
    hover_bg: Rgba,
    fg: Rgba,
    tip: &'static str,
}

impl ToolbarMenuButton {
    #[allow(clippy::too_many_arguments)]
    fn new(
        id: impl Into<ElementId>,
        icon: NavIconKind,
        label: &'static str,
        show_caret: bool,
        selected_bg: Rgba,
        hover_bg: Rgba,
        fg: Rgba,
        tip: &'static str,
    ) -> Self {
        Self { base: div().id(id.into()), open: false, icon, label, show_caret, selected_bg, hover_bg, fg, tip }
    }
}

impl Styled for ToolbarMenuButton {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for ToolbarMenuButton {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl Selectable for ToolbarMenuButton {
    fn selected(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl DropdownMenu for ToolbarMenuButton {}

impl RenderOnce for ToolbarMenuButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let tip = self.tip;
        let selected_bg = self.selected_bg;
        let hover_bg = self.hover_bg;
        self.base
            .cursor_pointer()
            .flex_shrink_0()
            .min_w(px(56.0))
            .h(px(48.0))
            .px(px(6.0))
            .rounded(px(6.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(3.0))
            .bg(if self.open { selected_bg } else { Rgba::TRANSPARENT }.hsla())
            .hover(move |s| s.bg(hover_bg.hsla()))
            .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip).build(w, cx))
            .child(NavIcon::new(self.icon).size(24.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(2.0))
                    .child(audited_text(
                        div().text_size(px(11.0)).line_height(px(13.0)).text_color(self.fg.hsla()),
                        self.label,
                    ))
                    .when(self.show_caret, |d| d.child(Icon::new(IconName::ChevronDown).size(9.5).color(self.fg))),
            )
    }
}

#[allow(clippy::too_many_arguments)]
fn toolbar_big_button(
    id: &'static str,
    icon: NavIconKind,
    label: &'static str,
    selected: bool,
    enabled: bool,
    tip: SharedString,
    pal: &NavicatPalette,
    c: &prism_ui::tokens::SemanticColors,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    use gpui_kit::base::Disableable as _;
    use gpui_kit::component::button::{Button as BaseButton, ButtonVariants as _};

    let label_color = if !enabled {
        c.text_secondary.with_alpha(0.65)
    } else if selected {
        c.text
    } else {
        c.text_secondary
    };

    BaseButton::new(id)
        .ghost()
        .disabled(!enabled)
        .accessibility_label(label)
        .when(enabled, |b| b.tooltip(tip))
        .flex_shrink_0()
        .min_w(px(54.0))
        .h(px(48.0))
        .px(px(6.0))
        .rounded(px(6.0))
        .bg(if selected && enabled { pal.toolbar_btn_selected } else { Rgba::TRANSPARENT }.hsla())
        .when(enabled, |b| b.cursor_pointer().on_click(move |_, w, cx| on_click(w, cx)))
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(3.0))
                .child(NavIcon::new(icon).size(24.0).dimmed(!enabled))
                .child(audited_text(
                    div()
                        .text_size(px(11.0))
                        .line_height(px(13.0))
                        .font_weight(if selected && enabled {
                            gpui_kit::FontWeight::SEMIBOLD
                        } else {
                            gpui_kit::FontWeight::NORMAL
                        })
                        .text_color(label_color.hsla()),
                    label,
                )),
        )
        .into_any_element()
}

pub fn render_workspace_toolbar(
    props: WorkspaceToolbarProps,
    cb: WorkspaceToolbarCallbacks,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let prism = cx.prism();
    let tokens = prism.tokens();
    let c = tokens.colors;
    let dark = prism.is_dark();
    let lang = prism.language();
    let pal = NavicatPalette::for_theme(dark, &c);
    let caps = ProviderCapabilities::for_db(props.db_type);
    let dialect_name = props
        .db_type
        .and_then(|dt| dbx_types::database_manifest::dialect_name(&dt).or(Some(dt.as_str())))
        .unwrap_or("No active connection");

    let on_sidebar = cb.on_toggle_sidebar.clone();
    let on_conns = cb.on_open_connections.clone();
    let on_new_kind = cb.on_new_connection_kind.clone();
    let on_new_q = cb.on_new_query.clone();
    let on_cat = cb.on_select_category.clone();
    let on_info = cb.on_toggle_info_pane.clone();
    let on_ai = cb.on_toggle_assistant_pane.clone();
    let on_set = cb.on_open_settings.clone();
    let on_quick_open = cb.on_quick_open.clone();
    let on_split = cb.on_toggle_split.clone();

    // Title text matching Navicat macOS centered title row
    let mut title_parts: Vec<String> = vec!["Thoptera".to_string()];
    if let Some(conn) = props.connection_label.as_ref() {
        let target = if let Some(db) = props.database.as_ref().filter(|s| !s.is_empty()) {
            format!("{conn} ({db})")
        } else {
            conn.to_string()
        };
        title_parts.push(target);
    }
    let window_title = title_parts.join(" — ");

    // Top 28px title row clears macOS traffic lights cleanly (12pt lights at y=8..20, x=12..64).
    let edge_inset = if cfg!(target_os = "macos") { 80.0 } else { 12.0 };
    let title_row = div()
        .w_full()
        .h(px(28.0))
        .px(px(12.0))
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .w(px(edge_inset))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(4.0))
                .when_some(props.environment.filter(|e| matches!(e, ConnectionEnv::Production)), |d, _| {
                    d.child(Badge::new("PROD").status(Status::Danger).plain())
                })
                .when(props.read_only, |d| d.child(Icon::new(IconName::Lock).size(11.0).tone(Tone::Accent))),
        )
        .child(div().flex_1().min_w_0().flex().justify_center().child(audited_text(
            div().text_size(px(12.5)).font_weight(gpui_kit::FontWeight::SEMIBOLD).text_color(c.text.hsla()).truncate(),
            window_title.clone(),
        )))
        .child(div().w(px(edge_inset)).flex_shrink_0());

    let draggable_title = match props.menu_bar {
        // The window manager already draws a title bar, so this row holds the menus
        // and the title goes where the system shows it.
        Some(menu_bar) => {
            window.set_window_title(&window_title);
            div()
                .w_full()
                .h(px(28.0))
                .px(px(6.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().flex_1().min_w_0().h_full().child(menu_bar))
                .when_some(props.environment.filter(|e| matches!(e, ConnectionEnv::Production)), |d, _| {
                    d.child(Badge::new("PROD").status(Status::Danger).plain())
                })
                .when(props.read_only, |d| d.child(Icon::new(IconName::Lock).size(11.0).tone(Tone::Accent)))
                .into_any_element()
        }
        None => drag_region("thoptera-titlebar-drag", title_row, window, cx).into_any_element(),
    };

    let btn_hover = pal.toolbar_btn_selected.with_alpha(0.65);
    let conn_menu_btn = ToolbarMenuButton::new(
        "tb-connection-menu",
        NavIconKind::Connection,
        "Connection",
        false,
        pal.toolbar_btn_selected,
        btn_hover,
        c.text_secondary,
        if cfg!(target_os = "macos") {
            "Create a new connection or manage saved connections (⌘T)"
        } else {
            "Create a new connection or manage saved connections (Ctrl+T)"
        },
    )
    .dropdown_menu(move |menu, _, _| {
        let on_conns = on_conns.clone();
        let k_pg = on_new_kind.clone();
        let k_my = on_new_kind.clone();
        let k_sl = on_new_kind.clone();
        let k_rd = on_new_kind.clone();
        let k_mg = on_new_kind.clone();
        let k_ms = on_new_kind.clone();
        let k_or = on_new_kind.clone();
        let k_tb = on_new_kind.clone();
        let k_ch = on_new_kind.clone();
        menu.item(PopupMenuItem::new("PostgreSQL…").on_click(move |_, w, cx| k_pg(DatabaseType::Postgres, w, cx)))
            .item(PopupMenuItem::new("MySQL…").on_click(move |_, w, cx| k_my(DatabaseType::Mysql, w, cx)))
            .item(PopupMenuItem::new("SQLite…").on_click(move |_, w, cx| k_sl(DatabaseType::Sqlite, w, cx)))
            .item(PopupMenuItem::new("Redis…").on_click(move |_, w, cx| k_rd(DatabaseType::Redis, w, cx)))
            .item(PopupMenuItem::new("MongoDB…").on_click(move |_, w, cx| k_mg(DatabaseType::MongoDb, w, cx)))
            .item(PopupMenuItem::new("SQL Server…").on_click(move |_, w, cx| k_ms(DatabaseType::SqlServer, w, cx)))
            .item(PopupMenuItem::new("Oracle…").on_click(move |_, w, cx| k_or(DatabaseType::Oracle, w, cx)))
            .item(PopupMenuItem::new("Tibero…").on_click(move |_, w, cx| k_tb(DatabaseType::Tibero, w, cx)))
            .item(PopupMenuItem::new("ClickHouse…").on_click(move |_, w, cx| k_ch(DatabaseType::ClickHouse, w, cx)))
            .separator()
            .item(
                PopupMenuItem::new(format!(
                    "Connection Manager (All {} Providers)…",
                    dbx_types::database_manifest::entries().len()
                ))
                .on_click(move |ev, w, cx| on_conns(ev, w, cx)),
            )
    });

    let others_menu_btn = ToolbarMenuButton::new(
        "tb-others-menu",
        NavIconKind::Others,
        "Others",
        true,
        pal.toolbar_btn_selected,
        btn_hover,
        c.text_secondary,
        "Database tools, workspace commands, plugins, and preferences",
    )
    .dropdown_menu(move |menu, _, _| {
        let er = cb.on_open_er_diagram.clone();
        let sd = cb.on_open_schema_diff.clone();
        let dc = cb.on_open_data_compare.clone();
        let adm = cb.on_open_admin.clone();
        let mon = cb.on_open_monitoring.clone();
        let trf = cb.on_open_transfer.clone();
        let bkp = cb.on_open_backup.clone();
        let plg = cb.on_open_plugins.clone();
        let cmd = cb.on_command_palette.clone();
        let qk = on_quick_open.clone();
        let sb = on_sidebar.clone();
        let sp = on_split.clone();
        let set = on_set.clone();
        menu.item(
            PopupMenuItem::new("Structure Synchronization")
                .disabled(!caps.supports_schema_diff)
                .on_click(move |_, w, cx| sd(w, cx)),
        )
        .item(
            PopupMenuItem::new("Data Synchronization")
                .disabled(!caps.supports_data_compare)
                .on_click(move |_, w, cx| dc(w, cx)),
        )
        .item(
            PopupMenuItem::new("Data Transfer…").disabled(!caps.supports_transfer).on_click(move |_, w, cx| trf(w, cx)),
        )
        .item(PopupMenuItem::new("ER Diagram").disabled(!caps.supports_model).on_click(move |_, w, cx| er(w, cx)))
        .separator()
        .item(
            PopupMenuItem::new("Users & Administration")
                .disabled(!caps.supports_users)
                .on_click(move |_, w, cx| adm(w, cx)),
        )
        .item(
            PopupMenuItem::new("Server Monitor").disabled(!caps.supports_monitor).on_click(move |_, w, cx| mon(w, cx)),
        )
        .item(
            PopupMenuItem::new("Backup & Restore").disabled(!caps.supports_backup).on_click(move |_, w, cx| bkp(w, cx)),
        )
        .separator()
        .item(
            PopupMenuItem::new(format!("Quick Open… ({})", crate::platform::shortcut_text("P")))
                .on_click(move |ev, w, cx| qk(ev, w, cx)),
        )
        .item(
            PopupMenuItem::new(format!("Command Palette… ({})", crate::platform::shortcut_text("K")))
                .on_click(move |ev, w, cx| cmd(ev, w, cx)),
        )
        .item(
            PopupMenuItem::new(if props.sidebar_collapsed {
                format!("Show Navigation Pane ({})", crate::platform::shortcut_text("B"))
            } else {
                format!("Hide Navigation Pane ({})", crate::platform::shortcut_text("B"))
            })
            .on_click(move |ev, w, cx| sb(ev, w, cx)),
        )
        .item(
            PopupMenuItem::new(format!("Toggle Split Pane ({})", crate::platform::shortcut_text("\\")))
                .on_click(move |ev, w, cx| sp(ev, w, cx)),
        )
        .separator()
        .item(PopupMenuItem::new("Plugins & Extensions…").on_click(move |_, w, cx| plg(w, cx)))
        .item(
            PopupMenuItem::new(format!("Preferences… ({})", crate::platform::shortcut_text(",")))
                .on_click(move |_, w, cx| set(w, cx)),
        )
    });

    let is_obj = props.objects_tab_active;
    let cat = props.active_category;
    let unsupported = |feat: &str| -> SharedString {
        if caps.connected {
            format!("{feat} is not supported by {dialect_name}").into()
        } else {
            "Connect to a database first".into()
        }
    };

    let left_actions = div()
        .flex()
        .items_center()
        .gap(px(2.0))
        .child(conn_menu_btn)
        .child(toolbar_big_button(
            "tb-new-query",
            NavIconKind::NewQuery,
            caps.new_query_label,
            false,
            caps.supports_new_query,
            if caps.supports_new_query { caps.new_query_tooltip.into() } else { unsupported("Query execution") },
            &pal,
            &c,
            move |w, cx| on_new_q(w, cx),
        ))
        .child(toolbar_big_button(
            "tb-cat-table",
            NavIconKind::Table,
            caps.primary_label,
            is_obj && cat == ToolbarCategory::Table,
            caps.supports_tables,
            if caps.supports_tables { caps.primary_tooltip.into() } else { unsupported("Objects") },
            &pal,
            &c,
            {
                let on_cat = on_cat.clone();
                move |w, cx| on_cat(ToolbarCategory::Table, w, cx)
            },
        ))
        .child(toolbar_big_button(
            "tb-cat-view",
            NavIconKind::View,
            "View",
            is_obj && cat == ToolbarCategory::View,
            caps.supports_views,
            if caps.supports_views { "Browse views".into() } else { unsupported("Views") },
            &pal,
            &c,
            {
                let on_cat = on_cat.clone();
                move |w, cx| on_cat(ToolbarCategory::View, w, cx)
            },
        ))
        .child(toolbar_big_button(
            "tb-cat-function",
            NavIconKind::Function,
            "Function",
            is_obj && cat == ToolbarCategory::Function,
            caps.supports_functions,
            if caps.supports_functions {
                "Browse stored functions & procedures".into()
            } else {
                unsupported("Stored functions")
            },
            &pal,
            &c,
            {
                let on_cat = on_cat.clone();
                move |w, cx| on_cat(ToolbarCategory::Function, w, cx)
            },
        ))
        .child(toolbar_big_button(
            "tb-cat-user",
            NavIconKind::User,
            "User",
            is_obj && cat == ToolbarCategory::User,
            caps.supports_users,
            if caps.supports_users {
                "Manage database users & roles".into()
            } else {
                unsupported("User administration")
            },
            &pal,
            &c,
            {
                let on_cat = on_cat.clone();
                move |w, cx| on_cat(ToolbarCategory::User, w, cx)
            },
        ))
        .child(others_menu_btn)
        .child(toolbar_big_button(
            "tb-cat-backup",
            NavIconKind::Backup,
            "Backup",
            is_obj && cat == ToolbarCategory::Backup,
            caps.supports_backup,
            if caps.supports_backup { "Database backup & restore".into() } else { unsupported("SQL backup & restore") },
            &pal,
            &c,
            {
                let on_cat = on_cat.clone();
                move |w, cx| on_cat(ToolbarCategory::Backup, w, cx)
            },
        ))
        .child(toolbar_big_button(
            "tb-cat-query",
            NavIconKind::Query,
            "Query",
            is_obj && cat == ToolbarCategory::Query,
            caps.connected,
            if caps.connected { "Browse saved queries".into() } else { "Connect to a database first".into() },
            &pal,
            &c,
            {
                let on_cat = on_cat.clone();
                move |w, cx| on_cat(ToolbarCategory::Query, w, cx)
            },
        ))
        .child(toolbar_big_button(
            "tb-cat-transfer",
            NavIconKind::Transfer,
            "Transfer",
            cat == ToolbarCategory::Transfer,
            caps.supports_transfer,
            if caps.supports_transfer {
                "Transfer schema & data across connections".into()
            } else {
                unsupported("Data transfer")
            },
            &pal,
            &c,
            {
                let on_cat = on_cat.clone();
                move |w, cx| on_cat(ToolbarCategory::Transfer, w, cx)
            },
        ))
        .child(toolbar_big_button(
            "tb-cat-model",
            NavIconKind::Model,
            "Model",
            cat == ToolbarCategory::Model,
            caps.supports_model,
            if caps.supports_model {
                "Open ER diagram & data model".into()
            } else {
                unsupported("ER diagram modeling")
            },
            &pal,
            &c,
            {
                let on_cat = on_cat.clone();
                move |w, cx| on_cat(ToolbarCategory::Model, w, cx)
            },
        ))
        .child(toolbar_big_button(
            "tb-cat-monitor",
            NavIconKind::Monitor,
            "Monitor",
            cat == ToolbarCategory::Monitor,
            caps.supports_monitor,
            if caps.supports_monitor { "Open server monitor".into() } else { unsupported("Server monitoring") },
            &pal,
            &c,
            {
                let on_cat = on_cat.clone();
                move |w, cx| on_cat(ToolbarCategory::Monitor, w, cx)
            },
        ));

    let info_active = props.right_dock_open && !props.assistant_open;
    let ai_active = props.right_dock_open && props.assistant_open;
    let view_group = div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(3.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(3.0))
                .child(
                    div()
                        .id("tb-view-info")
                        .cursor_pointer()
                        .size(px(28.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .tooltip(|w, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(format!(
                                "Toggle Information Pane ({})",
                                crate::platform::alt_mod_shortcut_text("I")
                            ))
                            .build(w, cx)
                        })
                        .bg(if info_active { pal.toolbar_btn_selected } else { Rgba::TRANSPARENT }.hsla())
                        .hover(move |s| s.bg(pal.toolbar_btn_selected.with_alpha(0.65).hsla()))
                        .on_click(move |_, w, cx| {
                            on_info(w, cx);
                        })
                        .child(NavIcon::new(NavIconKind::Info).size(19.0)),
                )
                .child(div().w(px(1.0)).h(px(16.0)).bg(pal.separator.hsla()))
                .child(
                    div()
                        .id("tb-view-ai")
                        .cursor_pointer()
                        .size(px(28.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .tooltip(|w, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(format!(
                                "Toggle AI Assistant ({})",
                                crate::platform::shortcut_text("J")
                            ))
                            .build(w, cx)
                        })
                        .bg(if ai_active { pal.toolbar_btn_selected } else { Rgba::TRANSPARENT }.hsla())
                        .hover(move |s| s.bg(pal.toolbar_btn_selected.with_alpha(0.65).hsla()))
                        .on_click(move |_, w, cx| {
                            on_ai(w, cx);
                        })
                        .child(NavIcon::new(NavIconKind::Ai).size(19.0)),
                ),
        )
        .child(audited_text(
            div().text_size(px(11.0)).line_height(px(13.0)).text_color(c.text_secondary.hsla()),
            "View",
        ));

    let action_row = div()
        .w_full()
        .h(px(56.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(div().flex_1().min_w_0().overflow_x_hidden().child(left_actions))
        .child(view_group);

    let mut bar = Surface::new("thoptera-navicat-main-toolbar", SurfaceRole::Toolbar)
        .radius(0.0)
        .outline(false)
        .w_full()
        .flex()
        .flex_shrink_0()
        .flex_col()
        .border_b_1()
        .border_color(pal.separator.hsla())
        .child(draggable_title)
        .child(action_row);

    bar = match lang {
        VisualLanguage::LiquidGlass | VisualLanguage::Professional => {
            bar.placement(prism_ui::materials::Placement::Anchored).material(Material::Vibrant).backing(pal.content_bg)
        }
        _ => bar.material(Material::Solid).bg(pal.toolbar_bg.hsla()),
    };

    bar.into_any_element()
}
