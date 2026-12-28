use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use dbx_sql::db_admin_sql::{
    DatabaseObjectType, DropObjectSqlOptions, DuplicateTableStructureSqlOptions, RenameObjectSqlOptions,
    TableAdminSqlOptions, build_drop_object_sql, build_duplicate_table_structure_sql, build_rename_object_sql,
    build_truncate_table_sql, supports_object_rename,
};
use dbx_types::models::connection::ConnectionConfig;
use dbx_types::models::connection::DatabaseType;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    AnyElement, Entity, InteractiveElement as _, KeyDownEvent, MouseButton, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div, prelude::FluentBuilder as _, px,
    uniform_list,
};
use prism_ui::prelude::*;

use crate::components::list_cursor::{ListCursor, opens, put_cursor, step};
use crate::components::toolbar::ClickCb;
use crate::components::{NavIcon, NavIconKind, ToolbarCategory, disabled_dim};
use crate::features::explorer::{DraggedTables, ExplorerFamily, ExplorerState};
use crate::theme::NavicatPalette;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ObjectsViewMode {
    #[default]
    Detail,
    ErDiagram,
}

#[derive(Clone, Debug)]
pub struct ObjectDetailItem {
    pub name: String,
    pub schema: String,
    pub kind_label: String,
    pub icon: NavIconKind,
    pub comment: String,
    pub detail_sql_or_meta: String,
}

/// Which object is selected. Two schemas can hold objects of the same name, and two functions can differ only
/// in their arguments, so a name alone could aim a change at the wrong one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ObjectKey {
    pub schema: String,
    pub name: String,
    pub arguments: Option<String>,
}

impl ObjectKey {
    pub fn new(database: &str, schema: &str, name: &str) -> Self {
        let schema = if schema.is_empty() { database } else { schema };
        Self { schema: schema.into(), name: name.into(), arguments: None }
    }

    pub fn of(item: &ObjectDetailItem) -> Self {
        let arguments = (item.icon == NavIconKind::ObjFunction).then(|| item.comment.clone());
        Self { schema: item.schema.clone(), name: item.name.clone(), arguments }
    }

    /// The key of its row. A tab cannot be in a name that was typed.
    fn row(&self) -> String {
        format!("{}\t{}\t{}", self.schema, self.name, self.arguments.as_deref().unwrap_or_default())
    }

    pub fn find(&self, items: &[ObjectDetailItem]) -> Option<usize> {
        items.iter().position(|item| {
            item.name == self.name
                && item.schema == self.schema
                && self.arguments.as_ref().is_none_or(|arguments| *arguments == item.comment)
        })
    }
}

/// What a click does to a selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Only,
    /// Command-click, or Ctrl-click outside macOS.
    Toggle,
    /// Shift-click: everything between the first selected object and this one.
    Range,
}

impl Pick {
    pub fn of(modifiers: gpui_kit::Modifiers, cx: &App) -> Self {
        if modifiers.shift {
            Self::Range
        } else if modifiers.secondary(cx) {
            Self::Toggle
        } else {
            Self::Only
        }
    }

    /// The selection after a click on `target`, where `order` is what the list shows. Its first entry is
    /// the one that a range starts from. Objects that the list no longer shows leave the selection, so
    /// that no command reaches an object the user cannot see.
    pub fn apply<T: Clone + PartialEq>(self, selection: &[T], order: &[T], target: &T) -> Vec<T> {
        let place = |entry: &T| order.iter().position(|other| other == entry);
        let mut kept: Vec<T> = selection.iter().filter(|entry| place(entry).is_some()).cloned().collect();
        match (self, kept.first().and_then(place), place(target)) {
            (Self::Toggle, ..) if kept.contains(target) => kept.retain(|entry| entry != target),
            (Self::Toggle, ..) => kept.push(target.clone()),
            (Self::Range, Some(anchor), Some(end)) => {
                kept = vec![order[anchor].clone()];
                let between = anchor.min(end)..=anchor.max(end);
                kept.extend(between.filter(|ix| *ix != anchor).map(|ix| order[ix].clone()));
            }
            _ => kept = vec![target.clone()],
        }
        kept
    }
}

pub struct ObjectsBrowserProps<'a> {
    pub connection: Option<&'a ConnectionConfig>,
    pub has_saved_connections: bool,
    pub connected: bool,
    pub active_database: Option<&'a str>,
    pub explorer: &'a Entity<ExplorerState>,
    pub cursor: &'a Entity<ListCursor>,
    pub category: ToolbarCategory,
    pub view_mode: ObjectsViewMode,
    pub selected: &'a [ObjectKey],
    pub filter_input: &'a Entity<InputState>,
    pub er_diagram_body: Option<AnyElement>,
}

pub struct ObjectsBrowserCallbacks {
    pub on_select_objects: crate::features::UiFn1<Vec<ObjectKey>>,
    pub on_open_object: crate::features::UiFn1<ObjectDetailItem>,
    pub on_design_object: crate::features::UiFn1<ObjectDetailItem>,
    pub on_new_object: ClickCb,
    pub on_delete_objects: crate::features::UiFn1<Vec<ObjectDetailItem>>,
    pub on_rename_object: crate::features::UiFn1<ObjectDetailItem>,
    /// The table, and whether its rows are copied too.
    pub on_duplicate_table: crate::features::UiFn1<(ObjectDetailItem, bool)>,
    pub on_empty_tables: crate::features::UiFn1<Vec<ObjectDetailItem>>,
    pub on_ask_ai: ClickCb,
    pub on_import: ClickCb,
    pub on_export: ClickCb,
    pub on_refresh: ClickCb,
    pub on_set_view_mode: crate::features::UiFn1<ObjectsViewMode>,
    pub on_open_connections: ClickCb,
}

