//! What a right-click on a cell offers: the referenced row, filters by value, frozen columns.

use dbx_core::db::ForeignKeyInfo;
use dbx_sql::data_grid_sql::{
    DataGridContextFilterConditionOptions, DataGridContextFilterMode, build_data_grid_context_filter_condition,
};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, DismissEvent, Entity, Focusable, Pixels, Point, Subscription, Window,
    anchored, deferred, prelude::*, px,
};
use prism_ui::prelude::*;

use super::DataGridViewState;
use super::selection::{copy_items, select_all, select_column};
use crate::components::toast;
use crate::features::schema::foreign_key_groups;

/// The row of another table that a foreign key points to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferencedRow {
    pub database: String,
    pub schema: String,
    pub table: String,
    pub filter: String,
}

/// The open menu, and where the right-click was.
pub struct CellMenu {
    menu: Entity<PopupMenu>,
    position: Point<Pixels>,
    _dismissed: Subscription,
}

impl CellMenu {
    pub fn render(&self) -> AnyElement {
        deferred(anchored().position(self.position).snap_to_window_with_margin(px(8.0)).child(self.menu.clone()))
            .with_priority(1)
            .into_any_element()
    }
}

impl DataGridViewState {
    /// `column = value` in the notation of this database, or `None` if DBX cannot write it.
    fn condition(
        &self,
        source: &str,
        target: &str,
        value: &serde_json::Value,
        mode: DataGridContextFilterMode,
    ) -> Option<String> {
        // Both ends of a foreign key have the same type, which decides how the value is written.
        let info = self.grid_column_info().into_iter().find(|c| c.name == source).map(|mut info| {
            info.name = target.to_string();
            info
        });
        build_data_grid_context_filter_condition(DataGridContextFilterConditionOptions {
            database_type: Some(self.db_type),
            identifier_quote: None,
            compatibility_mode: None,
            column_name: target.to_string(),
            mode,
            value: value.clone(),
            values: Vec::new(),
            end_value: None,
            column_info: info,
        })
    }

    /// The rows that the foreign keys of this cell point to. A key with an empty column points nowhere.
    pub fn referenced_rows(&self, row: usize, col: usize, cx: &App) -> Vec<ReferencedRow> {
        let del = self.table_state.read(cx).delegate();
        let Some(name) = del.columns.get(col) else { return Vec::new() };
        let split = |names: &str| names.split(", ").map(str::to_string).collect::<Vec<_>>();
        foreign_key_groups(&self.foreign_keys)
            .into_iter()
            .filter(|key| split(&key.column).contains(name))
            .filter_map(|key| {
                let conditions = split(&key.column)
                    .iter()
                    .zip(split(&key.ref_column))
                    .map(|(own, other)| {
                        let value = del.effective_value(row, del.columns.iter().position(|c| c == own)?);
                        if value.is_null() {
                            return None;
                        }
                        self.condition(own, &other, value, DataGridContextFilterMode::Equals)
                    })
                    .collect::<Option<Vec<_>>>()?;
                let other = key.ref_schema.clone();
                // Engines without schemas report the other database here.
                let (database, schema) = if other.is_empty() {
                    (self.database.clone(), self.schema.clone())
                } else if self.schema.is_empty() {
                    (other, String::new())
                } else if self.schema == self.database {
                    (other.clone(), other)
                } else {
                    (self.database.clone(), other)
                };
                Some(ReferencedRow { database, schema, table: key.ref_table, filter: conditions.join(" AND ") })
            })
            .collect()
    }

    /// Replaces the filter and loads the first page. The filter stays visible and editable.
    pub fn set_filter(&mut self, filter: String, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_filters(window, cx);
        self.filter_input.update(cx, |input, cx| input.set_value(filter.clone(), window, cx));
        self.where_clause = filter;
        self.filters_open = true;
        self.page = 0;
        cx.notify();
    }

