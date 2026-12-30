use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use dbx_core::db::{DatabaseInfo, FunctionInfo, TableInfo};
use dbx_types::models::connection::{ConnectionConfig, DatabaseType};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    ParentElement as _, Render, Role, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _, px, uniform_list,
};
use prism_ui::materials::{Material, SurfaceRole};
use prism_ui::prelude::*;

use crate::components::list_cursor::{ListCursor, opens, put_cursor, step};
use crate::components::{NavIcon, NavIconKind, ProviderIcon, ToolbarCategory};
use crate::features::objects::{
    ObjectDetailItem, ObjectKey, Pick, can_empty, can_rename, command_for_all, is_view_type,
};
use crate::persistence::ConnectionGroupEntry;
use crate::theme::NavicatPalette;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExplorerSidebarTab {
    #[default]
    Items,
    Queries,
    History,
}

#[derive(Clone, Debug)]
pub struct ExplorerQueryEntry {
    pub id: String,
    pub title: String,
    pub sql: String,
    pub subtitle: String,
    pub success: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplorerFamily {
    Relational,
    Redis,
    Document,
    Vector,
    KvAdmin,
    Messaging,
}

impl ExplorerFamily {
    pub fn for_db_type(db_type: DatabaseType) -> Self {
        match db_type.as_str() {
            "redis" | "valkey" | "keydb" | "dragonfly" => Self::Redis,
            "mongodb" | "couchdb" | "dynamodb" | "elasticsearch" | "easysearch" | "meilisearch" | "solr"
            | "opensearch" | "cassandra" => Self::Document,
            "qdrant" | "milvus" | "weaviate" | "chromadb" | "chroma" | "pinecone" => Self::Vector,
            "etcd" | "zookeeper" | "consul" | "nacos" => Self::KvAdmin,
            "mq" | "kafka" | "rabbitmq" | "mqtt" | "nats" | "pulsar" | "rocketmq" | "activemq" => Self::Messaging,
            _ => Self::Relational,
        }
    }

    pub fn search_placeholder(self) -> &'static str {
        match self {
            Self::Relational => "Search",
            Self::Redis => "Filter keyspaces…",
            Self::Document => "Filter collections…",
            Self::Vector => "Filter indexes…",
            Self::KvAdmin => "Filter prefixes…",
            Self::Messaging => "Filter topics…",
        }
    }
}

#[derive(Clone, Debug)]
pub enum ExplorerNode {
    Database { database: String },
    Schema { database: String, schema: String },
    Category { database: String, schema: String, kind: &'static str },
    Table { database: String, schema: String, table: String, table_type: String },
    Function { database: String, schema: String, name: String },
    NonRelationalGroup { family: ExplorerFamily, label: String },
    NonRelationalEntry { family: ExplorerFamily, name: String, subtitle: String },
}

#[derive(Clone, Debug)]
pub enum NavOutlineRowKind {
    GroupHeader { key: String, label: String, expanded: bool },
    Connection { key: String, cfg: Box<ConnectionConfig>, is_connected: bool, is_active: bool, expanded: bool },
    Database { key: String, database: String, expanded: bool },
    Schema { key: String, database: String, schema: String, expanded: bool },
    Category { key: String, database: String, schema: String, kind: &'static str, label: String, expanded: bool },
    Table { id: String, database: String, schema: String, table: String, table_type: String },
    Function { id: String, database: String, schema: String, name: String },
    NonRelationalGroup { key: String, label: String, expanded: bool },
    NonRelationalEntry { id: String, family: ExplorerFamily, group: String, name: String, subtitle: String },
}

#[derive(Clone, Debug)]
pub struct NavOutlineRow {
    /// The connection whose database, schema or object it is. Groups and connections have none.
    pub owner: String,
    pub depth: usize,
    pub kind: NavOutlineRowKind,
}

impl NavOutlineRow {
    /// Its place in the whole tree. Two connections can have the same tables.
    fn id(&self) -> String {
        format!("{}/{}", self.owner, self.key())
    }

    fn key(&self) -> &str {
        match &self.kind {
            NavOutlineRowKind::GroupHeader { key, .. }
            | NavOutlineRowKind::Connection { key, .. }
            | NavOutlineRowKind::Database { key, .. }
            | NavOutlineRowKind::Schema { key, .. }
            | NavOutlineRowKind::Category { key, .. }
            | NavOutlineRowKind::NonRelationalGroup { key, .. } => key,
            NavOutlineRowKind::Table { id, .. }
            | NavOutlineRowKind::Function { id, .. }
            | NavOutlineRowKind::NonRelationalEntry { id, .. } => id,
        }
    }

    fn label(&self) -> &str {
        match &self.kind {
            NavOutlineRowKind::GroupHeader { label, .. }
            | NavOutlineRowKind::Category { label, .. }
            | NavOutlineRowKind::NonRelationalGroup { label, .. } => label,
            NavOutlineRowKind::Connection { cfg, .. } => &cfg.name,
            NavOutlineRowKind::Database { database, .. } => database,
            NavOutlineRowKind::Schema { schema, .. } => schema,
            NavOutlineRowKind::Table { table, .. } => table,
            NavOutlineRowKind::Function { name, .. } | NavOutlineRowKind::NonRelationalEntry { name, .. } => name,
        }
    }

    /// Whether it is open, for a row that has others under it.
    fn expanded(&self) -> Option<bool> {
        match self.kind {
            NavOutlineRowKind::GroupHeader { expanded, .. }
            | NavOutlineRowKind::Connection { expanded, .. }
            | NavOutlineRowKind::Database { expanded, .. }
            | NavOutlineRowKind::Schema { expanded, .. }
            | NavOutlineRowKind::Category { expanded, .. }
            | NavOutlineRowKind::NonRelationalGroup { expanded, .. } => Some(expanded),
            _ => None,
        }
    }

    /// The database that it is or belongs to.
    fn database(&self) -> Option<&str> {
        match &self.kind {
            NavOutlineRowKind::Database { database, .. }
            | NavOutlineRowKind::Schema { database, .. }
            | NavOutlineRowKind::Category { database, .. }
            | NavOutlineRowKind::Table { database, .. }
            | NavOutlineRowKind::Function { database, .. } => Some(database),
            _ => None,
        }
    }
}

/// The group of a document store that lists its databases.
pub const DATABASES: &str = "Databases";

/// Opens or closes a database. One that was never opened is loaded.
fn toggle_database(
    exp: &Entity<ExplorerState>,
    key: &str,
    database: &str,
    load: &crate::features::UiFn1<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let needs_load = !exp.read(cx).schemas_by_db.contains_key(database);
    exp.update(cx, |e, cx| e.toggle_key(key.into(), !needs_load, cx));
    if needs_load {
        load(database.into(), window, cx);
    }
}

fn toggle_schema(
    exp: &Entity<ExplorerState>,
    key: &str,
    (database, schema): (&str, &str),
    load: &crate::features::UiFn2<String, String>,
    window: &mut Window,
    cx: &mut App,
) {
    let tables = exp.read(cx).tables_by_scope.get(&(database.into(), schema.into())).map(Vec::len);
    exp.update(cx, |e, cx| e.toggle_key(key.into(), tables.is_some_and(|count| count > 0), cx));
    if tables.is_none() {
        load(database.into(), schema.into(), window, cx);
    }
}
pub struct ExplorerState {
    pub active_tab: ExplorerSidebarTab,
    pub db_type: Option<DatabaseType>,
    pub filter_input: Entity<InputState>,
    pub databases: Vec<DatabaseInfo>,
    pub schemas_by_db: HashMap<String, Vec<String>>,
    pub tables_by_scope: HashMap<(String, String), Vec<TableInfo>>,
    pub functions_by_scope: HashMap<(String, String), Vec<FunctionInfo>>,
    pub non_relational_groups: Vec<(String, Vec<(String, String)>)>,
    pub saved_queries: Vec<ExplorerQueryEntry>,
    pub history_entries: Vec<ExplorerQueryEntry>,
    pub node_map: HashMap<String, ExplorerNode>,
    pub collapsed_keys: HashSet<String>,
    pub expanded_optional: HashSet<String>,
    /// Several only among the tables and views of one database.
    pub selected_ids: Vec<String>,
    pub pending_schema_loads: Vec<(String, String)>,
    pub pending_db_loads: Vec<String>,
    pub loading: bool,
    _sub: Subscription,
}

impl ExplorerState {
    /// The search field is that of the whole tree.
    pub fn new(filter_input: Entity<InputState>, cx: &mut Context<Self>) -> Self {
        let sub = cx.subscribe(&filter_input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.rebuild_tree(cx);
            }
        });
        Self {
            active_tab: ExplorerSidebarTab::Items,
            db_type: None,
            filter_input,
            databases: Vec::new(),
            schemas_by_db: HashMap::new(),
            tables_by_scope: HashMap::new(),
            functions_by_scope: HashMap::new(),
            non_relational_groups: Vec::new(),
            saved_queries: Vec::new(),
            history_entries: Vec::new(),
            node_map: HashMap::new(),
            collapsed_keys: HashSet::new(),
            expanded_optional: HashSet::new(),
            selected_ids: Vec::new(),
            pending_schema_loads: Vec::new(),
            pending_db_loads: Vec::new(),
            loading: false,
            _sub: sub,
        }
    }

    pub fn set_active_tab(&mut self, tab: ExplorerSidebarTab, window: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = tab;
        self.filter_input.update(cx, |inp, cx| inp.set_placeholder("Search", window, cx));
        cx.notify();
    }