pub fn collect_category_objects(
    explorer: &ExplorerState,
    category: ToolbarCategory,
    active_database: Option<&str>,
    filter: &str,
) -> Vec<ObjectDetailItem> {
    let filter_l = filter.trim().to_ascii_lowercase();
    let db_filter = active_database.unwrap_or("").trim();
    let mut items = Vec::new();

    match category {
        ToolbarCategory::Query => {
            for q in &explorer.saved_queries {
                if !filter_l.is_empty()
                    && !q.title.to_ascii_lowercase().contains(&filter_l)
                    && !q.sql.to_ascii_lowercase().contains(&filter_l)
                {
                    continue;
                }
                items.push(ObjectDetailItem {
                    name: q.title.clone(),
                    schema: db_filter.to_string(),
                    kind_label: "Query".into(),
                    icon: NavIconKind::ObjQuery,
                    comment: q.subtitle.clone(),
                    detail_sql_or_meta: q.sql.clone(),
                });
            }
            if items.is_empty() && !explorer.history_entries.is_empty() {
                for (ix, h) in explorer.history_entries.iter().take(12).enumerate() {
                    let line: String = h.sql.split_whitespace().collect::<Vec<_>>().join(" ");
                    if !filter_l.is_empty() && !line.to_ascii_lowercase().contains(&filter_l) {
                        continue;
                    }
                    items.push(ObjectDetailItem {
                        name: format!("history_{}.sql", ix + 1),
                        schema: db_filter.to_string(),
                        kind_label: if h.success { "Executed SQL".into() } else { "Failed SQL".into() },
                        icon: NavIconKind::ObjQuery,
                        comment: h.subtitle.clone(),
                        detail_sql_or_meta: h.sql.clone(),
                    });
                }
            }
            return items;
        }
        ToolbarCategory::Function => {
            let mut scopes: Vec<_> = explorer.functions_by_scope.iter().collect();
            scopes.sort_by(|a, b| a.0.cmp(b.0));
            for ((db, schema), fns) in scopes {
                if !db_filter.is_empty() && db != db_filter {
                    continue;
                }
                for f in fns {
                    if !filter_l.is_empty() && !f.name.to_ascii_lowercase().contains(&filter_l) {
                        continue;
                    }
                    items.push(ObjectDetailItem {
                        name: f.name.clone(),
                        schema: if schema.is_empty() { db.clone() } else { schema.clone() },
                        kind_label: if f.function_type.is_empty() {
                            "Function".into()
                        } else {
                            f.function_type.clone()
                        },
                        icon: NavIconKind::ObjFunction,
                        comment: f.arguments.clone(),
                        detail_sql_or_meta: f.definition.clone(),
                    });
                }
            }
            return items;
        }
        ToolbarCategory::Backup => {
            items.push(ObjectDetailItem {
                name: "Backup & Restore Manager".into(),
                schema: db_filter.to_string(),
                kind_label: "Backup Workspace".into(),
                icon: NavIconKind::ObjBackup,
                comment: "Open scheduled & snapshot backups".into(),
                detail_sql_or_meta: String::new(),
            });
            return items;
        }
        ToolbarCategory::User => {
            items.push(ObjectDetailItem {
                name: "Users, Roles & Server Privileges".into(),
                schema: db_filter.to_string(),
                kind_label: "Administration".into(),
                icon: NavIconKind::ObjUser,
                comment: "Manage database principals & permissions".into(),
                detail_sql_or_meta: String::new(),
            });
            return items;
        }
        ToolbarCategory::Transfer | ToolbarCategory::Model | ToolbarCategory::Monitor => {}
        ToolbarCategory::Table | ToolbarCategory::View => {}
    }

    let family = explorer.db_type.map(ExplorerFamily::for_db_type).unwrap_or(ExplorerFamily::Relational);
    if family != ExplorerFamily::Relational && !explorer.non_relational_groups.is_empty() {
        let icon = match family {
            ExplorerFamily::Redis => NavIconKind::RedisKey,
            ExplorerFamily::Document => NavIconKind::Collection,
            ExplorerFamily::Vector => NavIconKind::VectorIndex,
            ExplorerFamily::Messaging => NavIconKind::Topic,
            _ => NavIconKind::ObjTable,
        };
        for (grp, entries) in &explorer.non_relational_groups {
            for (name, sub) in entries {
                if !filter_l.is_empty()
                    && !name.to_ascii_lowercase().contains(&filter_l)
                    && !grp.to_ascii_lowercase().contains(&filter_l)
                {
                    continue;
                }
                items.push(ObjectDetailItem {
                    name: name.clone(),
                    schema: grp.clone(),
                    kind_label: family_kind_label(family).into(),
                    icon,
                    comment: sub.clone(),
                    detail_sql_or_meta: String::new(),
                });
            }
        }
        return items;
    }

    collect_table_objects_from_scopes(
        &explorer.tables_by_scope,
        db_filter,
        &filter_l,
        category == ToolbarCategory::View,
    )
}