    pub(super) fn open_cell_menu(&mut self, row: usize, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        let del = self.table_state.read(cx).delegate();
        let Some(column) = del.columns.get(col).cloned() else { return };
        let value = del.effective_value(row, col).clone();
        let pinned = del.frozen_columns;
        let position = del.visible_col_indices().iter().position(|c| *c == col).unwrap_or(0) + 1;
        let can_hide = del.visible_col_indices().len() > 1;
        let nullable = self
            .column_metadata
            .as_deref()
            .is_ok_and(|columns| columns.iter().any(|c| c.name == column && c.is_nullable && !c.is_primary_key));
        let can_clear = nullable && !self.read_only && !value.is_null() && !del.deleted_rows.contains(&row);
        let references = self.referenced_rows(row, col, cx);
        // A click into the selected range means all of it.
        let whole = del.block().filter(|(rows, columns)| rows.contains(&row) && columns.contains(&col));
        let text = whole.and_then(|_| self.copy_selection(cx)).unwrap_or_else(|| self.cell_text(row, col, cx));
        let filter = |equal: bool| {
            let mode = match (value.is_null(), equal) {
                (true, true) => DataGridContextFilterMode::IsNull,
                (true, false) => DataGridContextFilterMode::IsNotNull,
                (false, true) => DataGridContextFilterMode::Equals,
                (false, false) => DataGridContextFilterMode::NotEquals,
            };
            self.condition(&column, &column, &value, mode)
        };
        let filters = [("Show Only This Value", filter(true)), ("Leave Out This Value", filter(false))];
        let open_row = self.on_open_referenced_row.clone();
        let grid = cx.entity();

        let table = self.table_state.clone();
        let menu = PopupMenu::build(window, cx, move |mut menu, window, cx| {
            if let Some(open_row) = open_row.filter(|_| !references.is_empty()) {
                for target in references {
                    let open_row = open_row.clone();
                    let label = format!("Open Referenced Row in {}", target.table);
                    menu = menu.item(
                        PopupMenuItem::new(label).on_click(move |_, window, cx| open_row(target.clone(), window, cx)),
                    );
                }
                menu = menu.separator();
            }
            menu = menu.item(
                PopupMenuItem::new("Copy")
                    .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))),
            );
            let block = grid.clone();
            menu = menu.submenu("Copy As", window, cx, move |menu, _, _| {
                let from = block.clone();
                let menu = copy_items(menu, move |cx| from.read(cx).table_state.read(cx).delegate().block_in_use());
                let grid = block.clone();
                menu.item(PopupMenuItem::new("INSERT Statements").on_click(move |_, _, cx| {
                    let sql = grid.read(cx).insert_statements(cx);
                    cx.write_to_clipboard(ClipboardItem::new_string(sql));
                }))
            });
            for (label, column) in [("Select Column", Some(col)), ("Select All", None)] {
                let table = table.clone();
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| match column {
                    Some(column) => select_column(&table, column, cx),
                    None => select_all(&table, cx),
                }));
            }
            let entity = grid.clone();
            menu = menu.item(PopupMenuItem::new("Set to NULL").disabled(!can_clear).on_click(move |_, window, cx| {
                entity.update(cx, |grid, cx| grid.stage_value(row, col, serde_json::Value::Null, window, cx));
            }));
            menu = menu.separator();
            for (label, condition) in filters {
                let entity = grid.clone();
                let disabled = condition.is_none();
                menu = menu.item(PopupMenuItem::new(label).disabled(disabled).on_click(move |_, window, cx| {
                    let Some(condition) = condition.clone() else { return };
                    let reload = entity.update(cx, |grid, cx| grid.add_condition(condition, window, cx));
                    if let Some(reload) = reload {
                        reload(window, cx);
                    }
                }));
            }
            menu = menu.separator();
            let label = if pinned == position { "Unfreeze Columns" } else { "Freeze Columns up to Here" };
            let entity = grid.clone();
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                entity.update(cx, |grid, cx| {
                    grid.table_state.update(cx, |table, cx| {
                        table.delegate_mut().frozen_columns = if pinned == position { 0 } else { position };
                        table.refresh(cx);
                    });
                });
            }));
            let entity = grid.clone();
            menu.item(PopupMenuItem::new(format!("Hide {column}")).disabled(!can_hide).on_click(move |_, _, cx| {
                entity.update(cx, |grid, cx| {
                    grid.table_state.update(cx, |table, cx| {
                        let del = table.delegate_mut();
                        del.hidden_columns.insert(col);
                        if position <= del.frozen_columns {
                            del.frozen_columns -= 1;
                        }
                        table.refresh(cx);
                    });
                    cx.notify();
                });
            }))
        });
        let dismissed = cx.subscribe_in(&menu, window, |grid, menu, _: &DismissEvent, window, cx| {
            grid.cell_menu = None;
            // Back to the table, unless the chosen command moved the keyboard elsewhere.
            if menu.focus_handle(cx).contains_focused(window, cx) {
                grid.table_state.focus_handle(cx).focus(window, cx);
            }
            cx.notify();
        });
        menu.focus_handle(cx).focus(window, cx);
        self.cell_menu = Some(CellMenu { menu, position: window.mouse_position(), _dismissed: dismissed });
        cx.notify();
    }

    /// Narrows the current filter. Returns what loads the result, unless edits would be lost.
    fn add_condition(
        &mut self,
        condition: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<crate::features::UiFn> {
        if self.staged_count(cx) > 0 {
            let detail = "Commit or discard the staged changes before filtering.";
            toast(window, cx, Status::Warning, "Uncommitted changes", Some(detail.into()));
            return None;
        }
        let current = self.where_clause.trim();
        let filter = if current.is_empty() { condition } else { format!("({current}) AND {condition}") };
        self.filter_input.update(cx, |input, cx| input.set_value(filter.clone(), window, cx));
        self.where_clause = filter;
        self.filters_open = true;
        self.page = 0;
        cx.notify();
        self.on_reload_after_sort.clone()
    }

    pub fn set_foreign_keys(&mut self, keys: Vec<ForeignKeyInfo>) {
        self.foreign_keys = keys;
    }
}