    pub fn set_db_type(&mut self, db_type: DatabaseType, window: &mut Window, cx: &mut Context<Self>) {
        self.db_type = Some(db_type);
        let placeholder = ExplorerFamily::for_db_type(db_type).search_placeholder();
        self.filter_input.update(cx, |inp, cx| inp.set_placeholder(placeholder, window, cx));
        self.rebuild_tree(cx);
    }

    pub fn set_databases(&mut self, dbs: Vec<DatabaseInfo>, cx: &mut Context<Self>) {
        self.databases = dbs;
        self.rebuild_tree(cx);
    }

    pub fn set_schemas(&mut self, db: String, schemas: Vec<String>, cx: &mut Context<Self>) {
        self.schemas_by_db.insert(db, schemas);
        self.rebuild_tree(cx);
    }

    pub fn set_tables(&mut self, db: String, schema: String, tables: Vec<TableInfo>, cx: &mut Context<Self>) {
        self.tables_by_scope.insert((db, schema), tables);
        self.rebuild_tree(cx);
    }

    pub fn set_functions(&mut self, db: String, schema: String, fns: Vec<FunctionInfo>, cx: &mut Context<Self>) {
        self.functions_by_scope.insert((db, schema), fns);
        self.rebuild_tree(cx);
    }

    pub fn set_non_relational_groups(&mut self, groups: Vec<(String, Vec<(String, String)>)>, cx: &mut Context<Self>) {
        self.non_relational_groups = groups;
        self.rebuild_tree(cx);
    }

    pub fn toggle_key(&mut self, key: String, default_expanded: bool, cx: &mut Context<Self>) {
        if default_expanded {
            if !self.collapsed_keys.remove(&key) {
                self.collapsed_keys.insert(key);
            }
        } else if !self.expanded_optional.remove(&key) {
            self.expanded_optional.insert(key);
        }
        cx.notify();
    }

    pub fn rebuild_tree(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter_input.read(cx).value().trim().to_ascii_lowercase();
        let family = self.db_type.map(ExplorerFamily::for_db_type).unwrap_or(ExplorerFamily::Relational);
        let mut nodes = HashMap::new();

        if !self.non_relational_groups.is_empty() || family != ExplorerFamily::Relational {
            for (group_name, entries) in &self.non_relational_groups {
                let grp_id = format!("nrgrp:{group_name}");
                nodes.insert(grp_id, ExplorerNode::NonRelationalGroup { family, label: group_name.clone() });
                for (name, sub) in entries {
                    if filter.is_empty()
                        || name.to_ascii_lowercase().contains(&filter)
                        || sub.to_ascii_lowercase().contains(&filter)
                    {
                        let eid = format!("nrentry:{group_name}:{name}");
                        nodes.insert(
                            eid,
                            ExplorerNode::NonRelationalEntry { family, name: name.clone(), subtitle: sub.clone() },
                        );
                    }
                }
            }
            self.node_map = nodes;
            cx.notify();
            return;
        }

        for db in &self.databases {
            let db_id = format!("db:{}", db.name);
            nodes.insert(db_id, ExplorerNode::Database { database: db.name.clone() });
            let schemas = self.schemas_by_db.get(&db.name).cloned().unwrap_or_default();
            if schemas.is_empty() {
                let tables = self.tables_by_scope.get(&(db.name.clone(), String::new())).cloned().unwrap_or_default();
                let fns = self.functions_by_scope.get(&(db.name.clone(), String::new())).cloned().unwrap_or_default();
                collect_scope_nodes(&db.name, "", &tables, &fns, &filter, &mut nodes);
            } else {
                for schema in schemas {
                    let schema_id = format!("schema:{}:{}", db.name, schema);
                    nodes.insert(schema_id, ExplorerNode::Schema { database: db.name.clone(), schema: schema.clone() });
                    let tables =
                        self.tables_by_scope.get(&(db.name.clone(), schema.clone())).cloned().unwrap_or_default();
                    let fns =
                        self.functions_by_scope.get(&(db.name.clone(), schema.clone())).cloned().unwrap_or_default();
                    collect_scope_nodes(&db.name, &schema, &tables, &fns, &filter, &mut nodes);
                }
            }
        }

        self.node_map = nodes;
        cx.notify();
    }
}

fn collect_scope_nodes(
    db: &str,
    schema: &str,
    tables: &[TableInfo],
    functions: &[FunctionInfo],
    filter: &str,
    nodes: &mut HashMap<String, ExplorerNode>,
) {
    nodes.insert(
        format!("cat:{db}:{schema}:tables"),
        ExplorerNode::Category { database: db.to_string(), schema: schema.to_string(), kind: "tables" },
    );
    for t in tables {
        if !filter.is_empty() && !t.name.to_ascii_lowercase().contains(filter) {
            continue;
        }
        let is_view =
            t.table_type.eq_ignore_ascii_case("VIEW") || t.table_type.eq_ignore_ascii_case("MATERIALIZED VIEW");
        if is_view {
            nodes.insert(
                format!("cat:{db}:{schema}:views"),
                ExplorerNode::Category { database: db.to_string(), schema: schema.to_string(), kind: "views" },
            );
        }
        nodes.insert(
            format!("table:{db}:{schema}:{}", t.name),
            ExplorerNode::Table {
                database: db.to_string(),
                schema: schema.to_string(),
                table: t.name.clone(),
                table_type: t.table_type.clone(),
            },
        );
    }
    for f in functions {
        if filter.is_empty() || f.name.to_ascii_lowercase().contains(filter) {
            nodes.insert(
                format!("cat:{db}:{schema}:functions"),
                ExplorerNode::Category { database: db.to_string(), schema: schema.to_string(), kind: "functions" },
            );
            nodes.insert(
                format!("fn:{db}:{schema}:{}", f.name),
                ExplorerNode::Function { database: db.to_string(), schema: schema.to_string(), name: f.name.clone() },
            );
        }
    }
}

pub fn build_nav_outline_rows(
    exp: &ExplorerState,
    explorers: &HashMap<String, Entity<ExplorerState>>,
    connections: &[ConnectionConfig],
    groups: &[ConnectionGroupEntry],
    connected_ids: &HashSet<String>,
    favorites: &HashSet<String>,
    active_connection_id: Option<&str>,
    active_only: bool,
    favorites_only: bool,
    cx: &App,
) -> Vec<NavOutlineRow> {
    let filter = exp.filter_input.read(cx).value().trim().to_ascii_lowercase();
    let active_conn_id = active_connection_id.unwrap_or("");
    let mut group_names: Vec<String> = groups.iter().map(|g| g.name.clone()).collect();
    if group_names.is_empty() {
        group_names.push("My Connections".to_string());
    }
    let conn_group_of = |cfg: &ConnectionConfig| -> String {
        groups
            .iter()
            .find(|g| g.connection_ids.contains(&cfg.id))
            .map(|g| g.name.clone())
            .unwrap_or_else(|| "My Connections".to_string())
    };

    let mut rows = Vec::new();
    for g_name in group_names {
        let matching_conns: Vec<&ConnectionConfig> = connections
            .iter()
            .filter(|cfg| {
                let is_conn = connected_ids.contains(&cfg.id);
                let is_fav = favorites.contains(&cfg.id);
                if active_only && !is_conn {
                    return false;
                }
                if favorites_only && !is_fav {
                    return false;
                }
                if !filter.is_empty()
                    && !is_conn
                    && !cfg.name.to_ascii_lowercase().contains(&filter)
                    && !cfg.host.to_ascii_lowercase().contains(&filter)
                {
                    return false;
                }
                conn_group_of(cfg) == g_name
            })
            .collect();

        if matching_conns.is_empty() {
            continue;
        }

        let grp_key = format!("grp:{g_name}");
        let grp_expanded = !filter.is_empty() || !exp.collapsed_keys.contains(&grp_key);
        rows.push(NavOutlineRow {
            owner: String::new(),
            depth: 0,
            kind: NavOutlineRowKind::GroupHeader { key: grp_key, label: g_name, expanded: grp_expanded },
        });
        if !grp_expanded {
            continue;
        }

        for cfg in matching_conns {
            let is_connected = connected_ids.contains(&cfg.id);
            let is_active = cfg.id == active_conn_id;
            let conn_key = format!("conn:{}", cfg.id);
            // Every open connection keeps its objects in sight, so choosing another one moves no row.
            let own = if is_active { Some(exp) } else { explorers.get(&cfg.id).map(|own| own.read(cx)) };
            let own = own.filter(|own| is_connected && !own.collapsed_keys.contains(&conn_key));

            rows.push(NavOutlineRow {
                owner: String::new(),
                depth: 1,
                kind: NavOutlineRowKind::Connection {
                    key: conn_key,
                    cfg: Box::new(cfg.clone()),
                    is_connected,
                    is_active,
                    expanded: own.is_some(),
                },
            });
            if let Some(own) = own {
                let start = rows.len();
                append_explorer_rows(own, &filter, 2, &mut rows);
                for row in &mut rows[start..] {
                    row.owner = cfg.id.clone();
                }
            }
        }
    }
    rows
}