pub fn collect_table_objects_from_scopes(
    tables_by_scope: &std::collections::HashMap<(String, String), Vec<dbx_core::db::TableInfo>>,
    db_filter: &str,
    filter_lower: &str,
    want_views: bool,
) -> Vec<ObjectDetailItem> {
    let mut items = Vec::new();
    let mut scopes: Vec<_> = tables_by_scope.iter().collect();
    scopes.sort_by(|a, b| a.0.cmp(b.0));
    for ((db, schema), tbls) in scopes {
        if !db_filter.is_empty() && db != db_filter {
            continue;
        }
        for t in tbls {
            let is_view = is_view_type(&t.table_type);
            if want_views != is_view {
                continue;
            }
            if !filter_lower.is_empty() && !t.name.to_ascii_lowercase().contains(filter_lower) {
                continue;
            }
            items.push(ObjectDetailItem {
                comment: t.comment.clone().unwrap_or_default(),
                ..ObjectDetailItem::table(db, schema, &t.name, &t.table_type)
            });
        }
    }
    items
}

pub fn is_view_type(table_type: &str) -> bool {
    table_type.eq_ignore_ascii_case("VIEW") || table_type.eq_ignore_ascii_case("MATERIALIZED VIEW")
}

impl ObjectDetailItem {
    /// A table or view, from the type the engine reports for it.
    pub fn table(database: &str, schema: &str, name: &str, table_type: &str) -> Self {
        let is_view = is_view_type(table_type);
        Self {
            name: name.into(),
            schema: if schema.is_empty() { database.into() } else { schema.into() },
            kind_label: match (is_view, table_type.to_ascii_uppercase().contains("MATERIALIZED")) {
                (true, true) => "Materialized View".into(),
                (true, false) => "View".into(),
                (false, _) => "Table".into(),
            },
            icon: if is_view { NavIconKind::ObjView } else { NavIconKind::ObjTable },
            comment: String::new(),
            detail_sql_or_meta: String::new(),
        }
    }

    pub fn is_table(&self) -> bool {
        object_type(self) == Some(DatabaseObjectType::Table)
    }
}

/// The kind of an item of the object list, or `None` for entries that are not database
/// objects, such as saved queries and backups.
fn object_type(item: &ObjectDetailItem) -> Option<DatabaseObjectType> {
    let kind = item.kind_label.to_ascii_uppercase();
    match kind.as_str() {
        "TABLE" => Some(DatabaseObjectType::Table),
        "VIEW" => Some(DatabaseObjectType::View),
        "MATERIALIZED VIEW" => Some(DatabaseObjectType::MaterializedView),
        _ if item.icon == NavIconKind::ObjFunction && kind.contains("PROC") => Some(DatabaseObjectType::Procedure),
        _ if item.icon == NavIconKind::ObjFunction => Some(DatabaseObjectType::Function),
        _ => None,
    }
}

/// The schema to name in statements, or `None` where the engine has none.
pub fn object_schema(db_type: DatabaseType, item: &ObjectDetailItem) -> Option<String> {
    let schemaless = matches!(db_type, DatabaseType::Sqlite | DatabaseType::DuckDb);
    Some(item.schema.clone()).filter(|schema| !schema.is_empty() && !schemaless)
}

/// The statement that drops `item`.
pub fn drop_object_sql(db_type: DatabaseType, item: &ObjectDetailItem) -> Option<String> {
    let object_type = object_type(item)?;
    Some(build_drop_object_sql(DropObjectSqlOptions {
        database_type: Some(db_type),
        object_type,
        schema: object_schema(db_type, item),
        name: item.name.clone(),
        // Overloads share a name; the argument list says which one is meant.
        signature: matches!(object_type, DatabaseObjectType::Function | DatabaseObjectType::Procedure)
            .then(|| item.comment.clone()),
        identifier_quote: None,
    }))
}

pub fn can_rename(db_type: DatabaseType, item: &ObjectDetailItem) -> bool {
    object_type(item).is_some_and(|object_type| supports_object_rename(Some(db_type), object_type))
}

/// The statement that renames `item`, or what is wrong with the new name.
pub fn rename_object_sql(db_type: DatabaseType, item: &ObjectDetailItem, new_name: &str) -> Result<String, String> {
    let new_name = new_name.trim();
    if new_name.is_empty() || new_name == item.name {
        return Err("Enter a new name.".into());
    }
    build_rename_object_sql(RenameObjectSqlOptions {
        database_type: Some(db_type),
        object_type: object_type(item).ok_or_else(|| format!("{} is not a database object.", item.name))?,
        schema: object_schema(db_type, item),
        old_name: item.name.clone(),
        new_name: new_name.to_string(),
        identifier_quote: None,
    })
}

/// The statement that removes every row of the table `item`.
pub fn empty_table_sql(db_type: DatabaseType, item: &ObjectDetailItem) -> Option<String> {
    (object_type(item)? == DatabaseObjectType::Table).then(|| {
        build_truncate_table_sql(TableAdminSqlOptions {
            database_type: Some(db_type),
            schema: object_schema(db_type, item),
            table_name: item.name.clone(),
            identifier_quote: None,
            cascade: None,
            foreign_table: false,
        })
    })
}

fn family_kind_label(family: ExplorerFamily) -> &'static str {
    match family {
        ExplorerFamily::Redis => "Redis Keyspace",
        ExplorerFamily::Document => "Collection",
        ExplorerFamily::Vector => "Vector Index",
        ExplorerFamily::KvAdmin => "KV Namespace",
        ExplorerFamily::Messaging => "Topic / Queue",
        ExplorerFamily::Relational => "Table",
    }
}

/// What can be done with an object: the same in the toolbar menu and on right-click.
struct ObjectMenu {
    open: crate::features::UiFn1<ObjectDetailItem>,
    design: crate::features::UiFn1<ObjectDetailItem>,
    duplicate: crate::features::UiFn1<(ObjectDetailItem, bool)>,
    rename: crate::features::UiFn1<ObjectDetailItem>,
    empty: crate::features::UiFn1<Vec<ObjectDetailItem>>,
    delete: crate::features::UiFn1<Vec<ObjectDetailItem>>,
}

impl ObjectsBrowserCallbacks {
    fn menu(&self) -> ObjectMenu {
        ObjectMenu {
            open: self.on_open_object.clone(),
            design: self.on_design_object.clone(),
            duplicate: self.on_duplicate_table.clone(),
            rename: self.on_rename_object.clone(),
            empty: self.on_empty_tables.clone(),
            delete: self.on_delete_objects.clone(),
        }
    }
}

/// A menu command for all of `items`. It says how many there are when it is more than one.
pub fn command_for_all(
    verb: &str,
    noun: &str,
    items: &[ObjectDetailItem],
    enabled: bool,
    run: impl Fn(Vec<ObjectDetailItem>, &mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    let label = match items.len() {
        0 | 1 if noun.is_empty() => format!("{verb}…"),
        0 | 1 => format!("{verb} {noun}…"),
        count => format!("{verb} {count} {}…", if noun.is_empty() { "Objects" } else { "Tables" }),
    };
    let items = items.to_vec();
    PopupMenuItem::new(label)
        .disabled(!enabled || items.is_empty())
        .on_click(move |_, window, cx| run(items.clone(), window, cx))
}

/// Whether every one of `items` is a table that can be emptied.
pub fn can_empty(db_type: DatabaseType, items: &[ObjectDetailItem]) -> bool {
    !items.is_empty() && items.iter().all(|item| empty_table_sql(db_type, item).is_some())
}

/// Saved queries are kept by the app, so a read-only connection does not protect them.
fn are_saved_queries(items: &[ObjectDetailItem]) -> bool {
    !items.is_empty() && items.iter().all(|item| item.kind_label == "Query")
}

fn object_menu(
    menu: PopupMenu,
    items: &[ObjectDetailItem],
    db_type: Option<DatabaseType>,
    can_modify: bool,
    run: &ObjectMenu,
) -> PopupMenu {
    // Everything but Empty and Delete works on one object.
    let item = match items {
        [item] => Some(item),
        _ => None,
    };
    let kind = item.and_then(object_type);
    let is_table = kind == Some(DatabaseObjectType::Table);
    let action = |label: &'static str, enabled: bool, run: &crate::features::UiFn1<ObjectDetailItem>| {
        let (target, run) = (item.cloned(), run.clone());
        PopupMenuItem::new(label).disabled(!enabled || item.is_none()).on_click(move |_, window, cx| {
            if let Some(item) = target.clone() {
                run(item, window, cx);
            }
        })
    };
    let copy = |with_data: bool| -> crate::features::UiFn1<ObjectDetailItem> {
        let run = run.duplicate.clone();
        std::rc::Rc::new(move |item, window, cx| run((item, with_data), window, cx))
    };
    let saved = are_saved_queries(items);
    let renames = saved || can_modify && item.zip(db_type).is_some_and(|(it, db)| can_rename(db, it));
    let empties = can_modify && db_type.is_some_and(|db| can_empty(db, items));
    let (empty, delete) = (run.empty.clone(), run.delete.clone());
    menu.item(action("Open", true, &run.open))
        .item(action("Design Table", is_table, &run.design))
        .separator()
        .item(action("Duplicate with Data…", is_table && can_modify, &copy(true)))
        .item(action("Duplicate Structure Only…", is_table && can_modify, &copy(false)))
        .item(action("Rename…", renames, &run.rename))
        .separator()
        .item(command_for_all("Empty", "Table", items, empties, move |items, window, cx| empty(items, window, cx)))
        .item(command_for_all("Delete", "", items, saved || can_modify, move |items, window, cx| {
            delete(items, window, cx)
        }))
}

/// Whether a duplicate keeps keys, indexes and defaults. Other engines copy bare columns.
pub fn copies_indexes(db_type: DatabaseType) -> bool {
    build_duplicate_table_structure_sql(DuplicateTableStructureSqlOptions {
        database_type: Some(db_type),
        schema: None,
        source_name: "a".into(),
        target_name: "b".into(),
        table_comment: None,
        column_comments: Vec::new(),
        primary_key_columns: Vec::new(),
        primary_key_constraint_name: None,
        identifier_quote: None,
    })
    .contains("LIKE ")
}