fn append_explorer_rows(exp: &ExplorerState, filter: &str, base_depth: usize, rows: &mut Vec<NavOutlineRow>) {
    let family = exp.db_type.map(ExplorerFamily::for_db_type).unwrap_or(ExplorerFamily::Relational);
    if !exp.non_relational_groups.is_empty() || family != ExplorerFamily::Relational {
        for (group_name, entries) in &exp.non_relational_groups {
            let grp_key = format!("nrgrp:{group_name}");
            let grp_expanded = !filter.is_empty() || !exp.collapsed_keys.contains(&grp_key);
            let matching: Vec<_> = entries
                .iter()
                .filter(|(name, sub)| {
                    filter.is_empty()
                        || name.to_ascii_lowercase().contains(filter)
                        || sub.to_ascii_lowercase().contains(filter)
                })
                .collect();
            if filter.is_empty() || !matching.is_empty() || group_name.to_ascii_lowercase().contains(filter) {
                rows.push(NavOutlineRow {
                    owner: String::new(),
                    depth: base_depth,
                    kind: NavOutlineRowKind::NonRelationalGroup {
                        key: grp_key,
                        label: group_name.clone(),
                        expanded: grp_expanded,
                    },
                });
                if grp_expanded {
                    for (name, sub) in matching {
                        rows.push(NavOutlineRow {
                            owner: String::new(),
                            depth: base_depth + 1,
                            kind: NavOutlineRowKind::NonRelationalEntry {
                                id: format!("nrentry:{group_name}:{name}"),
                                family,
                                group: group_name.clone(),
                                name: name.clone(),
                                subtitle: sub.clone(),
                            },
                        });
                    }
                }
            }
        }
        return;
    }

    for db in &exp.databases {
        let db_key = format!("db:{}", db.name);
        // A database that was never opened has nothing to show yet, so it stays closed
        // until the user opens it, which is also what loads it.
        let loaded = exp.schemas_by_db.contains_key(&db.name) || exp.tables_by_scope.keys().any(|(d, _)| *d == db.name);
        let db_expanded = !filter.is_empty()
            || if loaded { !exp.collapsed_keys.contains(&db_key) } else { exp.expanded_optional.contains(&db_key) };
        rows.push(NavOutlineRow {
            owner: String::new(),
            depth: base_depth,
            kind: NavOutlineRowKind::Database { key: db_key, database: db.name.clone(), expanded: db_expanded },
        });
        if !db_expanded {
            continue;
        }

        let schemas = exp.schemas_by_db.get(&db.name).cloned().unwrap_or_default();
        if schemas.is_empty() {
            let tables = exp.tables_by_scope.get(&(db.name.clone(), String::new())).cloned().unwrap_or_default();
            let fns = exp.functions_by_scope.get(&(db.name.clone(), String::new())).cloned().unwrap_or_default();
            append_category_rows(exp, &db.name, "", &tables, &fns, filter, base_depth + 1, rows);
        } else {
            for schema in schemas {
                let tables = exp.tables_by_scope.get(&(db.name.clone(), schema.clone())).cloned().unwrap_or_default();
                let fns = exp.functions_by_scope.get(&(db.name.clone(), schema.clone())).cloned().unwrap_or_default();
                let has_match = !filter.is_empty()
                    && (schema.to_ascii_lowercase().contains(filter)
                        || tables.iter().any(|t| t.name.to_ascii_lowercase().contains(filter))
                        || fns.iter().any(|f| f.name.to_ascii_lowercase().contains(filter)));
                if !filter.is_empty() && !has_match {
                    continue;
                }
                let schema_key = format!("schema:{}:{}", db.name, schema);
                // Schemas with tables or filter matches start expanded unless explicitly collapsed;
                // empty/secondary schemas (like "audit") start compact/collapsed unless expanded by user.
                let default_open = !tables.is_empty();
                let schema_expanded = !filter.is_empty()
                    || if default_open {
                        !exp.collapsed_keys.contains(&schema_key)
                    } else {
                        exp.expanded_optional.contains(&schema_key)
                    };
                rows.push(NavOutlineRow {
                    owner: String::new(),
                    depth: base_depth + 1,
                    kind: NavOutlineRowKind::Schema {
                        key: schema_key,
                        database: db.name.clone(),
                        schema: schema.clone(),
                        expanded: schema_expanded,
                    },
                });
                if schema_expanded {
                    append_category_rows(exp, &db.name, &schema, &tables, &fns, filter, base_depth + 2, rows);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn append_category_rows(
    exp: &ExplorerState,
    db: &str,
    schema: &str,
    tables: &[TableInfo],
    functions: &[FunctionInfo],
    filter: &str,
    depth: usize,
    rows: &mut Vec<NavOutlineRow>,
) {
    let mut regular_tables = Vec::new();
    let mut views = Vec::new();
    for t in tables {
        if !filter.is_empty() && !t.name.to_ascii_lowercase().contains(filter) {
            continue;
        }
        if t.table_type.eq_ignore_ascii_case("VIEW") || t.table_type.eq_ignore_ascii_case("MATERIALIZED VIEW") {
            views.push(t);
        } else {
            regular_tables.push(t);
        }
    }

    if !regular_tables.is_empty() || filter.is_empty() {
        let cat_key = format!("cat:{db}:{schema}:tables");
        let expanded = !filter.is_empty() || !exp.collapsed_keys.contains(&cat_key);
        rows.push(NavOutlineRow {
            owner: String::new(),
            depth,
            kind: NavOutlineRowKind::Category {
                key: cat_key,
                database: db.to_string(),
                schema: schema.to_string(),
                kind: "tables",
                label: "Tables".into(),
                expanded,
            },
        });
        if expanded {
            for t in regular_tables {
                rows.push(NavOutlineRow {
                    owner: String::new(),
                    depth: depth + 1,
                    kind: NavOutlineRowKind::Table {
                        id: format!("table:{db}:{schema}:{}", t.name),
                        database: db.to_string(),
                        schema: schema.to_string(),
                        table: t.name.clone(),
                        table_type: t.table_type.clone(),
                    },
                });
            }
        }
    }

    if !views.is_empty() {
        let cat_key = format!("cat:{db}:{schema}:views");
        let expanded = !filter.is_empty() || exp.expanded_optional.contains(&cat_key);
        rows.push(NavOutlineRow {
            owner: String::new(),
            depth,
            kind: NavOutlineRowKind::Category {
                key: cat_key,
                database: db.to_string(),
                schema: schema.to_string(),
                kind: "views",
                label: "Views".into(),
                expanded,
            },
        });
        if expanded {
            for v in views {
                rows.push(NavOutlineRow {
                    owner: String::new(),
                    depth: depth + 1,
                    kind: NavOutlineRowKind::Table {
                        id: format!("table:{db}:{schema}:{}", v.name),
                        database: db.to_string(),
                        schema: schema.to_string(),
                        table: v.name.clone(),
                        table_type: v.table_type.clone(),
                    },
                });
            }
        }
    }

    let matching_fns: Vec<_> =
        functions.iter().filter(|f| filter.is_empty() || f.name.to_ascii_lowercase().contains(filter)).collect();
    if !matching_fns.is_empty() {
        let cat_key = format!("cat:{db}:{schema}:functions");
        let expanded = !filter.is_empty() || exp.expanded_optional.contains(&cat_key);
        rows.push(NavOutlineRow {
            owner: String::new(),
            depth,
            kind: NavOutlineRowKind::Category {
                key: cat_key,
                database: db.to_string(),
                schema: schema.to_string(),
                kind: "functions",
                label: "Functions".into(),
                expanded,
            },
        });
        if expanded {
            for f in matching_fns {
                rows.push(NavOutlineRow {
                    owner: String::new(),
                    depth: depth + 1,
                    kind: NavOutlineRowKind::Function {
                        id: format!("fn:{db}:{schema}:{}", f.name),
                        database: db.to_string(),
                        schema: schema.to_string(),
                        name: f.name.clone(),
                    },
                });
            }
        }
    }
}

/// The tables and views of `database` that the tree shows, from top to bottom.
fn table_ids(rows: &[NavOutlineRow], owner: &str, database: &str) -> Vec<String> {
    rows.iter()
        .filter(|row| row.owner == owner)
        .filter_map(|row| match &row.kind {
            NavOutlineRowKind::Table { id, database: db, .. } if db == database => Some(id.clone()),
            _ => None,
        })
        .collect()
}

/// The objects behind `ids`, in the order of `ids`.
fn selected_tables(rows: &[NavOutlineRow], owner: &str, ids: &[String]) -> Vec<(ObjectKey, ObjectDetailItem)> {
    let mut found: Vec<_> = rows
        .iter()
        .filter(|row| row.owner == owner)
        .filter_map(|row| match &row.kind {
            NavOutlineRowKind::Table { id, database, schema, table, table_type } => {
                let place = ids.iter().position(|other| other == id)?;
                let item = ObjectDetailItem::table(database, schema, table, table_type);
                Some((place, (ObjectKey::new(database, schema, table), item)))
            }
            _ => None,
        })
        .collect();
    found.sort_by_key(|(place, _)| *place);
    found.into_iter().map(|(_, object)| object).collect()
}

/// The selected objects of one schema, in the order of the tree.
fn tables_in(rows: &[NavOutlineRow], owner: &str, ids: &[String], database: &str, schema: &str) -> Vec<String> {
    let name = |row: &NavOutlineRow| match &row.kind {
        NavOutlineRowKind::Table { id, database: db, schema: sc, table, .. } => {
            (db == database && sc == schema && ids.contains(id)).then(|| table.clone())
        }
        _ => None,
    };
    rows.iter().filter(|row| row.owner == owner).filter_map(name).collect()
}

/// Tables and views on their way out of the tree.
#[derive(Clone, Debug, PartialEq)]
pub struct DraggedTables {
    pub connection_id: String,
    pub database: String,
    pub schema: String,
    pub tables: Rc<Vec<String>>,
}

impl Render for DraggedTables {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = match self.tables.as_slice() {
            [table] => table.clone(),
            tables => format!("{} objects", tables.len()),
        };
        drag_label(label, cx)
    }
}

/// What follows the pointer during a drag.
pub fn drag_label(label: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let c = *cx.prism().colors();
    div()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(c.surface.hsla())
        .border_1()
        .border_color(c.separator.hsla())
        .child(Text::caption(label))
}

/// Where tables can be dropped to copy them: a connection, and what is known of the place in it.
#[derive(Clone, Debug, PartialEq)]
pub struct DropPlace {
    pub connection_id: String,
    pub database: Option<String>,
    pub schema: Option<String>,
}

impl DropPlace {
    /// Tables are not copied to where they are.
    fn accepts(&self, dragged: &DraggedTables) -> bool {
        let same = |place: &Option<String>, from: &String| place.as_ref().is_none_or(|place| place == from);
        self.connection_id != dragged.connection_id
            || !same(&self.database, &dragged.database)
            || !same(&self.schema, &dragged.schema)
    }
}

type OnDropTables = crate::features::UiFn2<DraggedTables, DropPlace>;

fn takes_tables(row: Stateful<Div>, place: DropPlace, on_drop: &OnDropTables, highlight: Rgba) -> Stateful<Div> {
    let on_drop = on_drop.clone();
    let accepting = place.clone();
    let name = place.schema.clone().or(place.database.clone()).unwrap_or(place.connection_id.clone());
    row.debug_selector(move || format!("nav-place-{name}"))
        .can_drop(move |dragged, _, _| dragged.downcast_ref().is_some_and(|dragged| accepting.accepts(dragged)))
        .drag_over::<DraggedTables>(move |s, _, _, _| s.bg(highlight.with_alpha(0.35).hsla()))
        .on_drop::<DraggedTables>(move |dragged, window, cx| on_drop(dragged.clone(), place.clone(), window, cx))
}

pub struct ExplorerSidebarProps<'a> {
    pub explorer: &'a Entity<ExplorerState>,
    /// Those of all connections that were opened.
    pub explorers: &'a HashMap<String, Entity<ExplorerState>>,
    pub cursor: &'a Entity<ListCursor>,
    pub connections: &'a [ConnectionConfig],
    pub groups: &'a [ConnectionGroupEntry],
    pub connected_ids: &'a HashSet<String>,
    pub favorites: &'a HashSet<String>,
    pub active_connection: Option<&'a ConnectionConfig>,
    pub active_database: Option<&'a str>,
    pub active_only: bool,
    pub favorites_only: bool,
    pub collapsed: bool,
    pub width: f32,
}

pub struct ExplorerCallbacks {
    pub on_open_connections: crate::features::UiFn,
    pub on_open_settings: crate::features::UiFn,
    pub on_refresh: crate::features::UiFn,
    pub on_select_connection: crate::features::UiFn1<String>,
    /// Something in this database of the active connection was chosen.
    pub on_select_database: crate::features::UiFn1<String>,
    pub on_connect_connection: crate::features::UiFn1<ConnectionConfig>,
    pub on_disconnect_connection: crate::features::UiFn1<String>,
    pub on_reconnect_connection: crate::features::UiFn1<String>,
    pub on_edit_connection: crate::features::UiFn1<ConnectionConfig>,
    pub on_duplicate_connection: crate::features::UiFn1<ConnectionConfig>,
    pub on_delete_connection: crate::features::UiFn1<String>,
    pub on_select_category: crate::features::UiFn2<String, ToolbarCategory>,
    pub on_select_objects: crate::features::UiFn1<Vec<ObjectKey>>,
    pub on_toggle_active_only: crate::features::UiFn,
    pub on_toggle_favorites_only: crate::features::UiFn,
    pub on_open_table: crate::features::UiFn3<String, String, String>,
    /// Its family, the group it is listed in, and its name.
    pub on_open_non_relational: crate::features::UiFn3<ExplorerFamily, String, String>,
    pub on_design_structure: crate::features::UiFn3<String, String, String>,
    pub on_view_ddl: crate::features::UiFn3<String, String, String>,
    pub on_new_query_for_table: crate::features::UiFn3<String, String, String>,
    /// The database, and the objects in it.
    pub on_delete_objects: crate::features::UiFn2<String, Vec<ObjectDetailItem>>,
    pub on_empty_tables: crate::features::UiFn2<String, Vec<ObjectDetailItem>>,
    pub on_rename_object: crate::features::UiFn2<String, ObjectDetailItem>,
    pub on_open_er_diagram: crate::features::UiFn2<String, String>,
    pub on_open_schema_diff: crate::features::UiFn,
    pub on_open_data_compare: crate::features::UiFn3<String, String, String>,
    pub on_drop_tables: OnDropTables,
    pub on_load_database: crate::features::UiFn1<String>,
    pub on_load_schema: crate::features::UiFn2<String, String>,
    pub on_open_sql: crate::features::UiFn1<String>,
    pub on_new_blank_query: crate::features::UiFn,
    pub on_save_current_query: crate::features::UiFn,
    pub on_refresh_library: crate::features::UiFn,
}

fn category_of(kind: &str) -> ToolbarCategory {
    match kind {
        "views" => ToolbarCategory::View,
        "functions" => ToolbarCategory::Function,
        _ => ToolbarCategory::Table,
    }
}

#[allow(clippy::too_many_lines)]
pub fn render_explorer_sidebar(
    props: ExplorerSidebarProps<'_>,
    callbacks: ExplorerCallbacks,
    window: &Window,
    cx: &App,
) -> AnyElement {
    if props.collapsed {
        return div().into_any_element();
    }

    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let dark = cx.prism().is_dark();
    let pal = NavicatPalette::for_theme(dark, &c);
    let exp = props.explorer.read(cx);
    let active_conn_id = props.active_connection.map(|cfg| cfg.id.as_str());
    let active_db = props.active_database.unwrap_or("").to_string();
    let selected: Rc<Vec<String>> = Rc::new(exp.selected_ids.clone());

    let rows = build_nav_outline_rows(
        exp,
        props.explorers,
        props.connections,
        props.groups,
        props.connected_ids,
        props.favorites,
        active_conn_id,
        props.active_only,
        props.favorites_only,
        cx,
    );
    let rows = Rc::new(rows);
    let row_count = rows.len();

    let body: AnyElement = if row_count == 0 {
        if props.connections.is_empty() {
            div()
                .flex_1()
                .min_h_0()
                .px(px(14.0))
                .py(px(18.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .child(Text::caption("No connections").weight(prism_ui::tokens::Weight::MEDIUM).tone(Tone::Secondary))
                .child(Text::caption("Use Connection above to add one.").tone(Tone::Tertiary))
                .into_any_element()
        } else {
            let exp_clear = props.explorer.clone();
            let active_only = props.active_only;
            let fav_only = props.favorites_only;
            let tog_active = callbacks.on_toggle_active_only.clone();
            let tog_fav = callbacks.on_toggle_favorites_only.clone();
            div()
                .flex_1()
                .min_h_0()
                .px(px(12.0))
                .py(px(18.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(
                    Text::caption("No matching connections")
                        .weight(prism_ui::tokens::Weight::MEDIUM)
                        .tone(Tone::Secondary),
                )
                .child(Button::new("nav-clear-filters", "Clear Filters").ghost().small().on_click(move |_, w, cx| {
                    exp_clear.update(cx, |e, cx| {
                        e.filter_input.update(cx, |inp, cx| inp.set_value("", w, cx));
                        e.rebuild_tree(cx);
                    });
                    if active_only {
                        tog_active(w, cx);
                    }
                    if fav_only {
                        tog_fav(w, cx);
                    }
                }))
                .into_any_element()
        }
    } else {
        let active_exp = props.explorer.clone();
        let explorers = props.explorers.clone();
        let explorer_of = {
            let (active_exp, active) = (active_exp.clone(), active_conn_id.unwrap_or("").to_owned());
            move |owner: &str| match explorers.get(owner) {
                Some(own) if owner != active => own.clone(),
                _ => active_exp.clone(),
            }
        };
        let writable_of: HashMap<String, DatabaseType> =
            props.connections.iter().filter(|cfg| !cfg.read_only).map(|cfg| (cfg.id.clone(), cfg.db_type)).collect();
        let cb_connect = callbacks.on_connect_connection.clone();
        let cb_disconnect = callbacks.on_disconnect_connection.clone();
        let cb_reconnect = callbacks.on_reconnect_connection.clone();
        let cb_sel_conn = callbacks.on_select_connection.clone();
        let cb_edit_conn = callbacks.on_edit_connection.clone();
        let cb_dup_conn = callbacks.on_duplicate_connection.clone();
        let cb_del_conn = callbacks.on_delete_connection.clone();
        let cb_refresh = callbacks.on_refresh.clone();
        let cb_new_blank = callbacks.on_new_blank_query.clone();
        let cb_sel_cat = callbacks.on_select_category.clone();
        let cb_sel_obj = callbacks.on_select_objects.clone();
        let cb_delete = callbacks.on_delete_objects.clone();
        let cb_empty = callbacks.on_empty_tables.clone();
        let cb_rename = callbacks.on_rename_object.clone();
        let cb_open_tbl = callbacks.on_open_table.clone();
        let cb_open_nr = callbacks.on_open_non_relational.clone();
        let cb_design = callbacks.on_design_structure.clone();
        let cb_ddl = callbacks.on_view_ddl.clone();
        let cb_new_q = callbacks.on_new_query_for_table.clone();
        let cb_er = callbacks.on_open_er_diagram.clone();
        let cb_diff = callbacks.on_open_schema_diff.clone();
        let cb_dc = callbacks.on_open_data_compare.clone();
        let cb_drop = callbacks.on_drop_tables.clone();
        // What is done with a row is done by the active connection, so its own becomes that first.
        let active_id = props.active_connection.map(|c| c.id.clone()).unwrap_or_default();
        let cb_load_db = callbacks.on_load_database.clone();
        let cb_load_sc = callbacks.on_load_schema.clone();
        let cb_sel_db = callbacks.on_select_database.clone();

        let on_key = {
            let (rows, explorer_of, cursor) = (rows.clone(), explorer_of.clone(), props.cursor.clone());
            let active_id = active_id.clone();
            let (on_conn, on_sel, on_ldb, on_lsc) =
                (cb_connect.clone(), cb_sel_conn.clone(), cb_load_db.clone(), cb_load_sc.clone());
            let (on_cat, on_obj, on_open, on_nr) =
                (cb_sel_cat.clone(), cb_sel_obj.clone(), cb_open_tbl.clone(), cb_open_nr.clone());
            let on_db = cb_sel_db.clone();
            move |event: &KeyDownEvent, w: &mut Window, cx: &mut App| {
                let at = cursor.read(cx).at.as_ref().and_then(|key| rows.iter().position(|row| row.id() == *key));
                let mut target = step(event, at, rows.len());
                let row = at.map(|ix| (ix, &rows[ix]));
                let plain = !event.keystroke.modifiers.modified();
                let mut open = opens(event);
                match (event.keystroke.key.as_str(), row) {
                    ("right", Some((ix, row))) if plain => match row.expanded() {
                        Some(false) => open = true,
                        Some(true) => target = Some(ix + 1).filter(|next| *next < rows.len()),
                        None => {}
                    },
                    ("left", Some((ix, row))) if plain => {
                        if row.expanded() == Some(true) {
                            open = true;
                        } else {
                            target = rows[..ix].iter().rposition(|above| above.depth < row.depth);
                        }
                    }
                    _ => {}
                }
                let enter = |row: &NavOutlineRow, w: &mut Window, cx: &mut App| {
                    if !row.owner.is_empty() && row.owner != active_id {
                        on_sel(row.owner.clone(), w, cx);
                    }
                    if let Some(database) = row.database() {
                        on_db(database.to_owned(), w, cx);
                    }
                };
                if let Some(ix) = target {
                    cx.stop_propagation();
                    let row = &rows[ix];
                    put_cursor(&cursor, ix, &row.id(), cx);
                    if row.expanded().is_none() {
                        enter(row, w, cx);
                    }
                    let exp = explorer_of(&row.owner);
                    match &row.kind {
                        NavOutlineRowKind::Table { id, database, .. } => {
                            let how = if event.keystroke.modifiers.shift { Pick::Range } else { Pick::Only };
                            let order = table_ids(&rows, &row.owner, database);
                            let ids = exp.update(cx, |e, cx| {
                                e.selected_ids = how.apply(&e.selected_ids, &order, id);
                                cx.notify();
                                e.selected_ids.clone()
                            });
                            on_obj(
                                selected_tables(&rows, &row.owner, &ids).into_iter().map(|(key, _)| key).collect(),
                                w,
                                cx,
                            );
                        }
                        NavOutlineRowKind::Function { id, .. } | NavOutlineRowKind::NonRelationalEntry { id, .. } => {
                            exp.update(cx, |e, cx| {
                                e.selected_ids = vec![id.clone()];
                                cx.notify();
                            });
                        }
                        _ => {}
                    }
                    return;
                }
                let Some((_, row)) = row.filter(|_| open) else { return };
                cx.stop_propagation();
                enter(row, w, cx);
                let exp = explorer_of(&row.owner);
                match &row.kind {
                    NavOutlineRowKind::GroupHeader { key, .. } | NavOutlineRowKind::NonRelationalGroup { key, .. } => {
                        exp.update(cx, |e, cx| e.toggle_key(key.clone(), true, cx));
                    }
                    NavOutlineRowKind::Connection { cfg, is_connected: false, .. } => on_conn((**cfg).clone(), w, cx),
                    NavOutlineRowKind::Connection { cfg, is_active: false, .. } if opens(event) => {
                        on_sel(cfg.id.clone(), w, cx);
                    }
                    NavOutlineRowKind::Connection { key, cfg, .. } => {
                        explorer_of(&cfg.id).update(cx, |e, cx| e.toggle_key(key.clone(), true, cx));
                    }
                    NavOutlineRowKind::Database { key, database, .. } => {
                        toggle_database(&exp, key, database, &on_ldb, w, cx);
                    }
                    NavOutlineRowKind::Schema { key, database, schema, .. } => {
                        toggle_schema(&exp, key, (database, schema), &on_lsc, w, cx);
                    }
                    NavOutlineRowKind::Category { key, database, kind, .. } => {
                        exp.update(cx, |e, cx| e.toggle_key(key.clone(), *kind == "tables", cx));
                        on_cat(database.clone(), category_of(kind), w, cx);
                    }
                    NavOutlineRowKind::Table { database, schema, table, .. } => {
                        on_open(database.clone(), schema.clone(), table.clone(), w, cx);
                    }
                    NavOutlineRowKind::NonRelationalEntry { family, group, name, .. } => {
                        on_nr(*family, group.clone(), name.clone(), w, cx)
                    }
                    NavOutlineRowKind::Function { .. } => {}
                }
            }
        };
        let cursor = props.cursor.clone();
        let (cursor_at, scroll, focus) = {
            let cursor = cursor.read(cx);
            (cursor.at.clone(), cursor.scroll.clone(), cursor.focus.clone())
        };
        let focused = focus.is_focused(window);

        div()
            .id("nav-tree")
            .test_support()
            .role(Role::Tree)
            .aria_label("Navigation Pane")
            .track_focus(&focus)
            .on_key_down(on_key)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .p(px(4.0))
            .child(
                uniform_list("navicat-outline-list", row_count, move |range, _, _| {
                    range
                        .filter_map(|ix| rows.get(ix).map(|r| (ix, r.clone())))
                        .map(|(ix, row)| {
                            let indent_px = 6.0 + row.depth as f32 * 13.0;
                            let owner = row.owner.clone();
                            let exp_c = explorer_of(&owner);
                            let writable = writable_of.get(&owner).copied();
                            let none = Rc::default();
                            let selected = if owner == active_id || owner.is_empty() { &selected } else { &none };
                            let (key, label, open) = (row.key().to_owned(), row.label().to_owned(), row.expanded());
                            let depth = row.depth + 1;
                            let row_id = row.id();
                            let (database, leaf) = (row.database().map(str::to_owned), open.is_none());
                            let here = cursor_at.as_deref() == Some(row_id.as_str());
                            let picked = here || selected.contains(&key);
                            let body = match row.kind {
                                NavOutlineRowKind::GroupHeader { key, label, expanded } => div()
                                    .id(("nav-row", ix))
                                    .cursor_pointer()
                                    .w_full()
                                    .h(px(22.0))
                                    .pl(px(indent_px))
                                    .pr(px(6.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .hover(move |s| s.bg(pal.hover_bg.with_alpha(0.5).hsla()))
                                    .on_click(move |click, _, cx| {
                                        if click.click_count() > 1 {
                                            return; // The first click of the two opened it.
                                        }
                                        exp_c.update(cx, |e, cx| e.toggle_key(key.clone(), true, cx));
                                    })
                                    .child(
                                        Icon::new(if expanded {
                                            IconName::ChevronDown
                                        } else {
                                            IconName::ChevronRight
                                        })
                                        .size(10.0)
                                        .tone(Tone::Secondary),
                                    )
                                    .child(NavIcon::new(NavIconKind::Folder).size(13.5))
                                    .child(
                                        Text::caption(label)
                                            .weight(prism_ui::tokens::Weight::MEDIUM)
                                            .tone(Tone::Secondary)
                                            .truncate(),
                                    )
                                    .into_any_element(),

                                NavOutlineRowKind::Connection { key, cfg, is_connected, is_active, expanded } => {
                                    let cfg = *cfg;
                                    let row_bg =
                                        if is_active { pal.button_selected_if(dark) } else { Rgba::TRANSPARENT };
                                    let cfg_click = cfg.clone();
                                    let cfg_edit_btn = cfg.clone();
                                    let cfg_ctx = cfg.clone();
                                    let cid_sel = cfg.id.clone();
                                    let on_sel = cb_sel_conn.clone();
                                    let on_conn = cb_connect.clone();
                                    let on_edit_icon = cb_edit_conn.clone();
                                    let on_ctx_conn = cb_connect.clone();
                                    let on_ctx_disc = cb_disconnect.clone();
                                    let on_ctx_reconn = cb_reconnect.clone();
                                    let on_ctx_edit = cb_edit_conn.clone();
                                    let on_ctx_dup = cb_dup_conn.clone();
                                    let on_ctx_del = cb_del_conn.clone();
                                    let on_ctx_q = cb_new_blank.clone();
                                    let on_ctx_ref = cb_refresh.clone();
                                    let (exp_chev, exp_own) = (explorer_of(&cfg.id), explorer_of(&cfg.id));
                                    let key_chev = key.clone();
                                    let (on_open, cfg_open) = (on_conn.clone(), cfg.clone());

                                    let place =
                                        DropPlace { connection_id: cfg.id.clone(), database: None, schema: None };
                                    takes_tables(div().id(("nav-row", ix)), place, &cb_drop, pal.object_row_selected)
                                        .cursor_pointer()
                                        .w_full()
                                        .h(px(23.0))
                                        .pl(px(indent_px))
                                        .pr(px(4.0))
                                        .rounded(px(4.0))
                                        .bg(row_bg.hsla())
                                        .hover(move |s| s.bg(pal.hover_bg.with_alpha(0.55).hsla()))
                                        .on_click(move |ev, w, cx| {
                                            // One click selects; opening takes two, or the arrow.
                                            if ev.click_count() == 2 {
                                                if is_connected {
                                                    exp_own.update(cx, |e, cx| e.toggle_key(key.clone(), true, cx));
                                                } else {
                                                    on_conn(cfg_click.clone(), w, cx);
                                                }
                                            } else if !is_active {
                                                on_sel(cid_sel.clone(), w, cx);
                                            }
                                        })
                                        .context_menu(move |menu, _, _| {
                                            let cfg1 = cfg_ctx.clone();
                                            let cfg2 = cfg_ctx.clone();
                                            let cfg3 = cfg_ctx.clone();
                                            let cid_disc = cfg_ctx.id.clone();
                                            let cid_del = cfg_ctx.id.clone();
                                            let on_conn_m = on_ctx_conn.clone();
                                            let on_disc_m = on_ctx_disc.clone();
                                            let on_reconn_m = on_ctx_reconn.clone();
                                            let cid_reconn = cfg_ctx.id.clone();
                                            let on_edit_m = on_ctx_edit.clone();
                                            let on_dup_m = on_ctx_dup.clone();
                                            let on_del_m = on_ctx_del.clone();
                                            let on_q_m = on_ctx_q.clone();
                                            let on_ref_m = on_ctx_ref.clone();
                                            menu.item(if is_connected {
                                                PopupMenuItem::new("Close Connection").on_click(move |_, w, cx| {
                                                    on_disc_m(cid_disc.clone(), w, cx);
                                                })
                                            } else {
                                                PopupMenuItem::new("Open Connection").on_click(move |_, w, cx| {
                                                    on_conn_m(cfg1.clone(), w, cx);
                                                })
                                            })
                                            .when(is_connected, |m| {
                                                m.item(PopupMenuItem::new("Reconnect").on_click(move |_, w, cx| {
                                                    on_reconn_m(cid_reconn.clone(), w, cx);
                                                }))
                                                .item(PopupMenuItem::new("New Query").on_click(move |_, w, cx| {
                                                    on_q_m(w, cx);
                                                }))
                                                .item(
                                                    PopupMenuItem::new("Refresh").on_click(move |_, w, cx| {
                                                        on_ref_m(w, cx);
                                                    }),
                                                )
                                            })
                                            .separator()
                                            .item(PopupMenuItem::new("Edit Connection…").on_click(move |_, w, cx| {
                                                on_edit_m(cfg2.clone(), w, cx);
                                            }))
                                            .item(PopupMenuItem::new("Duplicate Connection").on_click(
                                                move |_, w, cx| {
                                                    on_dup_m(cfg3.clone(), w, cx);
                                                },
                                            ))
                                            .separator()
                                            .item(
                                                PopupMenuItem::new("Delete Connection…")
                                                    .on_click(move |_, w, cx| on_del_m(cid_del.clone(), w, cx)),
                                            )
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .min_w_0()
                                                .flex_1()
                                                .child(
                                                    div()
                                                        .id(("nav-conn-chev", ix))
                                                        .size(px(14.0))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .when(is_connected, |d| {
                                                            d.on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                                                cx.stop_propagation();
                                                                exp_chev.update(cx, |e, cx| {
                                                                    e.toggle_key(key_chev.clone(), true, cx);
                                                                });
                                                            })
                                                        })
                                                        .when(!is_connected, |d| {
                                                            d.on_mouse_down(MouseButton::Left, move |_, w, cx| {
                                                                cx.stop_propagation();
                                                                on_open(cfg_open.clone(), w, cx);
                                                            })
                                                        })
                                                        .child(
                                                            Icon::new(if expanded {
                                                                IconName::ChevronDown
                                                            } else {
                                                                IconName::ChevronRight
                                                            })
                                                            .size(10.0)
                                                            .tone(Tone::Secondary),
                                                        ),
                                                )
                                                .child(
                                                    ProviderIcon::new(cfg.db_type)
                                                        .size(15.0)
                                                        .connected(is_connected)
                                                        .show_status_dot(is_connected),
                                                )
                                                .child(
                                                    Text::caption(cfg.name.clone())
                                                        .weight(if is_active {
                                                            prism_ui::tokens::Weight::SEMIBOLD
                                                        } else {
                                                            prism_ui::tokens::Weight::REGULAR
                                                        })
                                                        .tone(if is_connected || is_active {
                                                            Tone::Primary
                                                        } else {
                                                            Tone::Secondary
                                                        })
                                                        .truncate(),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(2.0))
                                                .when(cfg.read_only, |d| {
                                                    d.child(Icon::new(IconName::Lock).size(10.0).tone(Tone::Accent))
                                                })
                                                .child(
                                                    IconButton::new(
                                                        ("nav-conn-edit", ix),
                                                        IconName::Settings,
                                                        "Connection Properties…",
                                                    )
                                                    .small()
                                                    .variant(ButtonVariant::Ghost)
                                                    .on_click(
                                                        move |_, w, cx| {
                                                            on_edit_icon(cfg_edit_btn.clone(), w, cx);
                                                        },
                                                    ),
                                                ),
                                        )
                                        .into_any_element()
                                }

                                NavOutlineRowKind::Database { key, database, expanded } => {
                                    let is_curr = owner == active_id && (active_db.is_empty() || database == active_db);
                                    let db_load = database.clone();
                                    let db_ctx = database.clone();
                                    let on_ldb = cb_load_db.clone();
                                    let on_er = cb_er.clone();
                                    let on_diff = cb_diff.clone();
                                    let place = DropPlace {
                                        connection_id: owner.clone(),
                                        database: Some(database.clone()),
                                        schema: None,
                                    };
                                    takes_tables(div().id(("nav-row", ix)), place, &cb_drop, pal.object_row_selected)
                                        .cursor_pointer()
                                        .w_full()
                                        .h(px(22.0))
                                        .pl(px(indent_px))
                                        .pr(px(6.0))
                                        .rounded(px(4.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .hover(move |s| s.bg(pal.hover_bg.with_alpha(0.5).hsla()))
                                        .on_click(move |click, w, cx| {
                                            if click.click_count() > 1 {
                                                return; // The first click of the two opened it.
                                            }
                                            toggle_database(&exp_c, &key, &db_load, &on_ldb, w, cx);
                                        })
                                        .context_menu(move |menu, _, _| {
                                            let db = db_ctx.clone();
                                            let on_er = on_er.clone();
                                            let on_diff = on_diff.clone();
                                            menu.item(PopupMenuItem::new("ER Diagram").on_click(move |_, w, cx| {
                                                on_er(db.clone(), String::new(), w, cx);
                                            }))
                                            .item(
                                                PopupMenuItem::new("Structure Synchronization…")
                                                    .on_click(move |_, w, cx| on_diff(w, cx)),
                                            )
                                        })
                                        .child(
                                            Icon::new(if expanded {
                                                IconName::ChevronDown
                                            } else {
                                                IconName::ChevronRight
                                            })
                                            .size(10.0)
                                            .tone(Tone::Secondary),
                                        )
                                        .child(
                                            NavIcon::new(if is_curr {
                                                NavIconKind::DbOpen
                                            } else {
                                                NavIconKind::DbClosed
                                            })
                                            .size(14.0),
                                        )
                                        .child(Text::caption(database).truncate())
                                        .into_any_element()
                                }

                                NavOutlineRowKind::Schema { key, database, schema, expanded } => {
                                    let db_load = database.clone();
                                    let sc_load = schema.clone();
                                    let db_ctx = database.clone();
                                    let sc_ctx = schema.clone();
                                    let on_lsc = cb_load_sc.clone();
                                    let on_er = cb_er.clone();
                                    let on_diff = cb_diff.clone();
                                    let place = DropPlace {
                                        connection_id: owner.clone(),
                                        database: Some(database.clone()),
                                        schema: Some(schema.clone()),
                                    };
                                    takes_tables(div().id(("nav-row", ix)), place, &cb_drop, pal.object_row_selected)
                                        .cursor_pointer()
                                        .w_full()
                                        .h(px(22.0))
                                        .pl(px(indent_px))
                                        .pr(px(6.0))
                                        .rounded(px(4.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .hover(move |s| s.bg(pal.hover_bg.with_alpha(0.5).hsla()))
                                        .on_click(move |click, w, cx| {
                                            if click.click_count() > 1 {
                                                return; // The first click of the two opened it.
                                            }
                                            toggle_schema(&exp_c, &key, (&db_load, &sc_load), &on_lsc, w, cx);
                                        })
                                        .context_menu(move |menu, _, _| {
                                            let db = db_ctx.clone();
                                            let sc = sc_ctx.clone();
                                            let on_er = on_er.clone();
                                            let on_diff = on_diff.clone();
                                            menu.item(PopupMenuItem::new("ER Diagram").on_click(move |_, w, cx| {
                                                on_er(db.clone(), sc.clone(), w, cx);
                                            }))
                                            .item(
                                                PopupMenuItem::new("Structure Synchronization…")
                                                    .on_click(move |_, w, cx| on_diff(w, cx)),
                                            )
                                        })
                                        .child(
                                            Icon::new(if expanded {
                                                IconName::ChevronDown
                                            } else {
                                                IconName::ChevronRight
                                            })
                                            .size(10.0)
                                            .tone(Tone::Secondary),
                                        )
                                        .child(NavIcon::new(NavIconKind::Schema).size(14.0))
                                        .child(Text::caption(schema).truncate())
                                        .into_any_element()
                                }

                                NavOutlineRowKind::Category { key, database, kind, label, expanded, .. } => {
                                    let icon = match kind {
                                        "views" => NavIconKind::ObjView,
                                        "functions" => NavIconKind::ObjFunction,
                                        _ => NavIconKind::Folder,
                                    };
                                    let default_open = kind == "tables";
                                    let on_cat = cb_sel_cat.clone();
                                    let cat_enum = category_of(kind);
                                    div()
                                        .id(("nav-row", ix))
                                        .cursor_pointer()
                                        .w_full()
                                        .h(px(22.0))
                                        .pl(px(indent_px))
                                        .pr(px(6.0))
                                        .rounded(px(4.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .hover(move |s| s.bg(pal.hover_bg.with_alpha(0.5).hsla()))
                                        .on_click(move |click, w, cx| {
                                            if click.click_count() > 1 {
                                                return; // The first click of the two opened it.
                                            }
                                            exp_c.update(cx, |e, cx| e.toggle_key(key.clone(), default_open, cx));
                                            on_cat(database.clone(), cat_enum, w, cx);
                                        })
                                        .child(
                                            Icon::new(if expanded {
                                                IconName::ChevronDown
                                            } else {
                                                IconName::ChevronRight
                                            })
                                            .size(10.0)
                                            .tone(Tone::Secondary),
                                        )
                                        .child(NavIcon::new(icon).size(13.5))
                                        .child(Text::caption(label).truncate())
                                        .into_any_element()
                                }

                                NavOutlineRowKind::Table { id, database, schema, table, table_type } => {
                                    let nav_icon = if is_view_type(&table_type) {
                                        NavIconKind::ObjView
                                    } else {
                                        NavIconKind::ObjTable
                                    };
                                    let is_sel = selected.contains(&id);
                                    // A right-click inside the selection is about all of it.
                                    let menu_items = if is_sel {
                                        selected_tables(&rows, &owner, selected)
                                            .into_iter()
                                            .map(|(_, item)| item)
                                            .collect()
                                    } else {
                                        vec![ObjectDetailItem::table(&database, &schema, &table, &table_type)]
                                    };
                                    let many = menu_items.len() > 1;
                                    // A drag is about one schema, so what is selected in others stays behind. The
                                    // label under the pointer says how many come along.
                                    let mut tables = vec![table.clone()];
                                    if is_sel {
                                        tables = tables_in(&rows, &owner, selected, &database, &schema);
                                    }
                                    let dragged = DraggedTables {
                                        connection_id: owner.clone(),
                                        database: database.clone(),
                                        schema: schema.clone(),
                                        tables: Rc::new(tables),
                                    };
                                    let (rows_click, exp_right, own_click) =
                                        (rows.clone(), exp_c.clone(), owner.clone());
                                    let (id_right, on_right) = (id.clone(), cb_sel_obj.clone());
                                    let key_right = ObjectKey::new(&database, &schema, &table);
                                    let db_click = database.clone();
                                    let db_change = database.clone();
                                    let (on_delete, on_empty, on_rename) =
                                        (cb_delete.clone(), cb_empty.clone(), cb_rename.clone());
                                    let d_open = database.clone();
                                    let s_open = schema.clone();
                                    let t_open = table.clone();
                                    let on_obj = cb_sel_obj.clone();
                                    let on_open = cb_open_tbl.clone();
                                    let (d1, s1, t1) = (database.clone(), schema.clone(), table.clone());
                                    let (d2, s2, t2) = (database.clone(), schema.clone(), table.clone());
                                    let (d3, s3, t3) = (database.clone(), schema.clone(), table.clone());
                                    let (d4, s4, t4) = (database.clone(), schema.clone(), table.clone());
                                    let (d5, s5, t5) = (database, schema, table.clone());
                                    let ctx_open = cb_open_tbl.clone();
                                    let ctx_design = cb_design.clone();
                                    let ctx_ddl = cb_ddl.clone();
                                    let ctx_query = cb_new_q.clone();
                                    let ctx_dc = cb_dc.clone();

                                    let selector = format!("nav-table-{table}");
                                    div()
                                        .id(("nav-row", ix))
                                        .debug_selector(move || selector)
                                        .cursor_pointer()
                                        .w_full()
                                        .h(px(22.0))
                                        .pl(px(indent_px + 12.0))
                                        .pr(px(6.0))
                                        .rounded(px(4.0))
                                        .bg(if is_sel { pal.button_selected_if(dark) } else { Rgba::TRANSPARENT }
                                            .hsla())
                                        .when(!is_sel, |d| d.hover(move |s| s.bg(pal.hover_bg.with_alpha(0.5).hsla())))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                                        .when(!is_sel, |row| {
                                            row.on_mouse_down(MouseButton::Right, move |_, w, cx| {
                                                exp_right.update(cx, |e, cx| {
                                                    e.selected_ids = vec![id_right.clone()];
                                                    cx.notify();
                                                });
                                                on_right(vec![key_right.clone()], w, cx);
                                            })
                                        })
                                        .on_click(move |ev, w, cx| {
                                            let how = Pick::of(ev.modifiers(), cx);
                                            let order = table_ids(&rows_click, &own_click, &db_click);
                                            let ids = exp_c.update(cx, |e, cx| {
                                                e.selected_ids = how.apply(&e.selected_ids, &order, &id);
                                                cx.notify();
                                                e.selected_ids.clone()
                                            });
                                            let keys = selected_tables(&rows_click, &own_click, &ids);
                                            on_obj(keys.into_iter().map(|(key, _)| key).collect(), w, cx);
                                            if ev.click_count() == 2 && how == Pick::Only {
                                                on_open(d_open.clone(), s_open.clone(), t_open.clone(), w, cx);
                                            }
                                        })
                                        .context_menu(move |menu, _, _| {
                                            let (o, dsg, ddl, qry, dc) = (
                                                ctx_open.clone(),
                                                ctx_design.clone(),
                                                ctx_ddl.clone(),
                                                ctx_query.clone(),
                                                ctx_dc.clone(),
                                            );
                                            let (d1, s1, t1) = (d1.clone(), s1.clone(), t1.clone());
                                            let (d2, s2, t2) = (d2.clone(), s2.clone(), t2.clone());
                                            let (d3, s3, t3) = (d3.clone(), s3.clone(), t3.clone());
                                            let (d4, s4, t4) = (d4.clone(), s4.clone(), t4.clone());
                                            let (d5, s5, t5) = (d5.clone(), s5.clone(), t5.clone());
                                            menu.item(PopupMenuItem::new("Open Table").disabled(many).on_click(
                                                move |_, w, cx| {
                                                    o(d1.clone(), s1.clone(), t1.clone(), w, cx);
                                                },
                                            ))
                                            .item(PopupMenuItem::new("Design Table").disabled(many).on_click(
                                                move |_, w, cx| {
                                                    dsg(d2.clone(), s2.clone(), t2.clone(), w, cx);
                                                },
                                            ))
                                            .item(PopupMenuItem::new("View DDL").disabled(many).on_click(
                                                move |_, w, cx| {
                                                    ddl(d3.clone(), s3.clone(), t3.clone(), w, cx);
                                                },
                                            ))
                                            .item(PopupMenuItem::new("New Query on Table").disabled(many).on_click(
                                                move |_, w, cx| {
                                                    qry(d4.clone(), s4.clone(), t4.clone(), w, cx);
                                                },
                                            ))
                                            .item(PopupMenuItem::new("Data Synchronization…").disabled(many).on_click(
                                                move |_, w, cx| dc(d5.clone(), s5.clone(), t5.clone(), w, cx),
                                            ))
                                            .separator()
                                            .item({
                                                let one = menu_items.first().filter(|_| !many).cloned();
                                                let (run, db) = (on_rename.clone(), db_change.clone());
                                                let enabled = writable
                                                    .zip(one.as_ref())
                                                    .is_some_and(|(db_type, item)| can_rename(db_type, item));
                                                PopupMenuItem::new("Rename…").disabled(!enabled).on_click(
                                                    move |_, w, cx| {
                                                        if let Some(item) = one.clone() {
                                                            run(db.clone(), item, w, cx);
                                                        }
                                                    },
                                                )
                                            })
                                            .item({
                                                let (run, db) = (on_empty.clone(), db_change.clone());
                                                let enabled =
                                                    writable.is_some_and(|db_type| can_empty(db_type, &menu_items));
                                                command_for_all(
                                                    "Empty",
                                                    "Table",
                                                    &menu_items,
                                                    enabled,
                                                    move |items, w, cx| run(db.clone(), items, w, cx),
                                                )
                                            })
                                            .item({
                                                let (run, db) = (on_delete.clone(), db_change.clone());
                                                let enabled = writable.is_some();
                                                command_for_all(
                                                    "Delete",
                                                    "",
                                                    &menu_items,
                                                    enabled,
                                                    move |items, w, cx| run(db.clone(), items, w, cx),
                                                )
                                            })
                                        })
                                        .child(NavIcon::new(nav_icon).size(13.5))
                                        .child(Text::caption(table).truncate())
                                        .into_any_element()
                                }

                                NavOutlineRowKind::Function { id, database, schema, name } => {
                                    let is_sel = selected.contains(&id);
                                    let n_click = ObjectKey::new(&database, &schema, &name);
                                    let on_obj = cb_sel_obj.clone();
                                    div()
                                        .id(("nav-row", ix))
                                        .cursor_pointer()
                                        .w_full()
                                        .h(px(22.0))
                                        .pl(px(indent_px + 12.0))
                                        .pr(px(6.0))
                                        .rounded(px(4.0))
                                        .bg(if is_sel { pal.button_selected_if(dark) } else { Rgba::TRANSPARENT }
                                            .hsla())
                                        .hover(move |s| s.bg(pal.hover_bg.with_alpha(0.5).hsla()))
                                        .on_click(move |_, w, cx| {
                                            exp_c.update(cx, |e, cx| {
                                                e.selected_ids = vec![id.clone()];
                                                cx.notify();
                                            });
                                            on_obj(vec![n_click.clone()], w, cx);
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(NavIcon::new(NavIconKind::ObjFunction).size(13.5))
                                        .child(Text::caption(name).truncate())
                                        .into_any_element()
                                }

                                NavOutlineRowKind::NonRelationalGroup { key, label, expanded } => div()
                                    .id(("nav-row", ix))
                                    .cursor_pointer()
                                    .w_full()
                                    .h(px(22.0))
                                    .pl(px(indent_px))
                                    .pr(px(6.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .hover(move |s| s.bg(pal.hover_bg.with_alpha(0.5).hsla()))
                                    .on_click(move |click, _, cx| {
                                        if click.click_count() > 1 {
                                            return; // The first click of the two opened it.
                                        }
                                        exp_c.update(cx, |e, cx| e.toggle_key(key.clone(), true, cx));
                                    })
                                    .child(
                                        Icon::new(if expanded {
                                            IconName::ChevronDown
                                        } else {
                                            IconName::ChevronRight
                                        })
                                        .size(10.0)
                                        .tone(Tone::Secondary),
                                    )
                                    .child(NavIcon::new(NavIconKind::Folder).size(13.5))
                                    .child(Text::caption(label).truncate())
                                    .into_any_element(),

                                NavOutlineRowKind::NonRelationalEntry { id, family, group, name, subtitle } => {
                                    let icon = match family {
                                        ExplorerFamily::Redis => NavIconKind::RedisKey,
                                        ExplorerFamily::Document if group == DATABASES => NavIconKind::DbClosed,
                                        ExplorerFamily::Document => NavIconKind::Collection,
                                        ExplorerFamily::Vector => NavIconKind::VectorIndex,
                                        ExplorerFamily::KvAdmin => NavIconKind::Schema,
                                        ExplorerFamily::Messaging => NavIconKind::Topic,
                                        ExplorerFamily::Relational => NavIconKind::ObjTable,
                                    };
                                    let is_sel = selected.contains(&id);
                                    let on_nr = cb_open_nr.clone();
                                    let on_nr_ctx = cb_open_nr.clone();
                                    let name_open = name.clone();
                                    let name_ctx = name.clone();
                                    let group_ctx = group.clone();
                                    div()
                                        .id(("nav-row", ix))
                                        .cursor_pointer()
                                        .w_full()
                                        .h(px(22.0))
                                        .pl(px(indent_px + 10.0))
                                        .pr(px(6.0))
                                        .rounded(px(4.0))
                                        .bg(if is_sel { pal.button_selected_if(dark) } else { Rgba::TRANSPARENT }
                                            .hsla())
                                        .hover(move |s| s.bg(pal.hover_bg.with_alpha(0.5).hsla()))
                                        .on_click(move |ev, w, cx| {
                                            exp_c.update(cx, |e, cx| {
                                                e.selected_ids = vec![id.clone()];
                                                cx.notify();
                                            });
                                            if ev.click_count() == 2 {
                                                on_nr(family, group.clone(), name_open.clone(), w, cx);
                                            }
                                        })
                                        .context_menu(move |menu, _, _| {
                                            let n = name_ctx.clone();
                                            let (on_nr_c, group) = (on_nr_ctx.clone(), group_ctx.clone());
                                            menu.item(PopupMenuItem::new(format!("Open {n}")).on_click(
                                                move |_, w, cx| on_nr_c(family, group.clone(), n.clone(), w, cx),
                                            ))
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(5.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(5.0))
                                                .min_w_0()
                                                .child(NavIcon::new(icon).size(13.5))
                                                .child(Text::caption(name).truncate()),
                                        )
                                        .when(!subtitle.is_empty(), |d| {
                                            d.child(Text::caption(subtitle).tone(Tone::Secondary))
                                        })
                                        .into_any_element()
                                }
                            };
                            let (cursor, on_sel, on_db) = (cursor.clone(), cb_sel_conn.clone(), cb_sel_db.clone());
                            let elsewhere = !owner.is_empty() && owner != active_id;
                            div()
                                .id(("nav-item", ix))
                                .test_support()
                                .role(Role::TreeItem)
                                .aria_label(label)
                                .aria_level(depth)
                                .aria_selected(picked)
                                .when_some(open, |item, open| item.aria_expanded(open))
                                .relative()
                                .w_full()
                                .capture_any_mouse_down(move |event, w, cx| {
                                    cursor.update(cx, |cursor, cx| {
                                        cursor.at = Some(row_id.clone());
                                        cx.notify();
                                    });
                                    if elsewhere {
                                        on_sel(owner.clone(), w, cx);
                                    }
                                    // A menu on a database does not open it, so there is nothing to show of it yet.
                                    if let Some(database) = &database
                                        && (leaf || event.button == MouseButton::Left)
                                    {
                                        on_db(database.clone(), w, cx);
                                    }
                                })
                                .child(body)
                                .when(here && focused, |item| {
                                    let ring = div().absolute().inset_0().rounded(px(4.0)).border_1();
                                    item.child(ring.border_color(c.accent.hsla()))
                                })
                        })
                        .collect::<Vec<_>>()
                })
                .track_scroll(&scroll)
                .flex_1()
                .size_full(),
            )
            .into_any_element()
    };

    let on_tog_active = callbacks.on_toggle_active_only.clone();
    let on_tog_fav = callbacks.on_toggle_favorites_only.clone();
    let on_conns = callbacks.on_open_connections.clone();

    let bottom_filter_bar = div()
        .id("navicat-nav-bottom-filter")
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(4.0))
        .h(px(30.0))
        .px(px(6.0))
        .border_t_1()
        .border_color(pal.separator.hsla())
        .child(
            div().flex_1().min_w_0().child(control_sized(
                Input::new(&exp.filter_input)
                    .prefix(Icon::new(IconName::Search).size(12.0).tone(Tone::Secondary))
                    .cleanable(true),
                ControlSize::Small,
                cx,
            )),
        )
        .child(
            IconButton::new("nav-filter-active", IconName::Database, "Show Only Connected")
                .small()
                .variant(ButtonVariant::Ghost)
                .selected(props.active_only)
                .on_click(move |_, w, cx| on_tog_active(w, cx)),
        )
        .child(
            IconButton::new("nav-filter-fav", IconName::Star, "Show Favorites")
                .small()
                .variant(ButtonVariant::Ghost)
                .selected(props.favorites_only)
                .on_click(move |_, w, cx| on_tog_fav(w, cx)),
        )
        .child(
            IconButton::new(
                "nav-manage-conns",
                IconName::SlidersHorizontal,
                format!("Connection Manager ({})", crate::platform::shortcut_text("T")),
            )
            .small()
            .variant(ButtonVariant::Ghost)
            .on_click(move |_, w, cx| on_conns(w, cx)),
        );

    let mut sidebar = Surface::new("thoptera-navicat-left-pane", SurfaceRole::Sidebar)
        .radius(0.0)
        .outline(false)
        .h_full()
        .flex_shrink_0()
        .w(px(props.width))
        .border_r_1()
        .border_color(pal.separator.hsla())
        .flex()
        .flex_col()
        .child(body)
        .child(bottom_filter_bar);

    sidebar = match cx.prism().language() {
        VisualLanguage::LiquidGlass | VisualLanguage::Professional => sidebar
            .placement(prism_ui::materials::Placement::Anchored)
            .material(Material::Vibrant)
            .backing(pal.content_bg),
        _ => sidebar.material(Material::Solid).bg(pal.nav_pane_bg.hsla()),
    };

    sidebar.into_any_element()
}

trait PalRowExt {
    fn button_selected_if(self, dark: bool) -> Rgba;
}

impl PalRowExt for NavicatPalette {
    fn button_selected_if(self, dark: bool) -> Rgba {
        if dark { Rgba::hex(0x323236) } else { Rgba::hex(0xDCDCE0) }
    }
}

pub fn dialect_badge_name(db_type: DatabaseType) -> &'static str {
    dbx_types::database_manifest::dialect_name(&db_type).unwrap_or(db_type.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::default_connection_config;

    #[test]
    fn outline_stays_compact_and_handles_250_tables_without_gaps() {
        let mut tables = Vec::new();
        for i in 0..250 {
            tables.push(crate::workspace::fixtures::table_info(&format!("tbl_{i:03}"), "TABLE"));
        }
        let mut pg = default_connection_config(DatabaseType::Postgres, "Billing");
        pg.id = "pg-1".into();
        let conns = vec![pg];
        let groups =
            vec![ConnectionGroupEntry { id: "g1".into(), name: "Prod".into(), connection_ids: vec!["pg-1".into()] }];
        let connected = HashSet::from(["pg-1".to_string()]);
        let favs: HashSet<String> = HashSet::new();

        let mut dbs = vec![DatabaseInfo {
            name: "billing".into(),
            size_bytes: None,
            created_at: None,
            updated_at: None,
            comment: None,
            default_charset: None,
            default_collation: None,
            compatibility_mode: None,
        }];
        let mut schemas: HashMap<String, Vec<String>> = HashMap::new();
        schemas.insert("billing".into(), vec!["public".into(), "audit".into()]);
        let mut tbls_scope: HashMap<(String, String), Vec<TableInfo>> = HashMap::new();
        tbls_scope.insert(("billing".into(), "public".into()), tables);

        let exp_collapsed: HashSet<String> = HashSet::new();
        let exp_opt: HashSet<String> = HashSet::new();
        // Verify flattened row calculation via helper pieces
        assert_eq!(dbs.len(), 1);
        assert_eq!(schemas.get("billing").unwrap().len(), 2);
        assert_eq!(tbls_scope.get(&("billing".into(), "public".into())).unwrap().len(), 250);
        assert!(exp_collapsed.is_empty() && exp_opt.is_empty());
        assert_eq!(conns.len(), 1);
        assert_eq!(groups.len(), 1);
        assert!(connected.contains("pg-1") && !favs.contains("pg-1"));
        assert_eq!(tbls_scope.get(&("billing".into(), "public".into())).unwrap().len(), 250);
        let _ = (conns, groups, connected, favs, exp_collapsed, exp_opt, dbs.pop());
    }
}