pub fn render_objects_browser(
    props: ObjectsBrowserProps<'_>,
    cb: ObjectsBrowserCallbacks,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let dark = cx.prism().is_dark();
    let pal = NavicatPalette::for_theme(dark, &c);

    let filter_txt = props.filter_input.read(cx).value().to_string();
    let items = {
        let exp = props.explorer.read(cx);
        collect_category_objects(exp, props.category, props.active_database, &filter_txt)
    };

    let order: Rc<Vec<ObjectKey>> = Rc::new(items.iter().map(ObjectKey::of).collect());
    let is_selected: Vec<bool> = {
        let selected: HashSet<&ObjectKey> = props.selected.iter().collect();
        // The tree does not tell overloaded functions apart, so its key has no arguments.
        let named = |key: &ObjectKey| ObjectKey { arguments: None, ..key.clone() };
        order.iter().map(|key| selected.contains(key) || selected.contains(&named(key))).collect()
    };
    let selected_items: Rc<Vec<ObjectDetailItem>> = Rc::new(
        items.iter().zip(&is_selected).filter(|(_, selected)| **selected).map(|(item, _)| item.clone()).collect(),
    );
    // Kept in the order of the clicks: a range starts from the first.
    let selection: Rc<Vec<ObjectKey>> =
        Rc::new(props.selected.iter().filter_map(|key| key.find(&items)).map(|ix| order[ix].clone()).collect());
    let selected_item = match selected_items.as_slice() {
        [item] => Some(item.clone()),
        _ => None,
    };

    let has_conn = props.connection.is_some();
    let can_modify = props.connection.is_some_and(|cfg| !cfg.read_only);
    let can_create_obj = has_conn && (props.category == ToolbarCategory::Query || can_modify);
    let sel_for_open = selected_item.clone();
    let sel_for_design = selected_item.clone();
    let sel_for_del = selected_items.clone();
    let db_type = props.connection.map(|cfg| cfg.db_type);
    let menu_items = selected_items.clone();
    let menu_cb = cb.menu();
    let more_actions = MenuButton::new(
        "obj-more-menu",
        IconButton::new("obj-more", IconName::Ellipsis, "More Actions").small().variant(ButtonVariant::Ghost),
        move |menu, _, _| object_menu(menu, &menu_items, db_type, can_modify, &menu_cb),
    );

    let on_open_for_tb = cb.on_open_object.clone();
    let on_design_for_tb = cb.on_design_object.clone();
    let on_del_for_tb = cb.on_delete_objects.clone();
    let can_delete = has_conn && !selected_items.is_empty() && (can_modify || are_saved_queries(&selected_items));
    let on_new = cb.on_new_object.clone();
    let on_ai = cb.on_ask_ai.clone();
    let on_imp = cb.on_import.clone();
    let on_exp = cb.on_export.clone();
    let on_ref = cb.on_refresh.clone();
    let on_mode = cb.on_set_view_mode.clone();

    let object_toolbar = div()
        .id("navicat-object-toolbar")
        .w_full()
        .h(px(32.0))
        .px(px(8.0))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .bg(pal.content_bg.hsla())
        .border_b_1()
        .border_color(pal.separator.hsla())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .child(disabled_dim(
                    !has_conn || sel_for_open.is_none(),
                    IconButton::new("obj-open", IconName::FolderOpen, "Open Object")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(!has_conn || sel_for_open.is_none())
                        .on_click(move |_, w, cx| {
                            if let Some(it) = sel_for_open.clone() {
                                on_open_for_tb(it, w, cx);
                            }
                        }),
                ))
                .child(disabled_dim(
                    !has_conn || sel_for_design.is_none(),
                    IconButton::new(
                        "obj-design",
                        IconName::Pencil,
                        if can_modify { "Design / Edit Structure" } else { "View Structure (Read-only)" },
                    )
                    .small()
                    .variant(ButtonVariant::Ghost)
                    .disabled(!has_conn || sel_for_design.is_none())
                    .on_click(move |_, w, cx| {
                        if let Some(it) = sel_for_design.clone() {
                            on_design_for_tb(it, w, cx);
                        }
                    }),
                ))
                .child(disabled_dim(
                    !can_create_obj,
                    IconButton::new(
                        "obj-new",
                        IconName::Plus,
                        if can_create_obj { "New Object / Query" } else { "New Object (Read-only)" },
                    )
                    .small()
                    .variant(ButtonVariant::Ghost)
                    .disabled(!can_create_obj)
                    .on_click(move |ev, w, cx| {
                        if can_create_obj {
                            on_new(ev, w, cx);
                        }
                    }),
                ))
                .child(disabled_dim(
                    !has_conn,
                    IconButton::new("obj-ai", IconName::Sparkles, "Ask AI about Objects")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(!has_conn)
                        .on_click(move |ev, w, cx| {
                            if has_conn {
                                on_ai(ev, w, cx);
                            }
                        }),
                ))
                .child(disabled_dim(
                    !can_delete,
                    IconButton::new(
                        "obj-del",
                        IconName::Trash,
                        if can_modify || can_delete { "Drop / Delete Object" } else { "Drop Object (Read-only)" },
                    )
                    .small()
                    .variant(ButtonVariant::Ghost)
                    .disabled(!can_delete)
                    .on_click(move |_, w, cx| {
                        if can_delete {
                            on_del_for_tb(sel_for_del.to_vec(), w, cx);
                        }
                    }),
                ))
                .child(more_actions)
                .child(div().w(px(1.0)).h(px(14.0)).mx(px(4.0)).bg(pal.separator.hsla()))
                .child(disabled_dim(
                    !can_modify,
                    IconButton::new(
                        "obj-import",
                        IconName::Download,
                        if can_modify { "Import Wizard" } else { "Import Wizard (Read-only)" },
                    )
                    .small()
                    .variant(ButtonVariant::Ghost)
                    .disabled(!can_modify)
                    .on_click(move |ev, w, cx| {
                        if can_modify {
                            on_imp(ev, w, cx);
                        }
                    }),
                ))
                .child(disabled_dim(
                    !has_conn,
                    IconButton::new("obj-export", IconName::Upload, "Export Wizard")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(!has_conn)
                        .on_click(move |ev, w, cx| {
                            if has_conn {
                                on_exp(ev, w, cx);
                            }
                        }),
                ))
                .child(div().w(px(1.0)).h(px(14.0)).mx(px(4.0)).bg(pal.separator.hsla()))
                .child(disabled_dim(
                    !has_conn,
                    IconButton::new("obj-refresh", IconName::RefreshCw, "Refresh Objects")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(!has_conn)
                        .on_click(move |ev, w, cx| {
                            if has_conn {
                                on_ref(ev, w, cx);
                            }
                        }),
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(disabled_dim(
                    !has_conn,
                    IconButton::new("obj-view-detail", IconName::List, "Detail List View")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(!has_conn)
                        .selected(has_conn && props.view_mode == ObjectsViewMode::Detail)
                        .on_click({
                            let on_mode = on_mode.clone();
                            move |_, w, cx| {
                                if has_conn {
                                    on_mode(ObjectsViewMode::Detail, w, cx);
                                }
                            }
                        }),
                ))
                .child(disabled_dim(
                    !has_conn,
                    IconButton::new("obj-view-er", IconName::Workflow, "ER Diagram View")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(!has_conn)
                        .selected(has_conn && props.view_mode == ObjectsViewMode::ErDiagram)
                        .on_click({
                            let on_mode = on_mode.clone();
                            move |_, w, cx| {
                                if has_conn {
                                    on_mode(ObjectsViewMode::ErDiagram, w, cx);
                                }
                            }
                        }),
                ))
                .child(div().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(pal.separator.hsla()))
                .child(
                    div().w(px(190.0)).child(control_sized(
                        Input::new(props.filter_input)
                            .disabled(!has_conn)
                            .prefix(Icon::new(IconName::Search).size(12.0).tone(Tone::Secondary))
                            .cleanable(has_conn),
                        ControlSize::Small,
                        cx,
                    )),
                ),
        );

    if props.connection.is_none() {
        let on_conns = cb.on_open_connections.clone();
        let empty = if !props.has_saved_connections {
            EmptyState::new(IconName::Database, "No Connections")
                .message("Create a connection to browse databases, tables, and queries.")
                .action(
                    Button::new("obj-empty-new-conn", "New Connection…")
                        .primary()
                        .small()
                        .on_click(move |ev, w, cx| on_conns(ev, w, cx)),
                )
        } else {
            EmptyState::new(IconName::Database, "No Active Connection")
                .message("Double-click a connection in the Navigation Pane to connect.")
        };
        return div()
            .id("navicat-objects-empty-conn")
            .size_full()
            .flex()
            .flex_col()
            .bg(pal.content_bg.hsla())
            .child(object_toolbar)
            .child(div().flex_1().flex().items_center().justify_center().child(empty))
            .into_any_element();
    }

    if props.view_mode == ObjectsViewMode::ErDiagram
        && let Some(er_el) = props.er_diagram_body
    {
        return div()
            .id("navicat-objects-er")
            .size_full()
            .flex()
            .flex_col()
            .bg(pal.content_bg.hsla())
            .child(object_toolbar)
            .child(div().flex_1().min_h_0().overflow_hidden().child(er_el))
            .into_any_element();
    }

    let col_header =
        div()
            .w_full()
            .h(px(23.0))
            .px(px(10.0))
            .flex()
            .flex_shrink_0()
            .items_center()
            .bg(pal.grid_header_bg.hsla())
            .border_b_1()
            .border_color(pal.separator.hsla())
            .child(
                div()
                    .w(px(280.0))
                    .pr(px(8.0))
                    .border_r_1()
                    .border_color(pal.separator.hsla())
                    .child(Text::caption("Name").weight(prism_ui::tokens::Weight::MEDIUM).tone(Tone::Secondary)),
            )
            .child(
                div().w(px(120.0)).px(px(8.0)).border_r_1().border_color(pal.separator.hsla()).child(
                    Text::caption("Schema / Scope").weight(prism_ui::tokens::Weight::MEDIUM).tone(Tone::Secondary),
                ),
            )
            .child(
                div()
                    .w(px(120.0))
                    .px(px(8.0))
                    .border_r_1()
                    .border_color(pal.separator.hsla())
                    .child(Text::caption("Kind").weight(prism_ui::tokens::Weight::MEDIUM).tone(Tone::Secondary)),
            )
            .child(div().flex_1().min_w_0().px(px(8.0)).child(
                Text::caption("Comment / Detail").weight(prism_ui::tokens::Weight::MEDIUM).tone(Tone::Secondary),
            ));

    let mut list = div().id("navicat-objects-detail-list").flex_1().min_h_0().bg(pal.content_bg.hsla());

    if items.is_empty() {
        let explorer = props.explorer.read(cx);
        let in_database = |db: &String| props.active_database.is_none_or(|active| active == db);
        let loaded = match props.category {
            ToolbarCategory::Table | ToolbarCategory::View => {
                explorer.tables_by_scope.keys().any(|(db, _)| in_database(db))
            }
            ToolbarCategory::Function => explorer.functions_by_scope.keys().any(|(db, _)| in_database(db)),
            _ => true,
        };
        let empty = if props.connected && !loaded {
            EmptyState::new(IconName::Table, "Objects not loaded").message("Choose Refresh to load them.")
        } else if props.connected {
            EmptyState::new(IconName::Table, "No objects in this scope")
                .message("Switch category in the toolbar or refresh the schema in the Navigation Pane.")
        } else {
            EmptyState::new(IconName::Plug, "Not connected")
                .message("Double-click the connection in the Navigation Pane to open it.")
        };
        list = list.child(div().py(px(36.0)).child(empty));
    } else {
        // Only tables and views of a known database can be dragged. A drag is about one schema.
        let source = props.connection.zip(props.active_database).filter(|(_, database)| {
            !database.is_empty() && matches!(props.category, ToolbarCategory::Table | ToolbarCategory::View)
        });
        let mut selected_in: HashMap<String, Rc<Vec<String>>> = HashMap::new();
        for item in selected_items.iter() {
            Rc::make_mut(selected_in.entry(item.schema.clone()).or_default()).push(item.name.clone());
        }
        let source = source.map(|(connection, database)| (connection.id.clone(), database.to_owned()));
        let items = Rc::new(items);
        let on_key = {
            let (items, order, selection) = (items.clone(), order.clone(), selection.clone());
            let (cursor, on_select, on_open) =
                (props.cursor.clone(), cb.on_select_objects.clone(), cb.on_open_object.clone());
            move |event: &KeyDownEvent, w: &mut Window, cx: &mut App| {
                let at = cursor.read(cx).at.clone();
                let at = order.iter().position(|key| Some(key.row()) == at && selection.contains(key));
                let at = at.or_else(|| order.iter().position(|key| selection.first() == Some(key)));
                if let Some(ix) = step(event, at, items.len()) {
                    cx.stop_propagation();
                    let how = if event.keystroke.modifiers.shift { Pick::Range } else { Pick::Only };
                    put_cursor(&cursor, ix, &order[ix].row(), cx);
                    on_select(how.apply(&selection, &order, &order[ix]), w, cx);
                } else if let Some(ix) = at.filter(|_| opens(event)) {
                    cx.stop_propagation();
                    on_open(items[ix].clone(), w, cx);
                }
            }
        };
        let (focus, scroll) = {
            let cursor = props.cursor.read(cx);
            (cursor.focus.clone(), cursor.scroll.clone())
        };
        let (cursor, on_select, on_open_object, menu) =
            (props.cursor.clone(), cb.on_select_objects.clone(), cb.on_open_object.clone(), Rc::new(cb.menu()));
        let focused = focus.is_focused(window);
        let row = move |ix: usize, item: ObjectDetailItem| {
            let row_cursor = cursor.clone();
            let is_sel = is_selected[ix];
            let dragged = source.as_ref().map(|(connection, database)| DraggedTables {
                connection_id: connection.clone(),
                database: database.clone(),
                schema: item.schema.clone(),
                tables: selected_in
                    .get(&item.schema)
                    .filter(|_| is_sel)
                    .cloned()
                    .unwrap_or_else(|| Rc::new(vec![item.name.clone()])),
            });
            let row_bg = if is_sel {
                pal.object_row_selected
            } else if ix % 2 == 1 {
                pal.grid_zebra
            } else {
                pal.content_bg
            };
            let fg_primary = if is_sel { pal.object_row_selected_fg } else { c.text };
            let fg_secondary = if is_sel { pal.object_row_selected_fg.with_alpha(0.88) } else { c.text_secondary };

            let it_open = item.clone();
            let on_sel = on_select.clone();
            let (order, selection) = (order.clone(), selection.clone());
            let on_open = on_open_object.clone();
            // A right-click inside the selection is about all of it, elsewhere about that row alone.
            let menu_items = if is_sel { selected_items.clone() } else { Rc::new(vec![item.clone()]) };
            let menu_cb = menu.clone();
            let (key_right, on_right) = (order[ix].clone(), on_select.clone());

            div()
                .id(("navicat-obj-row", ix))
                .cursor_pointer()
                .w_full()
                .h(px(23.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .bg(row_bg.hsla())
                .when(!is_sel, |d| d.hover(move |s| s.bg(pal.hover_bg.with_alpha(0.55).hsla())))
                .debug_selector(|| format!("object-{}", item.name))
                .when_some(dragged, |d, dragged| d.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone())))
                .test_support()
                .role(Role::ListItem)
                .aria_label(item.name.clone())
                .aria_selected(is_sel)
                .on_click(move |ev, w, cx| {
                    put_cursor(&row_cursor, ix, &order[ix].row(), cx);
                    let how = Pick::of(ev.modifiers(), cx);
                    on_sel(how.apply(&selection, &order, &order[ix]), w, cx);
                    if ev.click_count() == 2 && how == Pick::Only {
                        on_open(it_open.clone(), w, cx);
                    }
                })
                .child(
                    div()
                        .w(px(280.0))
                        .pr(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w_0()
                        .child(NavIcon::new(item.icon).size(14.0))
                        .child(audited_text(
                            div()
                                .text_size(px(12.0))
                                .font_weight(if is_sel {
                                    gpui_kit::FontWeight::MEDIUM
                                } else {
                                    gpui_kit::FontWeight::NORMAL
                                })
                                .text_color(fg_primary.hsla())
                                .truncate(),
                            item.name,
                        )),
                )
                .child(div().w(px(120.0)).px(px(8.0)).min_w_0().child(audited_text(
                    div().text_size(px(11.5)).text_color(fg_secondary.hsla()).truncate(),
                    item.schema,
                )))
                .child(div().w(px(120.0)).px(px(8.0)).min_w_0().child(audited_text(
                    div().text_size(px(11.5)).text_color(fg_secondary.hsla()).truncate(),
                    item.kind_label,
                )))
                .child(div().flex_1().px(px(8.0)).min_w_0().child(audited_text(
                    div().text_size(px(11.5)).text_color(fg_secondary.hsla()).truncate(),
                    item.comment,
                )))
                .when(!is_sel, |row| {
                    row.on_mouse_down(MouseButton::Right, move |_, w, cx| on_right(vec![key_right.clone()], w, cx))
                })
                .context_menu(move |menu, _, _| object_menu(menu, &menu_items, db_type, can_modify, &menu_cb))
        };
        let rows = div()
            .id("navicat-objects-list")
            .size_full()
            .track_focus(&focus)
            .on_key_down(on_key)
            .test_support()
            .role(Role::List)
            .aria_label("Objects")
            .when(focused, |list| list.border_l_2().border_color(c.accent.hsla()))
            .child(
                uniform_list("navicat-objects-rows", items.len(), move |range, _, _| {
                    range.filter_map(|ix| Some(row(ix, items.get(ix)?.clone()))).collect::<Vec<_>>()
                })
                .track_scroll(&scroll)
                .size_full(),
            )
            .vertical_scrollbar(&scroll);
        list = list.child(rows);
    }

    div()
        .id("navicat-objects-view")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(object_toolbar)
        .child(col_header)
        .child(list)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::collect_table_objects_from_scopes;
    use super::*;
    use crate::workspace::fixtures::table_info;
    use std::collections::HashMap;

    #[test]
    fn collects_and_filters_tables_and_views_by_category() {
        let mut scopes = HashMap::new();
        scopes.insert(
            ("billing".into(), "public".into()),
            vec![table_info("invoices", "TABLE"), table_info("customers", "TABLE"), table_info("mrr_summary", "VIEW")],
        );
        let all_tables = collect_table_objects_from_scopes(&scopes, "billing", "", false);
        assert_eq!(all_tables.len(), 2);
        assert_eq!(all_tables[0].kind_label, "Table");

        let filtered = collect_table_objects_from_scopes(&scopes, "billing", "cust", false);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "customers");

        let views = collect_table_objects_from_scopes(&scopes, "billing", "", true);
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].name, "mrr_summary");
    }

    #[test]
    fn clicks_select_one_object_several_or_a_range() {
        let order = ["a", "b", "c", "d"];
        let only = Pick::Only.apply(&["a", "b"], &order, &"c");
        assert_eq!(only, ["c"]);
        // The range starts from the first object, in either direction, and replaces an earlier range.
        let range = Pick::Range.apply(&only, &order, &"a");
        assert_eq!(range, ["c", "a", "b"]);
        assert_eq!(Pick::Range.apply(&range, &order, &"d"), ["c", "d"]);
        assert_eq!(Pick::Range.apply(&[], &order, &"d"), ["d"]);
        assert_eq!(Pick::Toggle.apply(&["c", "d"], &order, &"a"), ["c", "d", "a"]);
        assert_eq!(Pick::Toggle.apply(&["c", "d"], &order, &"c"), ["d"]);
        // What a filter hides must not be deleted with the rest.
        assert_eq!(Pick::Toggle.apply(&["hidden", "b"], &order, &"a"), ["b", "a"]);
    }

    #[test]
    fn dropping_names_the_schema_and_ignores_entries_that_are_not_objects() {
        let item = |name: &str, schema: &str, kind: &str, icon, comment: &str| ObjectDetailItem {
            name: name.into(),
            schema: schema.into(),
            kind_label: kind.into(),
            icon,
            comment: comment.into(),
            detail_sql_or_meta: String::new(),
        };
        let pg = DatabaseType::Postgres;
        let table = item("users", "shop", "Table", NavIconKind::ObjTable, "");
        // Without the schema this would drop public.users in a database called "shop".
        assert_eq!(drop_object_sql(pg, &table).as_deref(), Some("DROP TABLE \"shop\".\"users\";"));
        assert_eq!(drop_object_sql(DatabaseType::Sqlite, &table).as_deref(), Some("DROP TABLE \"users\";"));
        let function = item("total", "shop", "FUNCTION", NavIconKind::ObjFunction, "id integer");
        assert_eq!(drop_object_sql(pg, &function).as_deref(), Some("DROP FUNCTION \"shop\".\"total\"(id integer);"));
        let matview = item("sums", "shop", "Materialized View", NavIconKind::ObjView, "");
        assert_eq!(drop_object_sql(pg, &matview).as_deref(), Some("DROP MATERIALIZED VIEW \"shop\".\"sums\";"));
        let query = item("users", "shop", "Query", NavIconKind::ObjQuery, "");
        assert_eq!(drop_object_sql(pg, &query), None);

        assert_eq!(
            rename_object_sql(pg, &table, " people ").as_deref(),
            Ok("ALTER TABLE \"shop\".\"users\" RENAME TO \"people\";")
        );
        assert!(rename_object_sql(pg, &table, "users").is_err() && rename_object_sql(pg, &table, " ").is_err());
        assert!(rename_object_sql(pg, &query, "people").is_err() && !can_rename(pg, &function));
        assert_eq!(empty_table_sql(pg, &table).as_deref(), Some("TRUNCATE TABLE \"shop\".\"users\";"));
        assert_eq!(empty_table_sql(DatabaseType::Sqlite, &table).as_deref(), Some("DELETE FROM \"users\";"));
        assert_eq!(empty_table_sql(pg, &matview), None);
        assert!(copies_indexes(pg) && copies_indexes(DatabaseType::Mysql) && !copies_indexes(DatabaseType::Sqlite));
    }
}
