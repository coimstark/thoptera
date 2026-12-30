pub mod binary;
mod cell_menu;
pub mod selection;

pub use cell_menu::{CellMenu, ReferencedRow};

use dbx_core::db::{ColumnInfo, ForeignKeyInfo, QueryResult};
use dbx_formats::text_export::{QueryResultTextExportData, format_json};
use dbx_sql::data_grid_sql::{
    DataGridColumnInfo, DataGridContextFilterConditionOptions, DataGridContextFilterMode, DataGridCopyInsertMode,
    DataGridCopyInsertStatementOptions, DataGridPrimaryKeyMode, DataGridSavePreparation, DataGridSaveStatementOptions,
    DataGridTableMeta, build_data_grid_context_filter_condition, build_data_grid_copy_insert_statement,
    prepare_data_grid_save_for_driver_profile,
};
use dbx_types::models::connection::DatabaseType;
use dbx_types::types::{RawBlobCell, SQLITE_BLOB_CELL_KEY, SQLITE_TEXT_CELL_KEY};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{
    EditorState, Escape, IndentInline, Input, InputEvent, InputState, Textarea, TextareaState,
};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState};
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Entity, Focusable as _, InteractiveElement as _, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, SharedString, StatefulInteractiveElement as _, Subscription, TextAlign,
    Window, div, prelude::FluentBuilder as _, px,
};
use prism_ui::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use tokio_util::sync::CancellationToken;

use crate::app::{TablePageQuery, build_table_page_sql};
use crate::components::toast;
use crate::components::{NavIcon, NavIconKind, disabled_dim};
use crate::features::schema::TableStructureState;
use crate::theme::{NavicatPalette, code_editor_no_fold, sidebar_surface};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TableViewMode {
    #[default]
    Data,
    Structure,
    Index,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TableDisplayMode {
    #[default]
    Grid,
    Form,
    /// Every row as a column, only for reading.
    Transposed,
}

pub const FILTER_OPERATORS: &[&str] = &[
    "=",
    "!=",
    ">",
    ">=",
    "<",
    "<=",
    "CONTAINS",
    "STARTS WITH",
    "ENDS WITH",
    "IN",
    "IS NULL",
    "IS NOT NULL",
    "RAW SQL",
];

pub struct GridFilterRow {
    pub enabled: bool,
    pub column_ix: usize,
    pub operator_ix: usize,
    pub value_input: Entity<InputState>,
}

/// Builds a combined SQL `WHERE` predicate from enabled structured filter rows.
///
/// Every condition comes from DBX's filter builder, which quotes identifiers,
/// escapes `LIKE` wildcards and formats literals for the column's actual type.
pub fn build_structured_where_clause(
    db_type: DatabaseType,
    columns: &[String],
    column_info: &[DataGridColumnInfo],
    rows: &[(bool, usize, usize, String)],
) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (enabled, col_ix, op_ix, raw_val) in rows {
        if !enabled {
            continue;
        }
        let op = FILTER_OPERATORS.get(*op_ix).copied().unwrap_or("=");
        let text = raw_val.trim();
        if op == "RAW SQL" {
            if !text.is_empty() {
                parts.push(format!("({text})"));
            }
            continue;
        }
        let Some(name) = columns.get(*col_ix) else { continue };
        let info = column_info.iter().find(|c| c.name == *name);
        parts.extend(filter_condition(db_type, name, info, op, text));
    }
    parts.join(" AND ")
}

/// One condition of `FILTER_OPERATORS`, or `None` while its value is missing.
pub fn filter_condition(
    db_type: DatabaseType,
    column_name: &str,
    info: Option<&DataGridColumnInfo>,
    operator: &str,
    text: &str,
) -> Option<String> {
    let text = text.trim();
    let mode = match operator {
        "IS NULL" => DataGridContextFilterMode::IsNull,
        "IS NOT NULL" => DataGridContextFilterMode::IsNotNull,
        "CONTAINS" => DataGridContextFilterMode::Like,
        "STARTS WITH" => DataGridContextFilterMode::BeginsWith,
        "ENDS WITH" => DataGridContextFilterMode::EndsWith,
        "IN" => DataGridContextFilterMode::In,
        "!=" => DataGridContextFilterMode::NotEquals,
        ">" => DataGridContextFilterMode::GreaterThan,
        ">=" => DataGridContextFilterMode::GreaterThanOrEqual,
        "<" => DataGridContextFilterMode::LessThan,
        "<=" => DataGridContextFilterMode::LessThanOrEqual,
        _ => DataGridContextFilterMode::Equals,
    };
    if text.is_empty() && !matches!(mode, DataGridContextFilterMode::IsNull | DataGridContextFilterMode::IsNotNull) {
        return None;
    }
    let boolean = info.is_some_and(|c| is_boolean_sql_type(&c.data_type));
    let typed = |text: &str| {
        let value = serde_json::Value::String(text.to_string());
        match boolean_value(&value) {
            Some(flag) if boolean => serde_json::Value::Bool(flag),
            _ => value,
        }
    };
    let values = if matches!(mode, DataGridContextFilterMode::In) {
        text.split(',').map(str::trim).filter(|v| !v.is_empty()).map(typed).collect()
    } else {
        Vec::new()
    };
    build_data_grid_context_filter_condition(DataGridContextFilterConditionOptions {
        database_type: Some(db_type),
        identifier_quote: None,
        compatibility_mode: None,
        column_name: column_name.to_string(),
        mode,
        value: typed(text),
        values,
        end_value: None,
        column_info: info.cloned(),
    })
}

/// What the engine's statement builders need to know of a column.
pub fn grid_column(column: &dbx_core::db::ColumnInfo) -> DataGridColumnInfo {
    DataGridColumnInfo {
        name: column.name.clone(),
        data_type: column.data_type.clone(),
        is_nullable: column.is_nullable,
        is_primary_key: column.is_primary_key,
        column_default: column.column_default.clone(),
        extra: column.extra.clone(),
        collation: column.collation.clone(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CellValueKind {
    Null,
    Scalar,
    Boolean,
    Json,
    LongText,
    Binary,
}

#[derive(Clone, Debug)]
pub struct InspectedCell {
    pub row_ix: usize,
    pub col_ix: usize,
    pub column_name: String,
    pub column_type: String,
    pub is_primary_key: bool,
    pub raw_value: serde_json::Value,
    pub row_values: Vec<(String, String, serde_json::Value)>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct CellCoord {
    pub row: usize,
    pub col: usize,
}

/// Where the paging controls go. Page numbers count from zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageTarget {
    First,
    Page(usize),
    Last,
}

/// How an in-place cell edit finishes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellEditEnd {
    Keep,
    KeepAndMoveRight,
    Revert,
}

/// How a person arranged the columns of a table, by name, because their number can change.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GridLayout {
    pub order: Vec<String>,
    pub hidden: Vec<String>,
    pub frozen: usize,
}

pub struct GridTableDelegate {
    pub columns: Vec<String>,
    pub column_types: Vec<String>,
    pub column_sortables: Vec<bool>,
    pub primary_key_cols: HashSet<String>,
    pub rows: Vec<Vec<serde_json::Value>>,
    pub original_rows: Vec<Vec<serde_json::Value>>,
    /// Which cells of `original_rows` hold bytes. Only SQLite says it: there text and bytes that look
    /// the same can stand in one column.
    blobs: Option<Vec<RawBlobCell>>,
    pub client_sort: bool,
    pub show_row_numbers: bool,
    pub inserted_row_indices: HashSet<usize>,
    pub hidden_columns: HashSet<usize>,
    /// The data columns in the order they are shown, hidden ones included.
    column_order: Vec<usize>,
    /// The arrangement of an earlier visit, until the columns are known.
    saved_layout: Option<GridLayout>,
    /// How many visible columns stay in place while the rest scrolls sideways.
    pub frozen_columns: usize,
    pub col_widths: Vec<f32>,
    pub saved_widths: HashMap<String, f32>,
    /// Pending values. JSON `null` is SQL `NULL`; the text "NULL" stays text.
    pub staged_edits: HashMap<CellCoord, serde_json::Value>,
    pub deleted_rows: Vec<usize>,
    pub sort_col: Option<(usize, ColumnSort)>,
    pub selected_cell: Option<(usize, usize)>,
    /// Several cells: the one where the selection began and the one it reaches to, as the table counts them.
    range: Option<((usize, usize), (usize, usize))>,
    summary: std::cell::RefCell<Option<selection::SummaryOfRange>>,
    /// The kind of server the values came from, which decides how they are written in SQL.
    pub database: Option<DatabaseType>,
    /// Where the range begins that Shift or the pressed mouse button is about to extend.
    range_from: Option<(usize, usize)>,
    /// The cell being edited in place, and its input.
    pub editing: Option<(CellCoord, Entity<InputState>)>,
    /// Ends the in-place edit; the argument is how it ends.
    pub on_end_edit: Option<crate::features::UiFn1<CellEditEnd>>,
    pub on_sort_request: Option<crate::features::UiFn2<usize, ColumnSort>>,
    pub on_cell_selected: Option<crate::features::UiFn2<usize, usize>>,
    /// Whether a right-click offers the general commands of [`selection`].
    pub plain_menu: bool,
}

impl GridTableDelegate {
    pub fn from_result(result: &QueryResult) -> Self {
        Self::from_result_with_prefs(result, HashSet::new(), HashMap::new())
    }

    pub fn from_result_with_prefs(
        result: &QueryResult,
        primary_key_cols: HashSet<String>,
        saved_widths: HashMap<String, f32>,
    ) -> Self {
        let col_widths =
            compute_initial_column_widths(&result.columns, &result.column_types, &result.rows, &saved_widths);
        Self {
            columns: result.columns.clone(),
            column_types: result.column_types.clone(),
            column_sortables: result.column_sortables.clone(),
            primary_key_cols,
            rows: result.rows.clone(),
            original_rows: result.rows.clone(),
            blobs: result.raw_blob_cells.clone(),
            client_sort: false,
            show_row_numbers: !result.columns.is_empty(),
            inserted_row_indices: HashSet::new(),
            hidden_columns: HashSet::new(),
            column_order: (0..result.columns.len()).collect(),
            saved_layout: None,
            frozen_columns: 0,
            col_widths,
            saved_widths,
            staged_edits: HashMap::new(),
            deleted_rows: Vec::new(),
            sort_col: None,
            selected_cell: None,
            range: None,
            summary: std::cell::RefCell::default(),
            database: None,
            range_from: None,
            editing: None,
            on_end_edit: None,
            on_sort_request: None,
            on_cell_selected: None,
            plain_menu: false,
        }
    }

    pub fn with_client_sort(mut self, enabled: bool) -> Self {
        self.client_sort = enabled;
        self
    }

    pub fn with_database(mut self, database: DatabaseType) -> Self {
        self.database = Some(database);
        self
    }

    pub fn layout(&self) -> GridLayout {
        if let Some(layout) = &self.saved_layout {
            return layout.clone();
        }
        let name = |ix: &usize| self.columns[*ix].clone();
        let moved = self.column_order.iter().enumerate().any(|(place, ix)| place != *ix);
        GridLayout {
            order: if moved { self.column_order.iter().map(name).collect() } else { Vec::new() },
            hidden: self.column_order.iter().filter(|ix| self.hidden_columns.contains(ix)).map(name).collect(),
            frozen: self.frozen_columns,
        }
    }

    /// Arranges the columns as before. Columns that are new since then follow at the end.
    pub fn set_layout(&mut self, layout: GridLayout) {
        if self.columns.is_empty() {
            self.saved_layout = Some(layout);
            return;
        }
        let place = |name: &String| self.columns.iter().position(|column| column == name);
        let mut order: Vec<_> = layout.order.iter().filter_map(place).collect();
        order.extend((0..self.columns.len()).filter(|ix| !order.contains(ix)).collect::<Vec<_>>());
        self.hidden_columns = layout.hidden.iter().filter_map(place).collect();
        if self.hidden_columns.len() == self.columns.len() {
            self.hidden_columns.clear();
        }
        self.column_order = order;
        self.frozen_columns = layout.frozen.min(self.columns.len());
    }

    pub fn update_result(&mut self, result: &QueryResult) {
        if self.columns != result.columns {
            let layout = self.saved_layout.take().unwrap_or_else(|| self.layout());
            self.columns = result.columns.clone();
            self.column_order = (0..self.columns.len()).collect();
            self.set_layout(layout);
        }
        self.columns = result.columns.clone();
        self.column_types = result.column_types.clone();
        self.column_sortables = result.column_sortables.clone();
        self.rows = result.rows.clone();
        self.original_rows = result.rows.clone();
        self.blobs = result.raw_blob_cells.clone();
        self.show_row_numbers = !self.columns.is_empty();
        self.col_widths =
            compute_initial_column_widths(&self.columns, &self.column_types, &self.rows, &self.saved_widths);
        self.inserted_row_indices.clear();
        self.staged_edits.clear();
        self.deleted_rows.clear();
        self.editing = None;
        self.selected_cell = None;
        self.range = None;
        self.summary.take();
    }

    /// The rows as they were read, for finding `changed` ones again: text and bytes are told apart.
    fn rows_to_find(&self, changed: impl Iterator<Item = usize>) -> Vec<Vec<serde_json::Value>> {
        let mut rows = self.original_rows.clone();
        let Some(blobs) = &self.blobs else { return rows };
        for row in changed {
            for (column, cell) in rows.get_mut(row).into_iter().flatten().enumerate() {
                let blob = blobs.iter().find(|blob| (blob.row_index, blob.column_index) == (row, column));
                match blob {
                    Some(blob) => *cell = serde_json::json!({ SQLITE_BLOB_CELL_KEY: blob.hex }),
                    None if cell.is_string() => *cell = serde_json::json!({ SQLITE_TEXT_CELL_KEY: cell.take() }),
                    None => {}
                }
            }
        }
        rows
    }

    /// The rows and data columns of the selected range. The numbers of the rows stand for all columns.
    fn block(&self) -> Option<(std::ops::RangeInclusive<usize>, Vec<usize>)> {
        let ((row_a, col_a), (row_b, col_b)) = self.range?;
        let (first, last) = (col_a.min(col_b), col_a.max(col_b));
        let columns = match self.data_col_ix(first) {
            Some(_) => (first..=last).filter_map(|col| self.data_col_ix(col)).collect(),
            None => self.visible_col_indices(),
        };
        Some((row_a.min(row_b)..=row_a.max(row_b), columns))
    }

    fn in_range(&self, row: usize, visible_col: usize) -> bool {
        self.range.is_some_and(|((row_a, col_a), (row_b, col_b))| {
            let columns = col_a.min(col_b)..=col_a.max(col_b);
            let whole_rows = self.data_col_ix(*columns.start()).is_none();
            (row_a.min(row_b)..=row_a.max(row_b)).contains(&row) && (whole_rows || columns.contains(&visible_col))
        })
    }

    /// The selected rows: those of the range, or `row`.
    fn selected_rows(&self, row: usize) -> std::ops::RangeInclusive<usize> {
        self.block().map_or(row..=row, |(rows, _)| rows)
    }

    /// Drops every pending change, including rows that were added but not saved.
    pub fn discard_staged(&mut self) {
        self.summary.take();
        self.editing = None;
        self.staged_edits.clear();
        self.deleted_rows.clear();
        self.inserted_row_indices.clear();
        self.rows.truncate(self.original_rows.len());
    }

    /// Stages one cell. Re-entering the stored value removes the pending edit.
    pub fn stage_cell(&mut self, row: usize, col: usize, value: serde_json::Value) {
        self.summary.take();
        let coord = CellCoord { row, col };
        let stored = self.rows.get(row).and_then(|r| r.get(col)).unwrap_or(&serde_json::Value::Null);
        if !self.inserted_row_indices.contains(&row) && same_cell_value(stored, &value) {
            self.staged_edits.remove(&coord);
        } else {
            self.staged_edits.insert(coord, value);
        }
    }

    /// The value the user currently sees in a cell: pending edit first, then stored.
    pub fn effective_value(&self, row: usize, col: usize) -> &serde_json::Value {
        self.staged_edits
            .get(&CellCoord { row, col })
            .or_else(|| self.rows.get(row).and_then(|r| r.get(col)))
            .unwrap_or(&serde_json::Value::Null)
    }

    pub fn add_blank_row(&mut self) -> usize {
        let row = vec![serde_json::Value::Null; self.columns.len().max(1)];
        let ix = self.rows.len();
        self.rows.push(row);
        self.inserted_row_indices.insert(ix);
        ix
    }

    pub fn visible_col_indices(&self) -> Vec<usize> {
        self.column_order.iter().copied().filter(|ix| !self.hidden_columns.contains(ix)).collect()
    }

    pub fn actual_col(&self, visible_col: usize) -> usize {
        self.column_order
            .iter()
            .copied()
            .filter(|ix| !self.hidden_columns.contains(ix))
            .nth(visible_col)
            .unwrap_or(visible_col)
    }

    /// Maps a table `visible_col_ix` (accounting for the leading `#` gutter column if enabled)
    /// to the underlying data column index, returning `None` for the `#` gutter itself.
    pub fn data_col_ix(&self, visible_col_ix: usize) -> Option<usize> {
        if self.show_row_numbers {
            if visible_col_ix == 0 { None } else { Some(self.actual_col(visible_col_ix - 1)) }
        } else {
            Some(self.actual_col(visible_col_ix))
        }
    }

    pub fn reset_column_widths(&mut self) {
        self.saved_widths.clear();
        self.col_widths =
            compute_initial_column_widths(&self.columns, &self.column_types, &self.rows, &self.saved_widths);
    }

    pub fn inspect_cell(&self, row_ix: usize, col_ix: usize) -> Option<InspectedCell> {
        let row = self.rows.get(row_ix)?;
        let col_name = self.columns.get(col_ix)?.clone();
        let col_type = self.column_types.get(col_ix).cloned().unwrap_or_default();
        let is_primary_key = self.primary_key_cols.contains(&col_name);
        let raw_value = self.effective_value(row_ix, col_ix).clone();
        let row_values = self
            .columns
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let ty = self.column_types.get(i).cloned().unwrap_or_default();
                let val = row.get(i).cloned().unwrap_or(serde_json::Value::Null);
                (name.clone(), ty, val)
            })
            .collect();
        Some(InspectedCell {
            row_ix,
            col_ix,
            column_name: col_name,
            column_type: col_type,
            is_primary_key,
            raw_value,
            row_values,
        })
    }
}

impl GridTableDelegate {
    fn render_cell(&self, row_ix: usize, visible_col_ix: usize, cx: &App) -> AnyElement {
        let c = *cx.prism().colors();
        let mono = cx.prism().mono_font();
        let ty_mono = cx.prism().tokens().typography.mono;

        let Some(col_ix) = self.data_col_ix(visible_col_ix) else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_end()
                .px(px(6.0))
                .bg(c.surface_sunken.with_alpha(0.45).hsla())
                .child(audited_text(
                    div().font_family(mono).text_size(px(11.0)).text_color(c.text_tertiary.hsla()),
                    (row_ix + 1).to_string(),
                ))
                .into_any_element();
        };

        if let Some((coord, input)) = &self.editing
            && *coord == (CellCoord { row: row_ix, col: col_ix })
        {
            let end = self.on_end_edit.clone();
            let on_escape = end.clone();
            return div()
                .size_full()
                .flex()
                .items_center()
                .bg(c.background.hsla())
                .border_1()
                .border_color(c.accent.hsla())
                .font_family(mono)
                .text_size(px(ty_mono.size))
                // Clicks inside the editor place the caret; they must not reselect the cell.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .capture_action(move |_: &Escape, window, cx| {
                    cx.stop_propagation();
                    if let Some(end) = &on_escape {
                        end(CellEditEnd::Revert, window, cx);
                    }
                })
                .capture_action(move |_: &IndentInline, window, cx| {
                    cx.stop_propagation();
                    if let Some(end) = &end {
                        end(CellEditEnd::KeepAndMoveRight, window, cx);
                    }
                })
                .child(Input::new(input).appearance(false).w_full())
                .into_any_element();
        }

        let is_deleted = self.deleted_rows.contains(&row_ix);
        let is_inserted = self.inserted_row_indices.contains(&row_ix);
        let is_staged = self.staged_edits.contains_key(&CellCoord { row: row_ix, col: col_ix });
        let shown = self.effective_value(row_ix, col_ix);
        let col_type = self.column_types.get(col_ix).map(String::as_str).unwrap_or("");
        let is_numeric = is_numeric_sql_type(col_type) || shown.is_number();
        let boolean = boolean_cell(col_type, shown);
        let is_null = shown.is_null();

        let bg = if is_deleted {
            c.danger.subtle
        } else if is_staged {
            c.warning.subtle
        } else if is_inserted {
            c.success.subtle
        } else {
            Rgba::TRANSPARENT
        };

        let mut cell_div = div()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .when(is_numeric, |d| d.justify_end())
            .when(boolean.is_some(), |d| d.justify_center())
            .px(px(6.0))
            .bg(bg.hsla())
            .font_family(mono.clone())
            .text_size(px(ty_mono.size));

        if is_staged || is_inserted || is_deleted {
            let accent = if is_deleted {
                c.danger.base
            } else if is_staged {
                c.warning.base
            } else {
                c.success.base
            };
            cell_div = cell_div.border_l_2().border_color(accent.hsla());
        }

        if is_null {
            let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
            return cell_div
                .child(audited_text(div().text_size(px(ty_mono.size - 0.5)).text_color(pal.null_text.hsla()), "NULL"))
                .into_any_element();
        }

        if let Some(val_bool) = boolean {
            let badge_status = if val_bool { Status::Success } else { Status::Neutral };
            return cell_div
                .child(Badge::new(if val_bool { "true" } else { "false" }).status(badge_status))
                .into_any_element();
        }

        // A row is one line high; the line breaks stay in the value and in the detail pane.
        let text: SharedString = format_cell_preview(shown).replace(['\r', '\n'], " ").into();

        let is_json = !is_staged && (is_json_sql_type(col_type) || looks_like_json_value(shown));
        let ink = if is_deleted {
            c.danger.text
        } else if is_staged {
            c.warning.text
        } else if is_json {
            c.accent_text
        } else {
            c.text
        };

        cell_div
            .child(audited_text(
                div()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .truncate()
                    // Overflow must cut the end, with an ellipsis. Cutting the start of a
                    // right-aligned number would show a different, plausible value.
                    .when(is_numeric, |d| d.text_right())
                    .text_color(ink.hsla()),
                text,
            ))
            .into_any_element()
    }
}

/// Makes `to` the end of the selected range, which begins where the selection was.
fn extend_range(
    table: &mut TableState<GridTableDelegate>,
    to: (usize, usize),
    cx: &mut Context<TableState<GridTableDelegate>>,
) {
    let selected = table.selected_cell();
    let del = table.delegate_mut();
    del.range_from = del.range.map(|(from, _)| from).or(del.range_from).or(selected);
    table.set_selected_cell(to.0, to.1, cx);
}

impl TableDelegate for GridTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        let data_cols =
            if self.hidden_columns.is_empty() { self.columns.len() } else { self.visible_col_indices().len() };
        data_cols + usize::from(self.show_row_numbers && data_cols > 0)
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, visible_col_ix: usize, _cx: &App) -> Column {
        let Some(col_ix) = self.data_col_ix(visible_col_ix) else {
            return Column::new("#", "#")
                .width(42.0)
                .min_width(px(36.0))
                .max_width(px(58.0))
                .fixed_left()
                .resizable(false)
                .movable(false)
                .selectable(false)
                .text_right();
        };
        let name = self.columns.get(col_ix).cloned().unwrap_or_default();
        let ty = self.column_types.get(col_ix).cloned().unwrap_or_default();
        let is_numeric = is_numeric_sql_type(&ty);
        let is_bool = is_boolean_sql_type(&ty);
        let width = self.col_widths.get(col_ix).copied().unwrap_or(140.0);

        let mut col = Column::new(name.clone(), name).width(width).min_width(px(72.0)).max_width(px(900.0));
        if visible_col_ix < self.frozen_columns + usize::from(self.show_row_numbers) {
            col = col.fixed_left();
        }
        if is_numeric {
            col.align = TextAlign::Right;
        } else if is_bool {
            col.align = TextAlign::Center;
        }
        let sortable = !is_json_sql_type(&ty) && self.column_sortables.get(col_ix).copied().unwrap_or(true);
        if sortable {
            let sort = self.sort_col.and_then(|(c, s)| (c == col_ix).then_some(s)).unwrap_or(ColumnSort::Default);
            col = col.sort(sort);
        }
        col
    }

    fn fit_column(
        &mut self,
        visible_col_ix: usize,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> Option<Pixels> {
        let col_ix = self.data_col_ix(visible_col_ix)?;
        let name = self.columns.get(col_ix)?;
        let ty = self.column_types.get(col_ix).map(String::as_str).unwrap_or("");
        let w = measure_untruncated_column_width(col_ix, name, ty, &self.rows).clamp(72.0, 720.0);
        if let Some(slot) = self.col_widths.get_mut(col_ix) {
            *slot = w;
        }
        self.saved_widths.insert(name.clone(), w);
        Some(px(w))
    }

    fn perform_sort(
        &mut self,
        visible_col_ix: usize,
        sort: ColumnSort,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let Some(col_ix) = self.data_col_ix(visible_col_ix) else {
            return;
        };
        self.sort_col = if sort == ColumnSort::Default { None } else { Some((col_ix, sort)) };
        if let Some(cb) = self.on_sort_request.clone() {
            cb(col_ix, sort, window, cx);
        } else if self.client_sort {
            let numeric = self.column_types.get(col_ix).is_some_and(|ty| is_numeric_sql_type(ty));
            sort_delegate_rows(&mut self.rows, &self.original_rows, col_ix, sort, numeric);
            self.summary.take();
        }
    }

    fn render_th(
        &mut self,
        visible_col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let tokens = cx.prism().tokens();
        let c = tokens.colors;
        let dark = cx.prism().is_dark();
        let pal = NavicatPalette::for_theme(dark, &c);
        let mono = cx.prism().mono_font();

        let Some(col_ix) = self.data_col_ix(visible_col_ix) else {
            return div()
                .w_full()
                .h_full()
                .flex()
                .items_center()
                .justify_end()
                .child(audited_text(
                    div().font_family(mono).text_size(px(11.0)).text_color(c.text_secondary.hsla()),
                    "#",
                ))
                .into_any_element();
        };

        let name = self.columns.get(col_ix).cloned().unwrap_or_default();
        let ty = self.column_types.get(col_ix).cloned().unwrap_or_default();
        let is_pk = self.primary_key_cols.contains(&name);
        let is_numeric = is_numeric_sql_type(&ty);
        let is_bool = is_boolean_sql_type(&ty);
        let ty_trimmed = ty.trim();
        let lower_ty = ty_trimmed.to_ascii_lowercase();
        let is_binary = lower_ty.contains("blob") || lower_ty.contains("bytea") || lower_ty.contains("binary");
        let type_glyph = if is_numeric {
            "#"
        } else if is_bool {
            "☑"
        } else if is_json_sql_type(&ty) {
            "{}"
        } else if is_binary {
            "⬡"
        } else if lower_ty.contains("time") || lower_ty.contains("date") {
            "◷"
        } else {
            "T"
        };
        let type_display = abbreviate_sql_type(ty_trimmed).to_ascii_uppercase();

        div()
            .flex()
            .flex_col()
            .justify_center()
            .w_full()
            .h_full()
            .min_w_0()
            .gap(px(1.5))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .w_full()
                    .min_w_0()
                    .when(is_numeric, |d| d.justify_end())
                    .when(is_bool, |d| d.justify_center())
                    .when(is_pk, |d| d.child(NavIcon::new(NavIconKind::PrimaryKey).size(11.0)))
                    .child(div().min_w_0().child(
                        Text::new(name).role(TextRole::Caption).weight(prism_ui::tokens::Weight::SEMIBOLD).truncate(),
                    )),
            )
            .when(!type_display.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .w_full()
                        .min_w_0()
                        .when(is_numeric, |d| d.justify_end())
                        .when(is_bool, |d| d.justify_center())
                        .child(audited_text(
                            div()
                                .font_family(mono)
                                .text_size(px(10.0))
                                .text_color(pal.grid_header_type.hsla())
                                .truncate(),
                            format!("{type_glyph} {type_display}"),
                        )),
                )
            })
            .into_any_element()
    }

    fn move_column(&mut self, from: usize, to: usize, _: &mut Window, _: &mut Context<TableState<Self>>) {
        let (Some(moved), Some(target)) = (self.data_col_ix(from), self.data_col_ix(to)) else { return };
        let place = |ix| self.column_order.iter().position(|col| *col == ix);
        let (Some(from), Some(to)) = (place(moved), place(target)) else { return };
        self.column_order.remove(from);
        self.column_order.insert(to, moved);
        self.range = None;
        self.summary.take();
    }

    /// Only for grids without a menu of their own, such as query results.
    fn context_menu(
        &mut self,
        _row: usize,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        if !self.plain_menu {
            return menu;
        }
        let table = cx.entity().downgrade();
        selection::copy_items(menu, move |cx| {
            table.upgrade().map(|table| table.read(cx).delegate().block_in_use()).unwrap_or_default()
        })
    }

    /// A cell, which Shift and the pressed mouse button can make the end of a range.
    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let selected = self.in_range(row, col);
        let tint = cx.prism().colors().accent.with_alpha(0.16).hsla();
        div()
            .size_full()
            .relative()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |table, event: &MouseDownEvent, _, _| {
                    let before = table.selected_cell();
                    let del = table.delegate_mut();
                    if !event.modifiers.shift {
                        del.range = None;
                    }
                    let begun = del.range.map(|(from, _)| from).or(before);
                    // The table selects the cell when the button is let go.
                    del.range_from = begun.filter(|_| event.modifiers.shift).or(Some((row, col)));
                }),
            )
            .on_mouse_move(cx.listener(move |table, event: &MouseMoveEvent, _, cx| {
                if event.dragging() && !cx.has_active_drag() && table.selected_cell() != Some((row, col)) {
                    extend_range(table, (row, col), cx);
                }
            }))
            .child(self.render_cell(row, col, cx))
            .when(selected, |cell| cell.child(div().absolute().inset_0().bg(tint)))
    }
    fn cell_label(&self, row_ix: usize, visible_col_ix: usize, _cx: &App) -> Option<SharedString> {
        let Some(col_ix) = self.data_col_ix(visible_col_ix) else {
            return Some((row_ix + 1).to_string().into());
        };
        self.rows.get(row_ix)?.get(col_ix)?;
        let ty = self.column_types.get(col_ix).map(String::as_str).unwrap_or("");
        Some(display_cell(ty, self.effective_value(row_ix, col_ix)).into())
    }
}

pub struct DataGridViewState {
    pub connection_id: String,
    pub db_type: DatabaseType,
    pub driver_profile: Option<String>,
    pub database: String,
    pub schema: String,
    pub table: String,
    /// Catalog columns of this table, or why they could not be read. Saving needs
    /// them to identify rows, so it refuses while this is an error.
    pub column_metadata: Result<Vec<ColumnInfo>, String>,
    load_seq: u64,
    load_cancel: Option<CancellationToken>,
    pub view_mode: TableViewMode,
    pub display_mode: TableDisplayMode,
    pub selected_row_ix: usize,
    pub ddl_preview_open: bool,
    pub ddl_editor: Entity<EditorState>,
    pub structure_state: Option<Entity<TableStructureState>>,
    pub filter_input: Entity<InputState>,
    pub filters_open: bool,
    pub filter_rows: Vec<GridFilterRow>,
    pub where_clause: String,
    pub order_by: Option<(String, bool)>,
    pub page: usize,
    pub page_size: usize,
    /// The page number field; Enter goes to the typed page.
    pub page_input: Entity<InputState>,
    /// Local time of the last successful load.
    pub refreshed_at: Option<String>,
    pub on_page_entered: Option<crate::features::UiFn1<PageTarget>>,
    pub has_more: bool,
    pub loading: bool,
    pub read_only: bool,
    pub is_production: bool,
    pub execution_ms: u128,
    pub error: Option<String>,
    /// The tab came back from an earlier session and has not been loaded.
    pub restored: bool,
    pub table_state: Entity<TableState<GridTableDelegate>>,
    pub inspected: Option<InspectedCell>,
    pub inspector_tab: usize,
    pub details_search_input: Entity<InputState>,
    pub details_search_query: String,
    pub cell_edit_kind: CellValueKind,
    pub cell_edit_input: Entity<InputState>,
    pub cell_json_editor: Entity<EditorState>,
    pub cell_text_editor: Entity<TextareaState>,
    pub preview_sql_open: bool,
    pub column_picker_open: bool,
    pub on_reload_after_sort: Option<crate::features::UiFn>,
    /// Shows the information pane, for values that need a larger editor.
    pub on_open_details: Option<crate::features::UiFn>,
    pub on_open_referenced_row: Option<crate::features::UiFn1<ReferencedRow>>,
    pub foreign_keys: Vec<ForeignKeyInfo>,
    pub cell_menu: Option<CellMenu>,
    transposed: Option<Entity<TableState<GridTableDelegate>>>,
    edit_subs: Vec<Subscription>,
    edit_restore: Option<serde_json::Value>,
    _subs: Vec<Subscription>,
}

impl DataGridViewState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        connection_id: String,
        db_type: DatabaseType,
        database: String,
        schema: String,
        table: String,
        read_only: bool,
        is_production: bool,
        initial: QueryResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_prefs(
            connection_id,
            db_type,
            database,
            schema,
            table,
            read_only,
            is_production,
            200,
            HashSet::new(),
            HashMap::new(),
            initial,
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_prefs(
        connection_id: String,
        db_type: DatabaseType,
        database: String,
        schema: String,
        table: String,
        read_only: bool,
        is_production: bool,
        page_size: usize,
        primary_key_cols: HashSet<String>,
        saved_widths: HashMap<String, f32>,
        initial: QueryResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter WHERE clause (e.g. status = 'paid' AND amount_usd > 100)")
        });
        let details_search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search for field…"));
        let ddl_editor = code_editor_no_fold("sql", "-- Loading table DDL…\n", window, cx);
        let first_filter_val = cx.new(|cx| InputState::new(window, cx).placeholder("Value…"));
        let cell_edit_input = cx.new(|cx| InputState::new(window, cx).placeholder("Edit value…"));
        let cell_json_editor = code_editor_no_fold("json", "{}", window, cx);
        let cell_text_editor = cx.new(|cx| TextareaState::new(window, cx).auto_grow(4, 10));

        let has_more = initial.has_more || initial.rows.len() >= page_size;
        let execution_ms = initial.execution_time_ms;
        let mut delegate = GridTableDelegate::from_result_with_prefs(&initial, primary_key_cols, saved_widths);
        let grid_weak_sort = cx.entity().downgrade();
        delegate.on_sort_request = Some(std::rc::Rc::new(move |col_ix, sort, window, cx| {
            let weak = grid_weak_sort.clone();
            window.defer(cx, move |window, cx| {
                let mut client_fallback = None;
                let reload_cb = weak
                    .update(cx, |g, cx| {
                        if g.on_reload_after_sort.is_some() && g.staged_count(cx) > 0 {
                            // Re-sorting reloads the page and would drop the pending edits.
                            g.restore_sort_indicator(cx);
                            toast(
                                window,
                                cx,
                                Status::Warning,
                                "Uncommitted changes",
                                Some("Commit or discard the staged changes before sorting.".into()),
                            );
                            return None;
                        }
                        let col_name = g.table_state.read(cx).delegate().columns.get(col_ix).cloned();
                        g.order_by = match (col_name, sort) {
                            (Some(name), ColumnSort::Ascending) => Some((name, true)),
                            (Some(name), ColumnSort::Descending) => Some((name, false)),
                            _ => None,
                        };
                        g.page = 0;
                        if g.on_reload_after_sort.is_none() {
                            client_fallback = Some(g.table_state.clone());
                        }
                        cx.notify();
                        g.on_reload_after_sort.clone()
                    })
                    .ok()
                    .flatten();
                if let Some(cb) = reload_cb {
                    cb(window, cx);
                } else if let Some(tbl) = client_fallback {
                    tbl.update(cx, |table, cx| {
                        let del = table.delegate_mut();
                        let original = del.original_rows.clone();
                        let numeric = del.column_types.get(col_ix).is_some_and(|ty| is_numeric_sql_type(ty));
                        sort_delegate_rows(&mut del.rows, &original, col_ix, sort, numeric);
                        table.refresh(cx);
                    });
                }
            });
        }));
        delegate.database = Some(db_type);
        let table_state = selection::new_table(delegate, window, cx);

        let inspected = table_state.read(cx).delegate().inspect_cell(0, 0);
        let cell_edit_kind = sync_inspector_editors(
            inspected.as_ref(),
            &cell_edit_input,
            &cell_json_editor,
            &cell_text_editor,
            window,
            cx,
        );

        let sub_table = cx.subscribe_in(&table_state, window, |this, tbl, event, window, cx| match event {
            TableEvent::SelectCell(row, col) | TableEvent::DoubleClickedCell(row, col) => {
                let actual_col = tbl.read(cx).delegate().data_col_ix(*col).unwrap_or(0);
                this.select_inspected_cell(*row, actual_col, window, cx);
                if matches!(event, TableEvent::DoubleClickedCell(..)) {
                    this.begin_cell_edit(*row, actual_col, window, cx);
                }
                cx.notify();
            }
            TableEvent::RightClickedCell(row, col) => {
                let col = tbl.read(cx).delegate().data_col_ix(*col);
                if let Some(col) = col.filter(|_| !this.loading) {
                    this.open_cell_menu(*row, col, window, cx);
                }
            }
            TableEvent::SelectRow(row) => {
                this.select_inspected_cell(*row, 0, window, cx);
            }
            TableEvent::ColumnWidthsChanged(widths) => {
                tbl.update(cx, |table, _cx| {
                    let del = table.delegate_mut();
                    let vis = del.visible_col_indices();
                    let skip = usize::from(del.show_row_numbers && !vis.is_empty());
                    for (vis_ix, w) in widths.iter().skip(skip).enumerate() {
                        if let Some(&actual) = vis.get(vis_ix) {
                            let val = w.as_f32();
                            if let Some(slot) = del.col_widths.get_mut(actual) {
                                *slot = val;
                            }
                            if let Some(name) = del.columns.get(actual).cloned() {
                                del.saved_widths.insert(name, val);
                            }
                        }
                    }
                });
                cx.notify();
            }
            _ => {}
        });

        let sub_filter = cx.subscribe(&filter_input, |this, inp, event, _cx| {
            if matches!(event, InputEvent::Change) {
                this.where_clause = inp.read(_cx).value().to_string();
            }
        });
        let page_input = cx.new(|cx| InputState::new(window, cx).default_value("1"));
        let sub_page = cx.subscribe_in(&page_input, window, |this, input, event: &InputEvent, window, cx| {
            if !matches!(event, InputEvent::PressEnter { .. }) {
                return;
            }
            match (input.read(cx).value().trim().parse::<usize>(), this.on_page_entered.clone()) {
                (Ok(page), Some(go)) if page > 0 => {
                    window.defer(cx, move |window, cx| go(PageTarget::Page(page - 1), window, cx));
                }
                _ => this.show_page_number(window, cx),
            }
        });
        let sub_details_search = cx.subscribe(&details_search_input, |this, inp, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.details_search_query = inp.read(cx).value().to_string();
                cx.notify();
            }
        });

        Self {
            connection_id,
            db_type,
            driver_profile: None,
            database,
            schema,
            table,
            column_metadata: Err("The table structure has not been loaded yet.".into()),
            load_seq: 0,
            load_cancel: None,
            view_mode: TableViewMode::Data,
            display_mode: TableDisplayMode::Grid,
            selected_row_ix: 0,
            ddl_preview_open: false,
            ddl_editor,
            structure_state: None,
            filter_input,
            filters_open: false,
            filter_rows: vec![GridFilterRow {
                enabled: true,
                column_ix: 0,
                operator_ix: 0,
                value_input: first_filter_val,
            }],
            where_clause: String::new(),
            order_by: None,
            page: 0,
            page_size,
            page_input,
            refreshed_at: None,
            on_page_entered: None,
            has_more,
            loading: false,
            read_only,
            is_production,
            execution_ms,
            error: None,
            restored: false,
            table_state,
            inspected,
            inspector_tab: 0,
            details_search_input,
            details_search_query: String::new(),
            cell_edit_kind,
            cell_edit_input,
            cell_json_editor,
            cell_text_editor,
            preview_sql_open: false,
            column_picker_open: false,
            on_reload_after_sort: None,
            on_open_details: None,
            on_open_referenced_row: None,
            foreign_keys: Vec::new(),
            cell_menu: None,
            transposed: None,
            edit_subs: Vec::new(),
            edit_restore: None,
            _subs: vec![sub_table, sub_filter, sub_details_search, sub_page],
        }
    }

    pub fn add_filter_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value_input = cx.new(|cx| InputState::new(window, cx).placeholder("Value…"));
        self.filter_rows.push(GridFilterRow { enabled: true, column_ix: 0, operator_ix: 0, value_input });
        cx.notify();
    }

    pub fn remove_filter_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter_rows.len() <= 1 {
            self.clear_filters(window, cx);
            return;
        }
        if ix < self.filter_rows.len() {
            self.filter_rows.remove(ix);
            cx.notify();
        }
    }

    pub fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fresh = cx.new(|cx| InputState::new(window, cx).placeholder("Value…"));
        self.filter_rows = vec![GridFilterRow { enabled: true, column_ix: 0, operator_ix: 0, value_input: fresh }];
        self.where_clause.clear();
        self.filter_input.update(cx, |inp, cx| inp.set_value("", window, cx));
        cx.notify();
    }

    pub fn effective_where_clause(&self, cx: &App) -> String {
        let cols = &self.table_state.read(cx).delegate().columns;
        let rows: Vec<(bool, usize, usize, String)> = self
            .filter_rows
            .iter()
            .map(|r| (r.enabled, r.column_ix, r.operator_ix, r.value_input.read(cx).value().to_string()))
            .collect();
        let structured = build_structured_where_clause(self.db_type, cols, &self.grid_column_info(), &rows);
        let raw = self.where_clause.trim();
        match (structured.is_empty(), raw.is_empty()) {
            (false, false) => format!("({structured}) AND ({raw})"),
            (false, true) => structured,
            (true, false) => raw.to_string(),
            (true, true) => String::new(),
        }
    }

    pub fn sync_ddl_preview(&self, ddl: String, window: &mut Window, cx: &mut App) {
        self.ddl_editor.update(cx, |ed, cx| ed.set_value(ddl, window, cx));
    }

    /// Starts a page load, superseding any load still in flight.
    pub fn begin_load(&mut self, cancel: CancellationToken) -> u64 {
        if let Some(previous) = self.load_cancel.replace(cancel) {
            previous.cancel();
        }
        self.load_seq = self.load_seq.wrapping_add(1);
        self.loading = true;
        self.restored = false;
        self.load_seq
    }

    /// Whether `seq` is still the load whose result belongs on screen.
    pub fn accepts_load(&self, seq: u64) -> bool {
        self.load_seq == seq
    }

    pub fn set_column_metadata(&mut self, metadata: Result<Vec<ColumnInfo>, String>, cx: &mut Context<Self>) {
        let primary_keys = metadata
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .filter(|c| c.is_primary_key)
            .map(|c| c.name.clone())
            .collect::<HashSet<_>>();
        self.column_metadata = metadata;
        self.table_state.update(cx, |tbl, cx| {
            tbl.delegate_mut().primary_key_cols = primary_keys;
            tbl.refresh(cx);
        });
        cx.notify();
    }

    fn restore_sort_indicator(&mut self, cx: &mut Context<Self>) {
        let order_by = self.order_by.clone();
        self.table_state.update(cx, |tbl, cx| {
            let del = tbl.delegate_mut();
            del.sort_col = order_by.and_then(|(name, asc)| {
                let ix = del.columns.iter().position(|c| *c == name)?;
                Some((ix, if asc { ColumnSort::Ascending } else { ColumnSort::Descending }))
            });
            tbl.refresh(cx);
        });
    }

    pub fn discard_staged(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.table_state.update(cx, |tbl, cx| {
            tbl.delegate_mut().discard_staged();
            tbl.refresh(cx);
        });
        self.preview_sql_open = false;
        self.inspect_again(window, cx);
        cx.notify();
    }

    fn grid_column_info(&self) -> Vec<DataGridColumnInfo> {
        self.column_metadata.as_deref().unwrap_or(&[]).iter().map(grid_column).collect()
    }

    fn primary_key_names(&self) -> Vec<String> {
        let columns = self.column_metadata.as_deref().unwrap_or(&[]);
        columns.iter().filter(|c| c.is_primary_key).map(|c| c.name.clone()).collect()
    }

    fn table_meta(&self) -> DataGridTableMeta {
        DataGridTableMeta {
            catalog: None,
            database: Some(self.database.clone()).filter(|d| !d.trim().is_empty()),
            schema: Some(self.schema.clone()).filter(|s| !s.trim().is_empty()),
            table_name: self.table.clone(),
            primary_keys: self.primary_key_names(),
            columns: Some(self.grid_column_info()),
        }
    }

    pub fn select_inspected_cell(&mut self, row_ix: usize, col_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_row_ix = row_ix;
        self.inspect(row_ix, col_ix, window, cx);
    }

    /// Shows a cell in the information pane, with its staged value if it has one.
    fn inspect(&mut self, row_ix: usize, col_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let inspected = self.table_state.read(cx).delegate().inspect_cell(row_ix, col_ix);
        self.cell_edit_kind = sync_inspector_editors(
            inspected.as_ref(),
            &self.cell_edit_input,
            &self.cell_json_editor,
            &self.cell_text_editor,
            window,
            cx,
        );
        self.inspected = inspected;
        cx.notify();
    }

    /// Starts editing a cell in place. Booleans toggle; binary and multi-line values
    /// open the information pane, because a one-line input would alter them.
    pub fn begin_cell_edit(&mut self, row: usize, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.loading {
            return;
        }
        let (value, col_type) = {
            let del = self.table_state.read(cx).delegate();
            if del.deleted_rows.contains(&row) || row >= del.rows.len() || col >= del.columns.len() {
                return;
            }
            (del.effective_value(row, col).clone(), del.column_types.get(col).cloned().unwrap_or_default())
        };
        if is_boolean_sql_type(&col_type) && (value.is_null() || boolean_cell(&col_type, &value).is_some()) {
            let next = boolean_cell(&col_type, &value) != Some(true);
            self.stage_value(row, col, serde_json::Value::Bool(next), window, cx);
            return;
        }
        let text = if value.is_null() { String::new() } else { format_cell_edit_value(&value) };
        if classify_cell_value(&col_type, &value) == CellValueKind::Binary || text.contains(['\n', '\r']) {
            if let Some(open) = self.on_open_details.clone() {
                window.defer(cx, move |window, cx| open(window, cx));
            }
            return;
        }

        let coord = CellCoord { row, col };
        self.edit_restore = self.table_state.read(cx).delegate().staged_edits.get(&coord).cloned();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
        // Every keystroke is staged at once, so Apply and close never miss an open editor.
        let sub = cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                let text = input.read(cx).value().to_string();
                this.stage_value(row, col, staged_text_value(&col_type, text), window, cx);
            }
            InputEvent::PressEnter { .. } => this.end_cell_edit(CellEditEnd::Keep, window, cx),
            InputEvent::Blur => this.finish_blurred_edit(coord, window, cx),
            _ => {}
        });
        self.edit_subs = vec![sub];
        let weak = cx.entity().downgrade();
        self.table_state.update(cx, |tbl, cx| {
            let del = tbl.delegate_mut();
            del.on_end_edit = Some(Rc::new(move |end, window, cx| {
                let _ = weak.update(cx, |grid, cx| grid.end_cell_edit(end, window, cx));
            }));
            del.editing = Some((coord, input.clone()));
            cx.notify();
        });
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    fn stage_value(
        &mut self,
        row: usize,
        col: usize,
        value: serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.table_state.update(cx, |tbl, cx| {
            tbl.delegate_mut().stage_cell(row, col, value);
            cx.notify();
        });
        self.inspect_again(window, cx);
        cx.notify();
    }

    /// The value in the information pane was staged or discarded elsewhere. An old one there
    /// would replace the new one with the next click on "Stage".
    fn inspect_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((row, col)) = self.inspected.as_ref().map(|cell| (cell.row_ix, cell.col_ix)) {
            self.inspect(row, col, window, cx);
        }
    }

    /// Arrow keys go from cell to cell, not from column to column, once there is a cell to start from.
    /// Shows the loaded rows as columns.
    pub fn show_transposed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let turned = self.table_state.read(cx).delegate().whole_block().transposed();
        let mut delegate = GridTableDelegate::from_result(&turned.into_result());
        delegate.frozen_columns = 1;
        delegate.database = Some(self.db_type);
        delegate.plain_menu = true;
        delegate.show_row_numbers = false;
        self.transposed = Some(selection::new_table(delegate, window, cx));
        self.display_mode = TableDisplayMode::Transposed;
        cx.notify();
    }

    pub fn select_first_cell(&mut self, cx: &mut Context<Self>) {
        self.table_state.update(cx, |table, cx| {
            if table.selected_cell().is_none() && table.selected_row().is_none() && !table.delegate().rows.is_empty() {
                // The first column can have the numbers of the rows.
                let first = usize::from(table.delegate().data_col_ix(0).is_none());
                table.set_selected_cell(0, first, cx);
            }
        });
    }

    /// The cell the keyboard acts on: the selected one, or the first of the selected row.
    fn keyboard_cell(&self, cx: &App) -> Option<CellCoord> {
        let table = self.table_state.read(cx);
        if let Some((row, col)) = table.selected_cell() {
            // The gutter with the row numbers stands for the first column.
            let del = table.delegate();
            return Some(CellCoord { row, col: del.data_col_ix(col).unwrap_or_else(|| del.actual_col(0)) });
        }
        table.selected_row().map(|row| CellCoord { row, col: table.delegate().actual_col(0) })
    }

    /// A value for the clipboard. NULL becomes empty text: the clipboard has no other way to say it.
    fn cell_text(&self, row: usize, col: usize, cx: &App) -> String {
        match self.table_state.read(cx).delegate().effective_value(row, col) {
            serde_json::Value::Null => String::new(),
            value => format_cell_edit_value(value),
        }
    }

    /// The selected cell, range, or row with its visible columns, for the clipboard.
    pub fn copy_selection(&self, cx: &App) -> Option<String> {
        selection::selected_text(self.table_state.read(cx))
    }

    /// Stages tab-separated `text` from the selected cell to the right and down, adding
    /// rows below the last one. Either every value is staged or, with an error, none.
    pub fn paste(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<usize, String> {
        if self.read_only {
            return Err("This table can only be read.".into());
        }
        let block = self.table_state.read(cx).delegate().block();
        let corner = block.and_then(|(rows, columns)| Some(CellCoord { row: *rows.start(), col: *columns.first()? }));
        let start = corner.or(self.keyboard_cell(cx)).ok_or("Select the cell where the first value goes.")?;
        let cells = parse_clipboard(text);
        let del = self.table_state.read(cx).delegate();
        let columns: Vec<_> = del.visible_col_indices().into_iter().skip_while(|col| *col != start.col).collect();
        let width = cells.iter().map(Vec::len).max().unwrap_or(0);
        if width > columns.len() {
            return Err(format!("The clipboard holds {width} columns, but only {} fit here.", columns.len()));
        }
        let column_type = |col: usize| del.column_types.get(col).map_or("", String::as_str);
        if let Some(col) = columns[..width]
            .iter()
            .find(|col| classify_cell_value(column_type(**col), &"".into()) == CellValueKind::Binary)
        {
            return Err(format!("{} holds binary data, which cannot be pasted as text.", del.columns[*col]));
        }
        if (start.row..start.row + cells.len()).any(|row| del.deleted_rows.contains(&row)) {
            return Err("A row in the way is marked for deletion.".into());
        }
        let mut staged = Vec::new();
        for (down, line) in cells.into_iter().enumerate() {
            for (value, col) in line.into_iter().zip(&columns) {
                staged.push((start.row + down, *col, staged_text_value(column_type(*col), value)));
            }
        }
        let count = staged.len();
        self.table_state.update(cx, |table, cx| {
            let del = table.delegate_mut();
            for (row, col, value) in staged {
                while row >= del.rows.len() {
                    del.add_blank_row();
                }
                del.stage_cell(row, col, value);
            }
            table.refresh(cx);
        });
        self.inspect_again(window, cx);
        cx.notify();
        Ok(count)
    }

    /// Copy, paste and the cell menu (Shift+F10). While a cell is edited, its input handles its keys itself.
    fn on_cell_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.key == "f10" && key.modifiers.shift && !self.loading {
            let table = self.table_state.read(cx);
            let del = table.delegate();
            let cell = table.selected_cell().and_then(|(row, col)| Some((row, del.data_col_ix(col)?)));
            if let Some((row, col)) = cell.filter(|_| del.editing.is_none()) {
                self.open_cell_menu(row, col, window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if matches!(key.key.as_str(), "enter" | "f2") && !key.modifiers.modified() {
            let table = self.table_state.read(cx);
            let del = table.delegate();
            let cell = table.selected_cell().and_then(|(row, col)| Some((row, del.data_col_ix(col)?)));
            if let Some((row, col)) = cell.filter(|_| del.editing.is_none()) {
                self.begin_cell_edit(row, col, window, cx);
                cx.stop_propagation();
            }
            return;
        }
        let table = self.table_state.clone();
        if !self.loading && selection::handle_key(&table, event, window, cx) {
            cx.stop_propagation();
            return;
        }
        if !key.modifiers.secondary(cx) || key.modifiers.shift || key.modifiers.alt || self.loading {
            return;
        }
        if self.table_state.read(cx).delegate().editing.is_some() {
            return;
        }
        match key.key.as_str() {
            "v" => {
                let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else { return };
                if let Err(problem) = self.paste(&text, window, cx) {
                    toast(window, cx, Status::Warning, "Nothing was pasted", Some(problem.into()));
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn end_cell_edit(&mut self, end: CellEditEnd, window: &mut Window, cx: &mut Context<Self>) {
        let restore = self.edit_restore.take();
        self.edit_subs.clear();
        let next = self.table_state.update(cx, |tbl, cx| {
            let del = tbl.delegate_mut();
            let (coord, _) = del.editing.take()?;
            if end == CellEditEnd::Revert {
                match restore {
                    Some(value) => del.staged_edits.insert(coord, value),
                    None => del.staged_edits.remove(&coord),
                };
            }
            let visible = del.visible_col_indices();
            let next = visible.iter().position(|c| *c == coord.col).and_then(|at| visible.get(at + 1)).copied();
            cx.notify();
            Some((coord, next))
        });
        let Some((coord, next)) = next else { return };
        self.table_state.read(cx).focus_handle(cx).focus(window, cx);
        match next {
            Some(col) if end == CellEditEnd::KeepAndMoveRight => {
                self.select_inspected_cell(coord.row, col, window, cx);
                self.begin_cell_edit(coord.row, col, window, cx);
            }
            _ => self.select_inspected_cell(coord.row, coord.col, window, cx),
        }
    }

    /// Clicking elsewhere keeps the typed value and leaves focus where the user put it.
    fn finish_blurred_edit(&mut self, coord: CellCoord, window: &mut Window, cx: &mut Context<Self>) {
        // Another window in front also blurs the input; the edit then continues.
        if !window.is_window_active() {
            return;
        }
        self.table_state.update(cx, |tbl, cx| {
            let del = tbl.delegate_mut();
            if del.editing.as_ref().is_some_and(|(at, _)| *at == coord) {
                del.editing = None;
                cx.notify();
            }
        });
        self.edit_restore = None;
        cx.notify();
    }

    pub fn preview_select_sql(&self, cx: &App) -> String {
        let where_clause = self.effective_where_clause(cx);
        build_table_page_sql(&TablePageQuery {
            db_type: Some(self.db_type),
            driver_profile: self.driver_profile.clone(),
            database: self.database.clone(),
            schema: self.schema.clone(),
            table: self.table.clone(),
            where_clause: (!where_clause.trim().is_empty()).then_some(where_clause),
            order_by: self.order_by.clone(),
            primary_keys: self.primary_key_names(),
            limit: self.page_size,
            offset: self.page * self.page_size,
        })
    }

    pub fn set_result(&mut self, result: QueryResult, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = false;
        self.error = None;
        self.load_cancel = None;
        self.selected_row_ix = 0;
        self.execution_ms = result.execution_time_ms;
        self.refreshed_at = Some(chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string());
        self.show_page_number(window, cx);
        self.has_more = result.has_more || result.rows.len() >= self.page_size;
        self.table_state.update(cx, |tbl, cx| {
            tbl.delegate_mut().update_result(&result);
            tbl.refresh(cx);
        });
        self.inspect(0, 0, window, cx);
    }

    /// The page to load next. It is read from its first row, wherever the one before was left.
    pub fn enter_page(&mut self, page: usize, cx: &mut Context<Self>) {
        self.page = page;
        self.table_state.update(cx, |table, cx| table.scroll_to_row(0, cx));
    }

    pub fn show_page_number(&self, window: &mut Window, cx: &mut Context<Self>) {
        let text = (self.page + 1).to_string();
        self.page_input.update(cx, |input, cx| input.set_value(text, window, cx));
    }

    /// Whether the catalog says that nothing identifies a single row of this table.
    pub fn lacks_primary_key(&self) -> bool {
        self.column_metadata
            .as_ref()
            .is_ok_and(|columns| !columns.is_empty() && !columns.iter().any(|c| c.is_primary_key))
    }

    pub fn persistence_table_key(&self) -> String {
        if self.schema.is_empty() {
            format!("{}:{}:{}", self.connection_id, self.database, self.table)
        } else {
            format!("{}:{}:{}.{}", self.connection_id, self.database, self.schema, self.table)
        }
    }

    pub fn staged_count(&self, cx: &App) -> usize {
        let del = self.table_state.read(cx).delegate();
        del.staged_edits.len() + del.deleted_rows.len() + del.inserted_row_indices.len()
    }

    /// The selection, or the loaded rows, as statements for this table.
    pub fn insert_statements(&self, cx: &App) -> String {
        let block = self.table_state.read(cx).delegate().block_in_use();
        build_data_grid_copy_insert_statement(DataGridCopyInsertStatementOptions {
            database_type: Some(self.db_type),
            identifier_quote: None,
            compatibility_mode: None,
            table_meta: Some(self.table_meta()),
            column_types: Some(block.types.into_iter().map(|t| Some(t).filter(|t| !t.is_empty())).collect()),
            columns: block.columns,
            source_columns: None,
            rows: block.rows,
            primary_key_mode: DataGridPrimaryKeyMode::Include,
            include_computed_columns: false,
            include_database_name: false,
            insert_mode: DataGridCopyInsertMode::RowByRow,
            spatial_columns: None,
            spatial_values: None,
        })
        .unwrap_or_default()
    }

    /// Turns the pending changes into DBX's guarded save: validated statements that
    /// address rows by primary key, or by every comparable column plus a row-count
    /// guard when the table has none.
    pub fn prepare_save(&self, cx: &App) -> DataGridSavePreparation {
        if let Err(error) = &self.column_metadata {
            return DataGridSavePreparation {
                validation_error: Some(format!(
                    "Rows cannot be identified safely because the table structure is unavailable: {error}"
                )),
                statements: Vec::new(),
                rollback_statements: Vec::new(),
                execution_schema: None,
                keyless_guards: Vec::new(),
                bound_statements: Vec::new(),
                rollback_guards: Vec::new(),
                rollback_expected_affected_rows: None,
                rollback_unavailable_reason: None,
                rollback_bound_statements: Vec::new(),
            };
        }
        let del = self.table_state.read(cx).delegate();
        let mut dirty: BTreeMap<usize, Vec<(usize, serde_json::Value)>> = BTreeMap::new();
        for (coord, value) in &del.staged_edits {
            if !del.deleted_rows.contains(&coord.row) && !del.inserted_row_indices.contains(&coord.row) {
                dirty.entry(coord.row).or_default().push((coord.col, value.clone()));
            }
        }
        for changes in dirty.values_mut() {
            changes.sort_by_key(|(col, _)| *col);
        }
        let mut deleted: Vec<usize> =
            del.deleted_rows.iter().copied().filter(|row| !del.inserted_row_indices.contains(row)).collect();
        deleted.sort_unstable();
        let mut inserted: Vec<usize> =
            del.inserted_row_indices.iter().copied().filter(|row| !del.deleted_rows.contains(row)).collect();
        inserted.sort_unstable();
        let new_rows = inserted
            .into_iter()
            .filter(|row| del.staged_edits.keys().any(|coord| coord.row == *row))
            .map(|row| (0..del.columns.len()).map(|col| del.effective_value(row, col).clone()).collect())
            .collect();

        prepare_data_grid_save_for_driver_profile(
            DataGridSaveStatementOptions {
                database_type: Some(self.db_type),
                identifier_quote: None,
                compatibility_mode: None,
                server_version: None,
                table_meta: self.table_meta(),
                columns: del.columns.clone(),
                source_columns: None,
                rows: del.rows_to_find(dirty.keys().chain(&deleted).copied()),
                dirty_rows: dirty.into_iter().collect(),
                deleted_rows: deleted,
                new_rows,
                include_database_name: false,
            },
            self.driver_profile.as_deref(),
        )
    }

    /// The statements a commit would run, or the reason it would be refused.
    pub fn staged_sql_preview(&self, cx: &App) -> String {
        let save = self.prepare_save(cx);
        save.validation_error.unwrap_or_else(|| save.statements.join("\n"))
    }
}

/// Dense rows, close to the reference application's data grid.
pub const GRID_ROW_SIZE: gpui_kit::component::Size = gpui_kit::component::Size::Size(px(22.0));

pub struct DataGridCallbacks {
    pub on_reload: crate::features::UiFn,
    pub on_go_to_page: crate::features::UiFn1<PageTarget>,
    pub on_apply_edits: crate::features::UiFn,
    pub on_load_structure: crate::features::UiFn,
    pub on_apply_ddl: crate::features::UiFn1<Vec<String>>,
    pub on_inspect_toggle: crate::features::UiFn,
    pub on_open_inspector: crate::features::UiFn,
    pub on_save_column_widths: crate::features::UiFn2<String, HashMap<String, f32>>,
}

#[allow(clippy::too_many_lines)]
pub fn render_data_grid_view(
    grid: &Entity<DataGridViewState>,
    callbacks: DataGridCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let space = tokens.spacing;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let state = grid.read(cx);
    let staged_count = state.staged_count(cx);
    let cols = state.table_state.read(cx).delegate().columns.clone();
    let col_types = state.table_state.read(cx).delegate().column_types.clone();
    let pks = state.table_state.read(cx).delegate().primary_key_cols.clone();
    let row_count = state.table_state.read(cx).delegate().rows.len();

    let on_reload = callbacks.on_reload.clone();
    let on_go_to = callbacks.on_go_to_page.clone();
    let on_apply = callbacks.on_apply_edits.clone();
    let on_apply_foot = callbacks.on_apply_edits.clone();
    let on_reload_foot = callbacks.on_reload.clone();
    let on_load_struct = callbacks.on_load_structure.clone();
    let on_apply_ddl = callbacks.on_apply_ddl.clone();
    let on_open_inspector = callbacks.on_open_inspector.clone();
    let on_save_widths = callbacks.on_save_column_widths.clone();
    let _ = callbacks.on_inspect_toggle;

    // Collapsible Navicat Multi-Row Filter Builder
    let filters_panel: Option<AnyElement> = if state.filters_open {
        let mut panel = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(4.0))
            .px(px(space.sm))
            .py(px(6.0))
            .bg(c.surface.hsla())
            .border_b_1()
            .border_color(c.separator.hsla());

        for (r_ix, frow) in state.filter_rows.iter().enumerate() {
            let col_label = cols.get(frow.column_ix).cloned().unwrap_or_else(|| "Column".into());
            let op_label = FILTER_OPERATORS.get(frow.operator_ix).copied().unwrap_or("=");
            let needs_val = !matches!(op_label, "IS NULL" | "IS NOT NULL");

            let grid_chk = grid.clone();
            let grid_col = grid.clone();
            let grid_op = grid.clone();
            let grid_rem = grid.clone();
            let grid_add = grid.clone();
            let on_rel_row = on_reload.clone();
            let cols_menu = cols.clone();

            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        IconButton::new(
                            ("flt-en", r_ix),
                            if frow.enabled { IconName::SquareCheck } else { IconName::Square },
                            "Toggle filter condition",
                        )
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .on_click(move |_, _, cx| {
                            grid_chk.update(cx, |g, cx| {
                                if let Some(r) = g.filter_rows.get_mut(r_ix) {
                                    r.enabled = !r.enabled;
                                }
                                cx.notify();
                            });
                        }),
                    )
                    .child(div().w(px(136.0)).flex_shrink_0().child(MenuButton::new(
                        ("flt-col-menu", r_ix),
                        Button::new(("flt-col-btn", r_ix), col_label).tonal().small(),
                        move |mut menu, _, _| {
                            for (c_ix, cname) in cols_menu.iter().enumerate() {
                                let g_c = grid_col.clone();
                                menu = menu.item(PopupMenuItem::new(cname.clone()).on_click(move |_, _, cx| {
                                    g_c.update(cx, |g, cx| {
                                        if let Some(r) = g.filter_rows.get_mut(r_ix) {
                                            r.column_ix = c_ix;
                                        }
                                        cx.notify();
                                    });
                                }));
                            }
                            menu
                        },
                    )))
                    .child(div().w(px(110.0)).flex_shrink_0().child(MenuButton::new(
                        ("flt-op-menu", r_ix),
                        Button::new(("flt-op-btn", r_ix), op_label).tonal().small(),
                        move |mut menu, _, _| {
                            for (o_ix, op) in FILTER_OPERATORS.iter().enumerate() {
                                let g_c = grid_op.clone();
                                menu = menu.item(PopupMenuItem::new(*op).on_click(move |_, _, cx| {
                                    g_c.update(cx, |g, cx| {
                                        if let Some(r) = g.filter_rows.get_mut(r_ix) {
                                            r.operator_ix = o_ix;
                                        }
                                        cx.notify();
                                    });
                                }));
                            }
                            menu
                        },
                    )))
                    .child(div().flex_1().min_w_0().child(control_sized(
                        Input::new(&frow.value_input).disabled(!needs_val),
                        ControlSize::Small,
                        cx,
                    )))
                    .child(
                        Button::new(("flt-apply-row", r_ix), "Apply")
                            .tonal()
                            .small()
                            .on_click(move |_, w, cx| on_rel_row(w, cx)),
                    )
                    .child(
                        IconButton::new(("flt-rem", r_ix), IconName::Minus, "Remove condition")
                            .small()
                            .variant(ButtonVariant::Ghost)
                            .on_click(move |_, w, cx| {
                                grid_rem.update(cx, |g, cx| g.remove_filter_row(r_ix, w, cx));
                            }),
                    )
                    .child(
                        IconButton::new(("flt-add", r_ix), IconName::Plus, "Add condition")
                            .small()
                            .variant(ButtonVariant::Ghost)
                            .on_click(move |_, w, cx| {
                                grid_add.update(cx, |g, cx| g.add_filter_row(w, cx));
                            }),
                    ),
            );
        }

        let grid_clear = grid.clone();
        let on_rel_all = on_reload.clone();
        let on_rel_clr = on_reload.clone();
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .pt(px(2.0))
                .child(div().flex_1().min_w_0().child(control_sized(
                    Input::new(&state.filter_input).prefix(Text::caption("WHERE").tone(Tone::Tertiary)).cleanable(true),
                    ControlSize::Small,
                    cx,
                )))
                .child(Button::new("grid-flt-clear", "Clear").ghost().small().on_click(move |_, w, cx| {
                    grid_clear.update(cx, |g, cx| g.clear_filters(w, cx));
                    on_rel_clr(w, cx);
                }))
                .child(
                    Button::new("grid-flt-apply-all", "Apply All")
                        .primary()
                        .small()
                        .loading(state.loading)
                        .on_click(move |_, w, cx| on_rel_all(w, cx)),
                ),
        );
        Some(panel.into_any_element())
    } else {
        None
    };

    let staged_banner: Option<AnyElement> = if staged_count > 0 {
        let grid_discard = grid.clone();
        let label = format!("{staged_count} staged change(s)");
        Some(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .gap(px(space.sm))
                .px(px(space.sm))
                .py(px(4.0))
                .bg(c.warning.subtle.hsla())
                .border_b_1()
                .border_color(c.separator.hsla())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(Badge::new("Staged").status(Status::Warning))
                        .child(Text::new(label).role(TextRole::Caption)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(Button::new("grid-preview-sql", "SQL").ghost().small().on_click({
                            let grid_c = grid.clone();
                            move |_, _, cx| {
                                grid_c.update(cx, |g, cx| {
                                    g.preview_sql_open = !g.preview_sql_open;
                                    cx.notify();
                                });
                            }
                        }))
                        .child(Button::new("grid-discard", "Discard").ghost().small().on_click(move |_, window, cx| {
                            grid_discard.update(cx, |g, cx| {
                                g.discard_staged(window, cx);
                            });
                        }))
                        .child(
                            Button::new("grid-apply", "Commit")
                                .primary()
                                .small()
                                .shortcut(crate::platform::shortcut_text("S"))
                                .disabled(state.read_only)
                                .on_click(move |_, window, cx| on_apply(window, cx)),
                        ),
                )
                .into_any_element(),
        )
    } else {
        None
    };

    let col_strip: Option<AnyElement> = if state.column_picker_open {
        let hidden = state.table_state.read(cx).delegate().hidden_columns.clone();
        let table_key = state.persistence_table_key();
        let mut bar = div()
            .flex()
            .flex_wrap()
            .flex_shrink_0()
            .items_center()
            .gap(px(4.0))
            .px(px(space.sm))
            .py(px(4.0))
            .bg(c.surface.hsla())
            .border_b_1()
            .border_color(c.separator.hsla());
        for (ix, name) in cols.iter().cloned().enumerate() {
            let is_vis = !hidden.contains(&ix);
            let grid_c = grid.clone();
            bar = bar.child(
                Button::new(("col-vis", ix), name).small().when_else(is_vis, |b| b.tonal(), |b| b.ghost()).on_click(
                    move |_, _, cx| {
                        grid_c.update(cx, |g, cx| {
                            g.table_state.update(cx, |tbl, cx| {
                                let hidden = &mut tbl.delegate_mut().hidden_columns;
                                if !hidden.remove(&ix) {
                                    hidden.insert(ix);
                                }
                                tbl.refresh(cx);
                            });
                            cx.notify();
                        });
                    },
                ),
            );
        }
        let grid_reset = grid.clone();
        let on_save_w = on_save_widths.clone();
        bar = bar.child(Button::new("col-reset-widths", "Reset Widths").ghost().small().on_click(
            move |_, window, cx| {
                grid_reset.update(cx, |g, cx| {
                    g.table_state.update(cx, |tbl, cx| {
                        tbl.delegate_mut().reset_column_widths();
                        tbl.refresh(cx);
                    });
                    cx.notify();
                });
                on_save_w(table_key.clone(), HashMap::new(), window, cx);
            },
        ));
        Some(bar.into_any_element())
    } else {
        None
    };

    let sql_preview_banner: Option<AnyElement> = if state.preview_sql_open && staged_count > 0 {
        let preview = state.staged_sql_preview(cx);
        Some(
            div()
                .flex_shrink_0()
                .p(px(space.sm))
                .bg(c.code_background.hsla())
                .border_b_1()
                .border_color(c.border.hsla())
                .font_family(cx.prism().mono_font())
                .text_size(px(tokens.typography.mono.size))
                .child(audited_text(div().text_color(c.text.hsla()), preview))
                .into_any_element(),
        )
    } else {
        None
    };

    // Main content: Grid View | Form View / Structure / Index (+ optional bottom inline DDL)
    let main_body: AnyElement = match state.view_mode {
        TableViewMode::Data if state.display_mode == TableDisplayMode::Form => {
            render_form_view_body(grid, &pal, &c, cx)
        }
        TableViewMode::Data
            if let (TableDisplayMode::Transposed, Some(table)) = (state.display_mode, &state.transposed) =>
        {
            div().flex_1().min_h_0().child(selection::render_result_table(table)).into_any_element()
        }
        TableViewMode::Data => div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .on_key_down({
                let grid = grid.clone();
                move |event, window, cx| grid.update(cx, |grid, cx| grid.on_cell_key(event, window, cx))
            })
            .child(
                DataTable::new(&state.table_state)
                    .with_size(GRID_ROW_SIZE)
                    .header_row_height(px(36.0))
                    .stripe(true)
                    .bordered(true),
            )
            .children(state.cell_menu.as_ref().map(CellMenu::render))
            .into_any_element(),
        TableViewMode::Structure => render_inline_structure_view(
            state.structure_state.as_ref(),
            &cols,
            &col_types,
            &pks,
            state.read_only,
            state.ddl_preview_open,
            &state.ddl_editor,
            &on_apply_ddl,
            cx,
        ),
        TableViewMode::Index => {
            render_inline_indexes_view(state.structure_state.as_ref(), state.ddl_preview_open, &state.ddl_editor, cx)
        }
    };

    let page_sizes = [100usize, 200, 500, 1000];
    let selected_size_ix = page_sizes.iter().position(|&s| s == state.page_size).unwrap_or(1);

    let export_menu = MenuButton::new(
        "grid-export-menu",
        IconButton::new("grid-export-btn", IconName::Copy, "Copy the selection or the page as…")
            .small()
            .variant(ButtonVariant::Ghost),
        {
            let grid = grid.clone();
            move |menu, _, _| {
                let block = grid.clone();
                let menu = selection::copy_items(menu, move |cx| {
                    block.read(cx).table_state.read(cx).delegate().block_in_use()
                });
                let grid = grid.clone();
                menu.item(PopupMenuItem::new("INSERT Statements").on_click(move |_, window, cx| {
                    let sql = grid.read(cx).insert_statements(cx);
                    cx.write_to_clipboard(ClipboardItem::new_string(sql));
                    toast(window, cx, Status::Info, "Copied INSERT statements", None);
                }))
            }
        },
    );

    let view_mode_ix = match state.view_mode {
        TableViewMode::Data => 0,
        TableViewMode::Structure => 1,
        TableViewMode::Index => 2,
    };
    let has_active_filter = !state.effective_where_clause(cx).is_empty();

    let status_summary: SharedString = match state.view_mode {
        TableViewMode::Data => format!("{row_count} rows · {} ms", state.execution_ms).into(),
        TableViewMode::Structure => format!("{} cols", cols.len()).into(),
        TableViewMode::Index => {
            let idx_count = state.structure_state.as_ref().map(|s| s.read(cx).indexes.len()).unwrap_or(0);
            format!("{idx_count} indexes").into()
        }
    };

    let preview_sql = state.preview_select_sql(cx);
    let mono_font = cx.prism().mono_font();
    let is_ro = state.read_only;

    let footer = div()
        .id("navicat-grid-bottom-bar")
        .flex()
        // In a narrow pane the paging controls move to a second line instead of out of view.
        .flex_wrap()
        .flex_shrink_0()
        .items_center()
        .min_h(px(30.0))
        .px(px(space.xs))
        .gap_x(px(6.0))
        .bg(pal.toolbar_bg.hsla())
        .border_t_1()
        .border_color(pal.separator.hsla())
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(2.0))
                .when(state.view_mode == TableViewMode::Data, |d| {
                    let ge_add = grid.clone();
                    let ge_del = grid.clone();
                    let ge_disc = grid.clone();
                    let ge_ref = grid.clone();
                    let on_open_ins = on_open_inspector.clone();
                    let on_apply_f = on_apply_foot.clone();
                    let on_rel_f = on_reload_foot.clone();
                    d.child(disabled_dim(
                        is_ro,
                        IconButton::new(
                            "grid-foot-add-row",
                            IconName::Plus,
                            if is_ro { "Add Record (Read-only)" } else { "Add Record" },
                        )
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(is_ro)
                        .on_click(move |_, w, cx| {
                            ge_add.update(cx, |g, cx| {
                                let new_ix = g.table_state.update(cx, |tbl, cx| {
                                    let ix = tbl.delegate_mut().add_blank_row();
                                    tbl.refresh(cx);
                                    ix
                                });
                                g.select_inspected_cell(new_ix, 0, w, cx);
                            });
                            on_open_ins(w, cx);
                        }),
                    ))
                    .child(disabled_dim(
                        is_ro || row_count == 0,
                        IconButton::new(
                            "grid-foot-del-row",
                            IconName::Minus,
                            if is_ro { "Delete Record (Read-only)" } else { "Delete Selected Records" },
                        )
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(is_ro || row_count == 0)
                        .on_click(move |_, _, cx| {
                            ge_del.update(cx, |g, cx| {
                                let row_ix = g.selected_row_ix;
                                g.table_state.update(cx, |tbl, cx| {
                                    let del = tbl.delegate_mut();
                                    for row in del.selected_rows(row_ix) {
                                        if row < del.rows.len() && !del.deleted_rows.contains(&row) {
                                            del.deleted_rows.push(row);
                                        }
                                    }
                                    tbl.refresh(cx);
                                });
                                cx.notify();
                            });
                        }),
                    ))
                    .child(disabled_dim(
                        is_ro || staged_count == 0,
                        IconButton::new(
                            "grid-foot-commit",
                            IconName::Check,
                            if is_ro {
                                "Apply Changes (Read-only)".to_string()
                            } else {
                                format!("Apply Changes ({})", crate::platform::shortcut_text("S"))
                            },
                        )
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(is_ro || staged_count == 0)
                        .on_click(move |_, w, cx| on_apply_f(w, cx)),
                    ))
                    .child(disabled_dim(
                        staged_count == 0,
                        IconButton::new("grid-foot-discard", IconName::X, "Discard Changes")
                            .small()
                            .variant(ButtonVariant::Ghost)
                            .disabled(staged_count == 0)
                            .on_click(move |_, window, cx| {
                                ge_disc.update(cx, |g, cx| {
                                    g.discard_staged(window, cx);
                                });
                            }),
                    ))
                    .child(
                        IconButton::new("grid-foot-refresh", IconName::RefreshCw, "Refresh Data")
                            .small()
                            .variant(ButtonVariant::Ghost)
                            .on_click(move |_, w, cx| {
                                let _ = &ge_ref;
                                on_rel_f(w, cx);
                            }),
                    )
                    .when(state.lacks_primary_key(), |d| {
                        d.child(
                            IconButton::new(
                                "grid-no-key",
                                IconName::TriangleAlert,
                                "No primary key: rows may repeat or be missing between pages, and an edit is matched on every column",
                            )
                            .small()
                            .variant(ButtonVariant::Ghost),
                        )
                    })
                    .child(div().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(pal.separator.hsla()))
                })
                .child(
                    SegmentedControl::new("grid-mode-tabs")
                        .option("Data")
                        .option("Struct")
                        .option("Index")
                        .selected(view_mode_ix)
                        .on_select({
                            let ge = grid.clone();
                            let on_ls = on_load_struct.clone();
                            move |ix, w, cx| {
                                let next_mode = match ix {
                                    1 => TableViewMode::Structure,
                                    2 => TableViewMode::Index,
                                    _ => TableViewMode::Data,
                                };
                                let needs_load = ge.update(cx, |g, cx| {
                                    g.view_mode = next_mode;
                                    cx.notify();
                                    next_mode != TableViewMode::Data && g.structure_state.is_none()
                                });
                                if needs_load {
                                    on_ls(w, cx);
                                }
                            }
                        }),
                )
                .when(state.view_mode != TableViewMode::Data, |d| {
                    let ge = grid.clone();
                    d.child(
                        Button::new("grid-ddl-btn", "DDL")
                            .small()
                            .when_else(state.ddl_preview_open, |b| b.tonal(), |b| b.ghost())
                            .on_click(move |_, _, cx| {
                                ge.update(cx, |g, cx| {
                                    g.ddl_preview_open = !g.ddl_preview_open;
                                    cx.notify();
                                });
                            }),
                    )
                }),
        )
        .child(div().flex_1().min_w_0().overflow_hidden().flex().justify_center().px(px(2.0)).child(audited_text(
            div().font_family(mono_font).text_size(px(11.0)).text_color(c.text_secondary.hsla()).truncate(),
            match state.view_mode {
                TableViewMode::Data => {
                    state.table_state.read(cx).delegate().summary().map_or(preview_sql, |summary| summary.to_string())
                }
                _ => status_summary.to_string(),
            },
        )))
        .child(
            div()
                .ml_auto()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(2.0))
                .child(
                    IconButton::new("grid-filters-toggle", IconName::SlidersHorizontal, "Filter & Sort")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .selected(state.filters_open || has_active_filter)
                        .on_click({
                            let ge = grid.clone();
                            move |_, _, cx| {
                                ge.update(cx, |g, cx| {
                                    g.filters_open = !g.filters_open;
                                    cx.notify();
                                });
                            }
                        }),
                )
                .child(
                    IconButton::new("grid-cols-toggle", IconName::Columns3, "Show / Hide Columns")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .selected(state.column_picker_open)
                        .on_click({
                            let grid_c = grid.clone();
                            move |_, _, cx| {
                                grid_c.update(cx, |g, cx| {
                                    g.column_picker_open = !g.column_picker_open;
                                    cx.notify();
                                });
                            }
                        }),
                )
                .child(export_menu)
                .when(state.view_mode == TableViewMode::Data, |d| {
                    let ge_gv = grid.clone();
                    let ge_fv = grid.clone();
                    let step = |id, icon, label, target: PageTarget, enabled: bool| {
                        let go = on_go_to.clone();
                        IconButton::new(id, icon, label)
                            .small()
                            .variant(ButtonVariant::Ghost)
                            .disabled(!enabled || state.loading)
                            .on_click(move |_, window, cx| go(target, window, cx))
                    };
                    let back = state.page > 0;
                    d.child(step("grid-first", IconName::ChevronsLeft, "First page", PageTarget::First, back))
                        .child(step(
                            "grid-prev",
                            IconName::ChevronLeft,
                            "Previous page",
                            PageTarget::Page(state.page.saturating_sub(1)),
                            back,
                        ))
                        .child(div().w(px(44.0)).flex_shrink_0().child(control_sized(
                            Input::new(&state.page_input),
                            ControlSize::Small,
                            cx,
                        )))
                        .child(step(
                            "grid-next",
                            IconName::ChevronRight,
                            "Next page",
                            PageTarget::Page(state.page + 1),
                            state.has_more,
                        ))
                        .child(step(
                            "grid-last",
                            IconName::ChevronsRight,
                            "Last page (counts the rows)",
                            PageTarget::Last,
                            state.has_more,
                        ))
                    .child(
                        Picker::new("grid-page-size-picker", "Limit")
                            .size(ControlSize::Small)
                            .value_only()
                            .options(["100", "200", "500", "1k"])
                            .selected(selected_size_ix)
                            .on_select({
                                let grid_c = grid.clone();
                                let on_reload = callbacks.on_reload.clone();
                                move |ix, window, cx| {
                                    let size = page_sizes[ix];
                                    grid_c.update(cx, |g, _| {
                                        g.page_size = size;
                                        g.page = 0;
                                    });
                                    on_reload(window, cx);
                                }
                            }),
                    )
                    .child(div().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(pal.separator.hsla()))
                    .child(
                        div()
                            .id("grid-view-mode-btn")
                            .cursor_pointer()
                            .size(px(22.0))
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(if state.display_mode == TableDisplayMode::Grid {
                                pal.toolbar_btn_selected
                            } else {
                                Rgba::TRANSPARENT
                            }
                            .hsla())
                            .on_click(move |_, _, cx| {
                                ge_gv.update(cx, |g, cx| {
                                    g.display_mode = TableDisplayMode::Grid;
                                    cx.notify();
                                });
                            })
                            .child(NavIcon::new(NavIconKind::GridView).size(15.0)),
                    )
                    .child(
                        div()
                            .id("form-view-mode-btn")
                            .cursor_pointer()
                            .size(px(22.0))
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(if state.display_mode == TableDisplayMode::Form {
                                pal.toolbar_btn_selected
                            } else {
                                Rgba::TRANSPARENT
                            }
                            .hsla())
                            .on_click(move |_, _, cx| {
                                ge_fv.update(cx, |g, cx| {
                                    g.display_mode = TableDisplayMode::Form;
                                    cx.notify();
                                });
                            })
                            .child(NavIcon::new(NavIconKind::FormView).size(15.0)),
                    )
                    .child(
                        IconButton::new("transposed-view-btn", IconName::RotateCw, "Show Rows as Columns")
                            .small()
                            .variant(ButtonVariant::Ghost)
                            .selected(state.display_mode == TableDisplayMode::Transposed)
                            .on_click({
                                let grid = grid.clone();
                                move |_, window, cx| {
                                    grid.update(cx, |grid, cx| {
                                        if grid.display_mode == TableDisplayMode::Transposed {
                                            grid.display_mode = TableDisplayMode::Grid;
                                            cx.notify();
                                        } else {
                                            grid.show_transposed(window, cx);
                                        }
                                    });
                                }
                            }),
                    )
                }),
        );

    div()
        .id("data-grid-root")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .when_some(filters_panel, |d, p| d.child(p))
        .when_some(col_strip, |d, s| d.child(s))
        .when_some(staged_banner, |d, b| d.child(b))
        .when_some(sql_preview_banner, |d, b| d.child(b))
        .when(state.restored, |d| {
            let load = callbacks.on_reload.clone();
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(space.sm))
                    .p(px(space.sm))
                    .child(Text::caption("Restored from your last session. The connection has not been opened yet."))
                    .child(
                        Button::new("grid-load-restored", "Connect and Load")
                            .tonal()
                            .small()
                            .on_click(move |_, window, cx| load(window, cx)),
                    ),
            )
        })
        .when_some(state.error.clone(), |d, err| d.child(div().p(px(space.sm)).child(Banner::new(Status::Danger, err))))
        .child(main_body)
        .child(footer)
        .into_any_element()
}

fn render_form_view_body(
    grid: &Entity<DataGridViewState>,
    pal: &NavicatPalette,
    c: &prism_ui::tokens::SemanticColors,
    cx: &App,
) -> AnyElement {
    let st = grid.read(cx);
    let del = st.table_state.read(cx).delegate();
    let total = del.rows.len();
    let row_ix = if total == 0 { 0 } else { st.selected_row_ix.min(total - 1) };
    let cols = del.columns.clone();
    let col_types = del.column_types.clone();
    let pks = del.primary_key_cols.clone();
    let row_vals = del.rows.get(row_ix).cloned().unwrap_or_default();
    let mono = cx.prism().mono_font();

    let ge_first = grid.clone();
    let ge_prev = grid.clone();
    let ge_next = grid.clone();
    let ge_last = grid.clone();

    let header = div()
        .w_full()
        .h(px(30.0))
        .px(px(12.0))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .bg(pal.grid_header_bg.hsla())
        .border_b_1()
        .border_color(pal.separator.hsla())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    IconButton::new("fv-first", IconName::ChevronsLeft, "First Record")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(row_ix == 0 || total == 0)
                        .on_click(move |_, w, cx| {
                            ge_first.update(cx, |g, cx| g.select_inspected_cell(0, 0, w, cx));
                        }),
                )
                .child(
                    IconButton::new("fv-prev", IconName::ChevronLeft, "Previous Record")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(row_ix == 0 || total == 0)
                        .on_click(move |_, w, cx| {
                            ge_prev.update(cx, |g, cx| {
                                let prev = g.selected_row_ix.saturating_sub(1);
                                g.select_inspected_cell(prev, 0, w, cx);
                            });
                        }),
                )
                .child(Text::caption(if total == 0 {
                    "No records".to_string()
                } else {
                    format!("Record {} of {total}", row_ix + 1)
                }))
                .child(
                    IconButton::new("fv-next", IconName::ChevronRight, "Next Record")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(total == 0 || row_ix + 1 >= total)
                        .on_click(move |_, w, cx| {
                            ge_next.update(cx, |g, cx| {
                                let next = (g.selected_row_ix + 1).min(total.saturating_sub(1));
                                g.select_inspected_cell(next, 0, w, cx);
                            });
                        }),
                )
                .child(
                    IconButton::new("fv-last", IconName::ChevronsRight, "Last Record")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .disabled(total == 0 || row_ix + 1 >= total)
                        .on_click(move |_, w, cx| {
                            ge_last.update(cx, |g, cx| {
                                g.select_inspected_cell(total.saturating_sub(1), 0, w, cx);
                            });
                        }),
                ),
        )
        .child(
            Text::caption(if st.read_only {
                "Read-only · View only"
            } else {
                "Click any field to edit in Information Pane"
            })
            .tone(Tone::Secondary),
        );

    let mut form_scroll = div()
        .id("navicat-form-view-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(8.0));

    if total == 0 {
        form_scroll = form_scroll.child(EmptyState::new(IconName::LayoutList, "No records in current page"));
    } else {
        for (c_ix, col) in cols.into_iter().enumerate() {
            let dtype = col_types.get(c_ix).cloned().unwrap_or_default();
            let is_pk = pks.contains(&col);
            let raw = row_vals.get(c_ix).unwrap_or(&serde_json::Value::Null);
            let is_null = raw.is_null();
            let val_text = match boolean_cell(&dtype, raw) {
                Some(flag) => flag.to_string(),
                None => pretty_value(raw),
            };
            let copy_val = format_cell_edit_value(raw);
            let ge_cell = grid.clone();

            form_scroll = form_scroll.child(
                div()
                    .id(("fv-field", c_ix))
                    .cursor_pointer()
                    .on_click(move |_, w, cx| {
                        ge_cell.update(cx, |g, cx| g.select_inspected_cell(row_ix, c_ix, w, cx));
                    })
                    .w_full()
                    .max_w(px(760.0))
                    .flex()
                    .items_start()
                    .gap(px(12.0))
                    .pb(px(6.0))
                    .border_b_1()
                    .border_color(pal.separator.with_alpha(0.45).hsla())
                    .child(
                        div()
                            .w(px(190.0))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .when(is_pk, |d| d.child(NavIcon::new(NavIconKind::PrimaryKey).size(11.0)))
                                    .child(Text::caption(col).weight(prism_ui::tokens::Weight::SEMIBOLD).truncate()),
                            )
                            .child(audited_text(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(pal.grid_header_type.hsla()),
                                dtype,
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(4.0))
                            .bg(c.surface.hsla())
                            .border_1()
                            .border_color(pal.separator.hsla())
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(audited_text(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(mono.clone())
                                    .text_size(px(12.0))
                                    .text_color(if is_null { pal.null_text } else { c.text }.hsla()),
                                val_text,
                            ))
                            .child(
                                IconButton::new(("fv-cp", c_ix), IconName::Copy, "Copy value")
                                    .small()
                                    .variant(ButtonVariant::Ghost)
                                    .on_click(move |_, w, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(copy_val.clone()));
                                        toast(w, cx, Status::Info, "Value copied", None);
                                    }),
                            ),
                    ),
            );
        }
    }

    div()
        .id("navicat-form-view-body")
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(header)
        .child(form_scroll)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_inline_structure_view(
    struct_entity: Option<&Entity<TableStructureState>>,
    fallback_cols: &[String],
    fallback_types: &[String],
    fallback_pks: &HashSet<String>,
    read_only: bool,
    ddl_open: bool,
    ddl_editor: &Entity<EditorState>,
    on_apply_ddl: &crate::features::UiFn1<Vec<String>>,
    cx: &App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let mono = cx.prism().mono_font();
    let mut col_rows: Vec<(String, String, bool, String, bool)> = Vec::new();
    let mut pending_stmts = Vec::new();
    let mut active_ddl_editor = ddl_editor.clone();

    if let Some(se) = struct_entity {
        let st = se.read(cx);
        pending_stmts = st.pending_statements.clone();
        if !st.current_ddl.is_empty() {
            active_ddl_editor = st.preview_editor.clone();
        }
        for r in &st.columns {
            col_rows.push((
                r.col.name.clone(),
                r.col.data_type.clone(),
                r.col.is_nullable,
                r.col.default_value.clone(),
                r.col.is_primary_key,
            ));
        }
    }
    if col_rows.is_empty() {
        for (i, name) in fallback_cols.iter().enumerate() {
            let ty = fallback_types.get(i).cloned().unwrap_or_default();
            col_rows.push((name.clone(), ty, !fallback_pks.contains(name), String::new(), fallback_pks.contains(name)));
        }
    }

    let mut list = div().id("inline-struct-cols").flex_1().min_h_0().overflow_y_scrollbar().flex().flex_col();

    list = list.child(
        div()
            .flex()
            .items_center()
            .h(px(28.0))
            .px(px(10.0))
            .bg(c.surface_sunken.hsla())
            .border_b_1()
            .border_color(c.separator.hsla())
            .child(div().w(px(180.0)).child(Text::caption("column_name").weight(prism_ui::tokens::Weight::SEMIBOLD)))
            .child(div().w(px(140.0)).child(Text::caption("data_type").weight(prism_ui::tokens::Weight::SEMIBOLD)))
            .child(div().w(px(90.0)).child(Text::caption("is_nullable").weight(prism_ui::tokens::Weight::SEMIBOLD)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Text::caption("column_default").weight(prism_ui::tokens::Weight::SEMIBOLD)),
            ),
    );

    for (ix, (name, ty, nullable, default_v, is_pk)) in col_rows.into_iter().enumerate() {
        list = list.child(
            div()
                .flex()
                .items_center()
                .h(px(26.0))
                .px(px(10.0))
                .bg(if ix % 2 == 1 { c.surface_sunken.with_alpha(0.35) } else { Rgba::TRANSPARENT }.hsla())
                .border_b_1()
                .border_color(c.separator.with_alpha(0.45).hsla())
                .child(
                    div()
                        .w(px(180.0))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .min_w_0()
                        .when(is_pk, |d| d.child(Icon::new(IconName::KeyRound).size(11.0).color(c.warning.base)))
                        .child(Text::caption(name).weight(prism_ui::tokens::Weight::MEDIUM).truncate()),
                )
                .child(div().w(px(140.0)).child(audited_text(
                    div().font_family(mono.clone()).text_size(px(11.5)).text_color(c.accent_text.hsla()).truncate(),
                    ty,
                )))
                .child(
                    div().w(px(90.0)).child(Text::caption(if nullable { "YES" } else { "NO" }).tone(Tone::Secondary)),
                )
                .child(
                    div().flex_1().min_w_0().child(audited_text(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(11.5))
                            .text_color(if default_v.is_empty() { c.text_tertiary } else { c.text }.hsla())
                            .truncate(),
                        if default_v.is_empty() { "NULL".into() } else { default_v },
                    )),
                ),
        );
    }

    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .when(!pending_stmts.is_empty(), |d| {
            let on_app = on_apply_ddl.clone();
            let stmts = pending_stmts.clone();
            d.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(4.0))
                    .bg(c.warning.subtle.hsla())
                    .border_b_1()
                    .border_color(c.separator.hsla())
                    .child(Text::caption(format!("{} pending DDL change(s)", stmts.len())))
                    .child(
                        Button::new("inline-ddl-apply", "Apply DDL")
                            .primary()
                            .small()
                            .disabled(read_only)
                            .on_click(move |_, w, cx| on_app(stmts.clone(), w, cx)),
                    ),
            )
        })
        .child(list)
        .when(ddl_open, |d| {
            d.child(
                div()
                    .flex_shrink_0()
                    .h(px(172.0))
                    .border_t_1()
                    .border_color(c.separator.hsla())
                    .child(CodeEditor::new(&active_ddl_editor).readonly(true)),
            )
        })
        .into_any_element()
}

fn render_inline_indexes_view(
    struct_entity: Option<&Entity<TableStructureState>>,
    ddl_open: bool,
    ddl_editor: &Entity<EditorState>,
    cx: &App,
) -> AnyElement {
    let c = *cx.prism().colors();
    let mono = cx.prism().mono_font();
    let mut list = div().id("inline-indexes-list").flex_1().min_h_0().overflow_y_scrollbar().flex().flex_col();

    list = list.child(
        div()
            .flex()
            .items_center()
            .h(px(28.0))
            .px(px(10.0))
            .bg(c.surface_sunken.hsla())
            .border_b_1()
            .border_color(c.separator.hsla())
            .child(div().w(px(180.0)).child(Text::caption("index_name").weight(prism_ui::tokens::Weight::SEMIBOLD)))
            .child(div().w(px(160.0)).child(Text::caption("columns").weight(prism_ui::tokens::Weight::SEMIBOLD)))
            .child(div().flex_1().min_w_0().child(Text::caption("type").weight(prism_ui::tokens::Weight::SEMIBOLD))),
    );

    if let Some(se) = struct_entity {
        let st = se.read(cx);
        for (ix, idx) in st.indexes.iter().enumerate() {
            let kind = if idx.is_primary {
                "PRIMARY"
            } else if idx.is_unique {
                "UNIQUE"
            } else {
                "INDEX"
            };
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(26.0))
                    .px(px(10.0))
                    .bg(if ix % 2 == 1 { c.surface_sunken.with_alpha(0.35) } else { Rgba::TRANSPARENT }.hsla())
                    .border_b_1()
                    .border_color(c.separator.with_alpha(0.45).hsla())
                    .child(div().w(px(180.0)).child(Text::caption(idx.name.clone()).truncate()))
                    .child(div().w(px(160.0)).child(audited_text(
                        div().font_family(mono.clone()).text_size(px(11.5)).truncate(),
                        idx.columns.join(", "),
                    )))
                    .child(div().flex_1().min_w_0().child(Text::caption(kind).tone(Tone::Secondary))),
            );
        }
        if st.indexes.is_empty() {
            list = list.child(
                div().p(px(16.0)).child(Text::caption("No secondary indexes on this table.").tone(Tone::Tertiary)),
            );
        }
    } else {
        list = list.child(div().p(px(16.0)).child(Text::caption("Loading index metadata…").tone(Tone::Secondary)));
    }

    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(list)
        .when(ddl_open, |d| {
            d.child(
                div()
                    .flex_shrink_0()
                    .h(px(172.0))
                    .border_t_1()
                    .border_color(c.separator.hsla())
                    .child(CodeEditor::new(ddl_editor).readonly(true)),
            )
        })
        .into_any_element()
}

pub fn render_details_panel_body(
    grid: Option<&Entity<DataGridViewState>>,
    query_cell: Option<(&InspectedCell, &Entity<InputState>)>,
    cx: &App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let space = tokens.spacing;
    let mono = cx.prism().mono_font();
    let ty_mono = tokens.typography.mono;

    if let Some(grid_entity) = grid {
        let g = grid_entity.read(cx);
        let Some(cell) = g.inspected.clone() else {
            return div()
                .flex_1()
                .p(px(space.md))
                .child(
                    EmptyState::new(IconName::PanelRight, "No row selected")
                        .message("Click any row or cell to inspect its fields."),
                )
                .into_any_element();
        };

        let read_only = g.read_only;
        let search_query = g.details_search_query.trim().to_ascii_lowercase();
        let edit_kind = g.cell_edit_kind.clone();
        let edit_input = g.cell_edit_input.clone();
        let json_editor = g.cell_json_editor.clone();
        let text_editor = g.cell_text_editor.clone();
        let pks = g.table_state.read(cx).delegate().primary_key_cols.clone();
        let staged_map = g.table_state.read(cx).delegate().staged_edits.clone();

        let header = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.0))
            .px(px(space.sm))
            .py(px(6.0))
            .border_b_1()
            .border_color(c.separator.hsla())
            .child(
                div().flex_1().min_w_0().child(control_sized(
                    Input::new(&g.details_search_input)
                        .prefix(Icon::new(IconName::Search).size(12.5).tone(Tone::Secondary))
                        .cleanable(true),
                    ControlSize::Small,
                    cx,
                )),
            )
            .when(read_only, |d| d.child(Badge::new("Read-only").status(Status::Neutral).plain()))
            .when(read_only, |d| d.child(Icon::new(IconName::Lock).size(12.0).tone(Tone::Accent)));

        let mut rows_col = div()
            .id("details-fields-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .p(px(space.sm))
            .flex()
            .flex_col()
            .gap(px(8.0));

        for (col_idx, (col_name, col_ty, raw_val)) in cell.row_values.iter().enumerate() {
            if !search_query.is_empty() && !col_name.to_ascii_lowercase().contains(&search_query) {
                continue;
            }
            let active = col_idx == cell.col_ix;
            let is_pk = pks.contains(col_name);
            let staged_val = staged_map.get(&CellCoord { row: cell.row_ix, col: col_idx }).cloned();
            let shown = staged_val.as_ref().unwrap_or(raw_val);
            let display = display_cell(col_ty, shown);
            let is_null = shown.is_null();
            let ge = grid_entity.clone();
            let row_ix = cell.row_ix;

            let field_label_row = div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .min_w_0()
                        .when(is_pk, |d| d.child(Icon::new(IconName::KeyRound).size(10.5).color(c.warning.base)))
                        .child(
                            Text::new(col_name.clone())
                                .role(TextRole::Caption)
                                .weight(prism_ui::tokens::Weight::SEMIBOLD)
                                .truncate(),
                        )
                        .when(staged_val.is_some(), |d| {
                            d.child(div().size(px(5.0)).rounded_full().bg(c.warning.base.hsla()))
                        }),
                )
                .when(!col_ty.is_empty(), |d| {
                    d.child(Text::caption(abbreviate_sql_type(col_ty)).tone(Tone::Secondary))
                });

            if active {
                let pretty = pretty_value(shown);
                let shown_boolean = boolean_cell(col_ty, shown);
                let editor_widget: AnyElement = match edit_kind {
                    CellValueKind::Json => div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .h(px(160.0))
                                .rounded(px(tokens.geometry.radius_sm))
                                .border_1()
                                .border_color(c.border.hsla())
                                .overflow_hidden()
                                .child(CodeEditor::new(&json_editor).readonly(read_only)),
                        )
                        .into_any_element(),
                    CellValueKind::LongText => {
                        div().child(Textarea::new(&text_editor).h(px(240.0)).readonly(read_only)).into_any_element()
                    }
                    CellValueKind::Boolean if read_only => {
                        let (lbl, st_badge) = match shown_boolean {
                            Some(true) => ("true", Status::Success),
                            Some(false) => ("false", Status::Neutral),
                            None => ("NULL", Status::Neutral),
                        };
                        div().child(Badge::new(lbl).status(st_badge)).into_any_element()
                    }
                    CellValueKind::Boolean => {
                        let sel = match shown_boolean {
                            Some(true) => 0,
                            Some(false) => 1,
                            None => 2,
                        };
                        let ge_b = grid_entity.clone();
                        SegmentedControl::new("insp-bool-seg")
                            .option("true")
                            .option("false")
                            .option("NULL")
                            .selected(sel)
                            .on_select(move |ix, window, cx| {
                                if read_only {
                                    return;
                                }
                                let val = match ix {
                                    0 => serde_json::Value::Bool(true),
                                    1 => serde_json::Value::Bool(false),
                                    _ => serde_json::Value::Null,
                                };
                                ge_b.update(cx, |s, cx| {
                                    s.cell_edit_input
                                        .update(cx, |inp, cx| inp.set_value(format_cell_edit_value(&val), window, cx));
                                    s.table_state.update(cx, |tbl, cx| {
                                        tbl.delegate_mut().stage_cell(row_ix, col_idx, val);
                                        tbl.refresh(cx);
                                    });
                                    cx.notify();
                                });
                            })
                            .into_any_element()
                    }
                    CellValueKind::Binary => div()
                        .p(px(6.0))
                        .rounded(px(tokens.geometry.radius_sm))
                        .bg(c.code_background.hsla())
                        .font_family(mono.clone())
                        .text_size(px(ty_mono.size))
                        .overflow_x_scrollbar()
                        .children(
                            binary::bytes_of(shown)
                                .map_or_else(|| pretty.clone(), |bytes| binary::dump(&bytes))
                                .lines()
                                .map(|line| {
                                    audited_text(div().whitespace_nowrap().text_color(c.text.hsla()), line.to_string())
                                }),
                        )
                        .into_any_element(),
                    CellValueKind::Scalar | CellValueKind::Null => div()
                        .child(control_sized(Input::new(&edit_input).disabled(read_only), ControlSize::Small, cx))
                        .into_any_element(),
                };

                let ge_stage = grid_entity.clone();
                let ge_null = grid_entity.clone();
                let kind_stage = edit_kind.clone();
                let ty_stage = col_ty.clone();
                let pretty_cp = pretty;

                rows_col = rows_col.child(
                    div()
                        .id(("details-field-active", col_idx))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .p(px(6.0))
                        .rounded(px(tokens.geometry.radius_md))
                        .bg(c.background.hsla())
                        .border_1()
                        .border_color(if read_only { c.border } else { c.accent }.hsla())
                        .child(field_label_row)
                        .child(editor_widget)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(4.0))
                                .child(Button::new("det-copy", "Copy").ghost().small().icon(IconName::Copy).on_click(
                                    move |_, w, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(pretty_cp.clone()));
                                        toast(w, cx, Status::Info, "Copied value", None);
                                    },
                                ))
                                .when(binary::bytes_of(shown).is_some(), |d| {
                                    let (value, column) = (shown.clone(), col_name.clone());
                                    d.child(Button::new("det-save-file", "Save to File…").ghost().small().on_click(
                                        move |_, window, cx| binary::save_to_file(&value, &column, window, cx),
                                    ))
                                })
                                .when(!read_only && is_binary_type(col_ty), |d| {
                                    let grid = grid_entity.clone();
                                    let cell = CellCoord { row: row_ix, col: col_idx };
                                    d.child(
                                        Button::new("det-load-file", "Load from File…").ghost().small().on_click(
                                            move |_, window, cx| binary::load_from_file(&grid, cell, window, cx),
                                        ),
                                    )
                                })
                                .when(
                                    edit_kind == CellValueKind::LongText && display.trim_start().starts_with('<'),
                                    |d| {
                                        let editor = text_editor.clone();
                                        d.child(Button::new("det-format-xml", "Format XML").ghost().small().on_click(
                                            move |_, window, cx| match binary::indented_xml(&editor.read(cx).value()) {
                                                Ok(text) => {
                                                    editor.update(cx, |editor, cx| editor.set_value(text, window, cx))
                                                }
                                                Err(problem) => {
                                                    toast(
                                                        window,
                                                        cx,
                                                        Status::Warning,
                                                        "Not formatted",
                                                        Some(problem.into()),
                                                    );
                                                }
                                            },
                                        ))
                                    },
                                )
                                .when(!read_only, |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(3.0))
                                            .child(Button::new("det-null", "NULL").ghost().small().on_click(
                                                move |_, w, cx| {
                                                    ge_null.update(cx, |s, cx| {
                                                        s.cell_edit_input
                                                            .update(cx, |inp, cx| inp.set_value("", w, cx));
                                                        s.table_state.update(cx, |tbl, cx| {
                                                            tbl.delegate_mut().stage_cell(
                                                                row_ix,
                                                                col_idx,
                                                                serde_json::Value::Null,
                                                            );
                                                            tbl.refresh(cx);
                                                        });
                                                        cx.notify();
                                                    });
                                                },
                                            ))
                                            .when(
                                                !matches!(kind_stage, CellValueKind::Boolean | CellValueKind::Binary),
                                                |r| {
                                                    r.child(Button::new("det-stage", "Stage").tonal().small().on_click(
                                                        move |_, _, cx| {
                                                            let new_val = {
                                                                let gr = ge_stage.read(cx);
                                                                match kind_stage {
                                                                    CellValueKind::Json => {
                                                                        gr.cell_json_editor.read(cx).value().to_string()
                                                                    }
                                                                    CellValueKind::LongText => {
                                                                        gr.cell_text_editor.read(cx).value().to_string()
                                                                    }
                                                                    _ => {
                                                                        gr.cell_edit_input.read(cx).value().to_string()
                                                                    }
                                                                }
                                                            };
                                                            ge_stage.update(cx, |s, cx| {
                                                                s.table_state.update(cx, |tbl, cx| {
                                                                    tbl.delegate_mut().stage_cell(
                                                                        row_ix,
                                                                        col_idx,
                                                                        staged_text_value(&ty_stage, new_val),
                                                                    );
                                                                    tbl.refresh(cx);
                                                                });
                                                                cx.notify();
                                                            });
                                                        },
                                                    ))
                                                },
                                            ),
                                    )
                                }),
                        ),
                );
            } else {
                rows_col = rows_col.child(
                    div()
                        .id(("details-field", col_idx))
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .cursor_pointer()
                        .on_click(move |_, w, cx| {
                            ge.update(cx, |s, cx| s.select_inspected_cell(row_ix, col_idx, w, cx));
                        })
                        .child(field_label_row)
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(tokens.geometry.radius_sm))
                                .bg(c.surface.hsla())
                                .border_1()
                                .border_color(c.border.with_alpha(0.65).hsla())
                                .child(audited_text(
                                    div()
                                        .font_family(mono.clone())
                                        .text_size(px(ty_mono.size))
                                        .text_color(if is_null { c.text_tertiary } else { c.text }.hsla())
                                        .truncate(),
                                    display,
                                )),
                        ),
                );
            }
        }

        return div().flex_1().min_h_0().flex().flex_col().child(header).child(rows_col).into_any_element();
    }

    if let Some((cell, search_inp)) = query_cell {
        let header = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.0))
            .px(px(space.sm))
            .py(px(6.0))
            .border_b_1()
            .border_color(c.separator.hsla())
            .child(
                div().flex_1().min_w_0().child(control_sized(
                    Input::new(search_inp)
                        .prefix(Icon::new(IconName::Search).size(12.5).tone(Tone::Secondary))
                        .cleanable(true),
                    ControlSize::Small,
                    cx,
                )),
            )
            .child(Text::caption(format!("Row {}", cell.row_ix + 1)).tone(Tone::Secondary));

        let q = search_inp.read(cx).value().trim().to_ascii_lowercase();
        let mut rows_col = div()
            .id("details-query-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .p(px(space.sm))
            .flex()
            .flex_col()
            .gap(px(8.0));
        for (col_idx, (col_name, col_ty, raw_val)) in cell.row_values.iter().enumerate() {
            if !q.is_empty() && !col_name.to_ascii_lowercase().contains(&q) {
                continue;
            }
            let display = display_cell(col_ty, raw_val);
            rows_col = rows_col.child(
                div()
                    .id(("q-det-field", col_idx))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Text::new(col_name.clone())
                                    .role(TextRole::Caption)
                                    .weight(prism_ui::tokens::Weight::SEMIBOLD)
                                    .truncate(),
                            )
                            .when(!col_ty.is_empty(), |d| {
                                d.child(Text::caption(abbreviate_sql_type(col_ty)).tone(Tone::Secondary))
                            }),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(tokens.geometry.radius_sm))
                            .bg(c.surface.hsla())
                            .border_1()
                            .border_color(c.border.with_alpha(0.65).hsla())
                            .child(audited_text(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(ty_mono.size))
                                    .text_color(if raw_val.is_null() { c.text_tertiary } else { c.text }.hsla())
                                    .truncate(),
                                display,
                            )),
                    ),
            );
        }
        return div().flex_1().min_h_0().flex().flex_col().child(header).child(rows_col).into_any_element();
    }

    div()
        .flex_1()
        .p(px(space.md))
        .child(
            EmptyState::new(IconName::PanelRight, "Nothing selected")
                .message("Click any row or cell to inspect its fields."),
        )
        .into_any_element()
}

pub fn render_cell_inspector(
    grid: Option<&Entity<DataGridViewState>>,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let c = *cx.prism().colors();
    let space = cx.prism().tokens().spacing;
    sidebar_surface("thoptera-inspector", &c)
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .border_l_1()
        .border_color(c.separator.hsla())
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .h(px(34.0))
                .px(px(space.sm))
                .border_b_1()
                .border_color(c.separator.hsla())
                .child(Text::headline("Details"))
                .child(
                    IconButton::new("insp-close", IconName::X, "Close details")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .shortcut(crate::platform::alt_mod_shortcut_text("I"))
                        .on_click(move |_, window, cx| on_close(window, cx)),
                ),
        )
        .child(render_details_panel_body(grid, None, cx))
        .into_any_element()
}

pub fn format_query_result_csv(result: &QueryResult) -> String {
    dbx_formats::csv_export::format_query_result_csv(&result.columns, &result.rows)
}

pub fn format_query_result_json(result: &QueryResult) -> String {
    let data = QueryResultTextExportData { title: None, columns: result.columns.clone(), rows: result.rows.clone() };
    format_json(&data).unwrap_or_else(|_| "[]".into())
}

pub fn compute_initial_column_widths(
    columns: &[String],
    column_types: &[String],
    rows: &[Vec<serde_json::Value>],
    saved_widths: &HashMap<String, f32>,
) -> Vec<f32> {
    columns
        .iter()
        .enumerate()
        .map(|(col_ix, name)| {
            if let Some(&saved) = saved_widths.get(name) {
                return saved.clamp(72.0, 900.0);
            }
            let ty = column_types.get(col_ix).map(String::as_str).unwrap_or("");
            let raw_w = measure_untruncated_column_width(col_ix, name, ty, &rows[..rows.len().min(100)]);
            let (min_w, max_w) = type_width_bounds(ty);
            raw_w.clamp(min_w, max_w)
        })
        .collect()
}

fn measure_untruncated_column_width(col_ix: usize, name: &str, ty: &str, rows: &[Vec<serde_json::Value>]) -> f32 {
    let header_name_w = name.chars().count() as f32 * 7.8 + 38.0;
    let header_type_w = abbreviate_sql_type(ty).chars().count() as f32 * 6.8 + 20.0;
    let max_sample_chars = rows
        .iter()
        .filter_map(|row| row.get(col_ix))
        .map(|val| format_cell_preview(val).chars().take(100).count())
        .max()
        .unwrap_or(0);
    // Cell padding, separator and the inner inset; without it the text is cut.
    let sample_w = max_sample_chars as f32 * 7.6 + 34.0;
    header_name_w.max(header_type_w).max(sample_w)
}

fn type_width_bounds(ty: &str) -> (f32, f32) {
    let lower = ty.to_ascii_lowercase();
    if is_boolean_sql_type(&lower) {
        (72.0, 108.0)
    } else if is_numeric_sql_type(&lower) {
        (68.0, 260.0)
    } else if lower.contains("timestamp") || lower.contains("datetime") {
        (176.0, 210.0)
    } else if lower == "date" {
        (108.0, 140.0)
    } else if lower.contains("uuid") {
        (232.0, 290.0)
    } else if is_json_sql_type(&lower) {
        (112.0, 118.0)
    } else {
        (86.0, 240.0)
    }
}

fn sync_inspector_editors(
    inspected: Option<&InspectedCell>,
    edit_input: &Entity<InputState>,
    json_editor: &Entity<EditorState>,
    text_editor: &Entity<TextareaState>,
    window: &mut Window,
    cx: &mut App,
) -> CellValueKind {
    let Some(cell) = inspected else {
        return CellValueKind::Null;
    };
    let kind = classify_cell_value(&cell.column_type, &cell.raw_value);
    match kind {
        CellValueKind::Json => {
            let pretty = pretty_value(&cell.raw_value);
            json_editor.update(cx, |ed, cx| ed.set_value(pretty, window, cx));
            edit_input.update(cx, |inp, cx| inp.set_value(format_cell_edit_value(&cell.raw_value), window, cx));
        }
        CellValueKind::LongText => {
            let txt = format_cell_edit_value(&cell.raw_value);
            text_editor.update(cx, |ta, cx| ta.set_value(txt.clone(), window, cx));
            edit_input.update(cx, |inp, cx| inp.set_value(txt, window, cx));
        }
        _ => {
            let preview = format_cell_edit_value(&cell.raw_value);
            edit_input.update(cx, |inp, cx| inp.set_value(preview, window, cx));
        }
    }
    kind
}

fn is_binary_type(col_type: &str) -> bool {
    let lower = col_type.to_ascii_lowercase();
    ["bytea", "blob", "binary"].iter().any(|name| lower.contains(name))
        || ["raw", "long raw", "image"].contains(&lower.split('(').next().unwrap_or_default().trim())
}

pub fn classify_cell_value(col_type: &str, raw: &serde_json::Value) -> CellValueKind {
    if raw.is_null() {
        return CellValueKind::Null;
    }
    if boolean_cell(col_type, raw).is_some() {
        return CellValueKind::Boolean;
    }
    if is_json_sql_type(col_type) || looks_like_json_value(raw) {
        return CellValueKind::Json;
    }
    if is_binary_type(col_type) {
        return CellValueKind::Binary;
    }
    if let serde_json::Value::String(s) = raw
        && (col_type.to_ascii_lowercase().contains("xml")
            || s.starts_with("<?xml")
            || s.contains('\n')
            || s.chars().count() > 80)
    {
        return CellValueKind::LongText;
    }
    CellValueKind::Scalar
}

fn looks_like_json_value(raw: &serde_json::Value) -> bool {
    match raw {
        serde_json::Value::Object(_) | serde_json::Value::Array(_) => true,
        serde_json::Value::String(s) => {
            let t = s.trim();
            ((t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']')))
                && serde_json::from_str::<serde_json::Value>(t).is_ok()
        }
        _ => false,
    }
}

fn abbreviate_sql_type(ty: &str) -> String {
    let trimmed = ty.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    let base = lower.split('(').next().unwrap_or(&lower).trim();
    match base {
        "integer" | "int4" | "int" => "int".into(),
        "bigint" | "int8" => "i64".into(),
        "smallint" | "int2" | "tinyint" => "i16".into(),
        "real" | "float" | "float4" => "real".into(),
        "double precision" | "double" | "float8" => "f64".into(),
        "character varying" | "varchar" | "nvarchar" => "varchar".into(),
        "character" | "char" | "nchar" => "char".into(),
        "timestamp with time zone" | "timestamptz" => "timestamptz".into(),
        "timestamp without time zone" | "timestamp" => "ts".into(),
        "datetime" | "datetime2" => "datetime".into(),
        "boolean" | "bool" => "bool".into(),
        "decimal" | "numeric" => "dec".into(),
        "blob" | "bytea" | "binary" | "varbinary" => "blob".into(),
        _ => base.to_string(),
    }
}

pub(crate) fn is_numeric_sql_type(ty: &str) -> bool {
    let lower = ty.to_ascii_lowercase();
    lower.contains("int")
        || lower.contains("decimal")
        || lower.contains("numeric")
        || lower.contains("float")
        || lower.contains("double")
        || lower.contains("real")
        || lower.contains("number")
}

fn is_boolean_sql_type(ty: &str) -> bool {
    let lower = ty.to_ascii_lowercase();
    lower == "bool" || lower == "boolean"
}

fn is_json_sql_type(ty: &str) -> bool {
    let lower = ty.to_ascii_lowercase();
    lower == "json" || lower == "jsonb"
}

/// Reads the spellings drivers use for a boolean: JSON booleans, SQLite's 0/1
/// integers and PostgreSQL's text form. Anything else is not a boolean.
fn boolean_value(val: &serde_json::Value) -> Option<bool> {
    match val {
        serde_json::Value::Bool(flag) => Some(*flag),
        serde_json::Value::Number(n) => match n.as_i64() {
            Some(1) => Some(true),
            Some(0) => Some(false),
            _ => None,
        },
        serde_json::Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "t" | "1" => Some(true),
            "false" | "f" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// The boolean a cell represents, or `None` when it must be shown as stored: a
/// value such as `2` in a BOOLEAN column is displayed, never coerced to `false`.
fn boolean_cell(col_type: &str, val: &serde_json::Value) -> Option<bool> {
    if val.is_boolean() || is_boolean_sql_type(col_type) { boolean_value(val) } else { None }
}

/// Text used for the same value in the grid, the inspector and accessibility labels.
fn display_cell(col_type: &str, val: &serde_json::Value) -> String {
    boolean_cell(col_type, val).map_or_else(|| format_cell_preview(val), |flag| flag.to_string())
}

/// Quotes a cell that would otherwise not come back as one, as spreadsheets do.
fn clipboard_cell(text: String) -> String {
    if text.contains(['\t', '\n', '\r']) || text.starts_with('"') {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}

/// Splits clipboard text into lines of cells. A cell that starts with a quote ends at the
/// matching one and may hold tabs and line breaks; without a match the quote is plain text.
fn parse_clipboard(text: &str) -> Vec<Vec<String>> {
    let mut lines = vec![Vec::new()];
    let mut rest = text;
    loop {
        let (cell, after) = quoted_cell(rest).unwrap_or_else(|| {
            let end = rest.find(['\t', '\n', '\r']).unwrap_or(rest.len());
            (rest[..end].to_string(), &rest[end..])
        });
        lines.last_mut().expect("never empty").push(cell);
        if let Some(next) = after.strip_prefix('\t') {
            rest = next;
            continue;
        }
        let Some(next) = after.strip_prefix("\r\n").or_else(|| after.strip_prefix(['\n', '\r'])) else { break };
        // The last line break ends the text; it does not start another line.
        if next.is_empty() {
            break;
        }
        lines.push(Vec::new());
        rest = next;
    }
    lines
}

fn quoted_cell(text: &str) -> Option<(String, &str)> {
    let body = text.strip_prefix('"')?;
    let mut from = 0;
    loop {
        let quote = from + body[from..].find('"')?;
        let after = &body[quote + 1..];
        if after.starts_with('"') {
            from = quote + 2;
        } else if after.is_empty() || after.starts_with(['\t', '\n', '\r']) {
            return Some((body[..quote].replace("\"\"", "\""), after));
        } else {
            return None;
        }
    }
}

/// Converts editor text to a staged value. Clearing a field whose type has no
/// empty representation means NULL; an empty text column keeps the empty string.
fn staged_text_value(col_type: &str, text: String) -> serde_json::Value {
    let lower = col_type.to_ascii_lowercase();
    let typed = is_numeric_sql_type(col_type)
        || is_boolean_sql_type(col_type)
        || is_json_sql_type(col_type)
        || lower.contains("date")
        || lower.contains("time")
        || lower.contains("uuid");
    if text.trim().is_empty() && typed {
        return serde_json::Value::Null;
    }
    let value = serde_json::Value::String(text);
    match boolean_value(&value) {
        Some(flag) if is_boolean_sql_type(col_type) => serde_json::Value::Bool(flag),
        _ => value,
    }
}

/// Whether committing `new` over `stored` would be a no-op. Compares the text the
/// user edited, so `7` and `"7"` match while `7` and `"007"` do not.
fn same_cell_value(stored: &serde_json::Value, new: &serde_json::Value) -> bool {
    if stored.is_null() || new.is_null() {
        return stored.is_null() && new.is_null();
    }
    if let Some(flag) = new.as_bool() {
        return boolean_value(stored) == Some(flag);
    }
    format_cell_edit_value(stored) == format_cell_edit_value(new)
}

pub fn format_cell_preview(val: &serde_json::Value) -> String {
    match val {
        serde_json::Value::Null => "NULL".to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn format_cell_edit_value(val: &serde_json::Value) -> String {
    match val {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn pretty_value(val: &serde_json::Value) -> String {
    match val {
        serde_json::Value::Null => "NULL".to_string(),
        serde_json::Value::String(s) => {
            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(s) {
                serde_json::to_string_pretty(&parsed).unwrap_or_else(|_| s.clone())
            } else {
                s.clone()
            }
        }
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    }
}

/// Orders two plain decimal texts exactly. Going through `f64` would make
/// neighbouring 64-bit integers and long decimals compare as equal.
fn compare_decimal_text(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    fn split(text: &str) -> Option<(bool, &str, &str)> {
        let text = text.trim();
        let (negative, digits) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        let (int, frac) = digits.split_once('.').unwrap_or((digits, ""));
        if (int.is_empty() && frac.is_empty()) || !int.bytes().chain(frac.bytes()).all(|c| c.is_ascii_digit()) {
            return None;
        }
        let (int, frac) = (int.trim_start_matches('0'), frac.trim_end_matches('0'));
        Some((negative && !(int.is_empty() && frac.is_empty()), int, frac))
    }
    let ((neg_a, int_a, frac_a), (neg_b, int_b, frac_b)) = (split(a)?, split(b)?);
    if neg_a != neg_b {
        return Some(if neg_a { Ordering::Less } else { Ordering::Greater });
    }
    let magnitude = int_a.len().cmp(&int_b.len()).then_with(|| int_a.cmp(int_b)).then_with(|| frac_a.cmp(frac_b));
    Some(if neg_a { magnitude.reverse() } else { magnitude })
}

fn compare_json_values(a: &serde_json::Value, b: &serde_json::Value, numeric: bool) -> std::cmp::Ordering {
    use serde_json::Value;
    use std::cmp::Ordering;
    match (a, b) {
        (Value::Null, Value::Null) => return Ordering::Equal,
        (Value::Null, _) => return Ordering::Greater,
        (_, Value::Null) => return Ordering::Less,
        (Value::Bool(ba), Value::Bool(bb)) => return ba.cmp(bb),
        _ => {}
    }
    let (text_a, text_b) = (format_cell_preview(a), format_cell_preview(b));
    if numeric || (a.is_number() && b.is_number()) {
        if let Some(order) = compare_decimal_text(&text_a, &text_b) {
            return order;
        }
        if let (Ok(fa), Ok(fb)) = (text_a.trim().parse::<f64>(), text_b.trim().parse::<f64>()) {
            return fa.partial_cmp(&fb).unwrap_or(Ordering::Equal);
        }
    }
    text_a.to_lowercase().cmp(&text_b.to_lowercase())
}

pub fn sort_delegate_rows(
    rows: &mut Vec<Vec<serde_json::Value>>,
    original_rows: &[Vec<serde_json::Value>],
    col_ix: usize,
    sort: ColumnSort,
    numeric: bool,
) {
    match sort {
        ColumnSort::Default => {
            *rows = original_rows.to_vec();
        }
        ColumnSort::Ascending => {
            rows.sort_by(|ra, rb| {
                let va = ra.get(col_ix).unwrap_or(&serde_json::Value::Null);
                let vb = rb.get(col_ix).unwrap_or(&serde_json::Value::Null);
                compare_json_values(va, vb, numeric)
            });
        }
        ColumnSort::Descending => {
            rows.sort_by(|ra, rb| {
                let va = ra.get(col_ix).unwrap_or(&serde_json::Value::Null);
                let vb = rb.get(col_ix).unwrap_or(&serde_json::Value::Null);
                compare_json_values(vb, va, numeric)
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_widths_fit_headers_timestamps_and_saved_overrides() {
        let cols = vec![
            "id".into(),
            "company_legal_name".into(),
            "is_verified".into(),
            "amount_usd".into(),
            "issued_at".into(),
            "metadata".into(),
        ];
        let tys = vec![
            "INTEGER".into(),
            "TEXT".into(),
            "BOOLEAN".into(),
            "DECIMAL".into(),
            "TIMESTAMP".into(),
            "JSONB".into(),
        ];
        let rows = vec![vec![
            serde_json::json!(10421),
            serde_json::json!("Northwind Logistics Ltd"),
            serde_json::json!(true),
            serde_json::json!(2480.00),
            serde_json::json!("2026-12-14 09:18:22Z"),
            serde_json::json!("{\"plan\":\"enterprise\"}"),
        ]];
        let mut saved = HashMap::new();
        saved.insert("id".to_string(), 94.0);
        let widths = compute_initial_column_widths(&cols, &tys, &rows, &saved);
        assert_eq!(widths[0], 94.0);
        assert!(widths[1] >= 165.0, "expected full header/company width, got {}", widths[1]);
        assert!(widths[2] >= 72.0 && widths[2] <= 120.0);
        assert!(widths[4] >= 176.0, "timestamp should not truncate: {}", widths[4]);
        assert!(widths[5] >= 112.0, "jsonb needs room: {}", widths[5]);
    }

    #[test]
    fn classifies_cell_values_for_alignment_and_editors() {
        assert_eq!(classify_cell_value("INTEGER", &serde_json::json!(null)), CellValueKind::Null);
        assert_eq!(classify_cell_value("INTEGER", &serde_json::json!(42)), CellValueKind::Scalar);
        assert_eq!(classify_cell_value("BOOLEAN", &serde_json::json!(true)), CellValueKind::Boolean);
        assert_eq!(classify_cell_value("JSONB", &serde_json::json!("{\"a\":1}")), CellValueKind::Json);
    }

    #[test]
    fn builds_structured_where_clauses_accurately() {
        let cols = vec!["status".into(), "amount_usd".into(), "notes".into()];
        let eq_ix = FILTER_OPERATORS.iter().position(|&op| op == "=").unwrap();
        let contains_ix = FILTER_OPERATORS.iter().position(|&op| op == "CONTAINS").unwrap();
        let is_null_ix = FILTER_OPERATORS.iter().position(|&op| op == "IS NULL").unwrap();
        let in_ix = FILTER_OPERATORS.iter().position(|&op| op == "IN").unwrap();
        let raw_ix = FILTER_OPERATORS.iter().position(|&op| op == "RAW SQL").unwrap();

        let sql = build_structured_where_clause(
            DatabaseType::Postgres,
            &cols,
            &[column("status", "varchar", false), column("amount_usd", "numeric", false)],
            &[
                (true, 0, eq_ix, "overdue".into()),
                (false, 1, eq_ix, "999".into()),
                (true, 2, contains_ix, "wire's".into()),
                (true, 2, is_null_ix, "".into()),
                (true, 1, in_ix, "100, 200".into()),
                (true, 0, raw_ix, "amount_usd > 50".into()),
            ],
        );
        assert!(sql.contains("\"status\" = 'overdue'"), "{sql}");
        assert!(sql.contains("%wire''s%"), "{sql}");
        assert!(sql.contains("\"notes\" IS NULL"), "{sql}");
        assert!(sql.contains("\"amount_usd\" IN (100, 200)"), "{sql}");
        assert!(sql.ends_with("(amount_usd > 50)"), "{sql}");
        assert!(!sql.contains("999"), "disabled rows must not filter: {sql}");
        // A number typed into a text filter is still text.
        let text = build_structured_where_clause(
            DatabaseType::Postgres,
            &["zip".into()],
            &[column("zip", "varchar", false)],
            &[(true, 0, eq_ix, "00731".into())],
        );
        assert!(text.contains("'00731'"), "{text}");
    }

    fn column(name: &str, data_type: &str, primary_key: bool) -> DataGridColumnInfo {
        DataGridColumnInfo {
            name: name.into(),
            data_type: data_type.into(),
            is_nullable: !primary_key,
            is_primary_key: primary_key,
            column_default: None,
            extra: None,
            collation: None,
        }
    }

    fn catalog_column(name: &str, data_type: &str, primary_key: bool) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            data_type: data_type.into(),
            is_nullable: !primary_key,
            is_primary_key: primary_key,
            ..Default::default()
        }
    }

    fn grid_with(
        columns: Vec<ColumnInfo>,
        rows: Vec<Vec<serde_json::Value>>,
        cx: &mut gpui_kit::VisualTestContext,
    ) -> Entity<DataGridViewState> {
        let result = QueryResult {
            columns: columns.iter().map(|c| c.name.clone()).collect(),
            column_types: columns.iter().map(|c| c.data_type.clone()).collect(),
            rows,
            ..crate::app::empty_query_result()
        };
        cx.update(|window, cx| {
            cx.new(|cx| {
                let mut grid = DataGridViewState::new(
                    "c1".into(),
                    DatabaseType::Sqlite,
                    "main".into(),
                    String::new(),
                    "t".into(),
                    false,
                    false,
                    result,
                    window,
                    cx,
                );
                grid.set_column_metadata(Ok(columns), cx);
                grid
            })
        })
    }

    #[test]
    fn booleans_render_the_stored_value_for_every_driver_encoding() {
        use serde_json::json;
        for stored in [json!(true), json!(1), json!("t"), json!("true")] {
            assert_eq!(display_cell("BOOLEAN", &stored), "true", "{stored}");
            assert_eq!(classify_cell_value("BOOLEAN", &stored), CellValueKind::Boolean);
        }
        for stored in [json!(false), json!(0), json!("f")] {
            assert_eq!(display_cell("BOOLEAN", &stored), "false", "{stored}");
        }
        // Not a boolean: show what is stored instead of inventing `false`.
        assert_eq!(display_cell("BOOLEAN", &json!(2)), "2");
        // 1 is only a boolean where the column says so.
        assert_eq!(display_cell("INTEGER", &json!(1)), "1");
    }

    #[test]
    fn staged_text_keeps_null_empty_and_leading_zeros_apart() {
        use serde_json::json;
        assert_eq!(staged_text_value("TEXT", "NULL".into()), json!("NULL"));
        assert_eq!(staged_text_value("TEXT", String::new()), json!(""));
        assert_eq!(staged_text_value("INTEGER", String::new()), serde_json::Value::Null);
        assert_eq!(staged_text_value("TEXT", "007".into()), json!("007"));
        assert!(!same_cell_value(&serde_json::Value::Null, &json!("")));
        assert!(!same_cell_value(&json!(7), &json!("007")));
        assert!(same_cell_value(&json!(1), &json!(true)));
    }

    #[test]
    fn numeric_sort_is_exact_beyond_double_precision() {
        use serde_json::json;
        use std::cmp::Ordering;
        assert_eq!(
            compare_json_values(&json!(9007199254740993i64), &json!(9007199254740992i64), true),
            Ordering::Greater
        );
        assert_eq!(compare_json_values(&json!("100.10"), &json!("20.5"), true), Ordering::Greater);
        assert_eq!(compare_json_values(&json!("-3"), &json!("-20"), true), Ordering::Greater);
        assert_eq!(compare_json_values(&json!("-0.0"), &json!("0"), true), Ordering::Equal);
        assert_eq!(compare_json_values(&json!("1.50"), &json!("1.5"), true), Ordering::Equal);
    }

    #[test]
    fn row_number_gutter_offsets_data_columns_without_shift() {
        let result = QueryResult {
            columns: vec!["id".into(), "company".into()],
            column_types: vec!["INTEGER".into(), "TEXT".into()],
            rows: vec![vec![serde_json::json!(1), serde_json::json!("Northwind")]],
            execution_time_ms: 4,
            column_sortables: vec![true, true],
            ..crate::workspace::fixtures::empty_query_result()
        };
        let del = GridTableDelegate::from_result(&result);
        assert_eq!(del.data_col_ix(0), None);
        assert_eq!(del.data_col_ix(1), Some(0));
        assert_eq!(del.data_col_ix(2), Some(1));
    }

    #[test]
    fn abbreviates_sql_types_without_fabricating_text_when_empty() {
        assert_eq!(abbreviate_sql_type(""), "");
        assert_eq!(abbreviate_sql_type("INTEGER"), "int");
        assert_eq!(abbreviate_sql_type("REAL"), "real");
        assert_eq!(abbreviate_sql_type("BLOB"), "blob");
        assert_eq!(abbreviate_sql_type("NUMERIC(12, 2)"), "dec");
        assert_eq!(abbreviate_sql_type("VARCHAR(128)"), "varchar");
    }

    #[test]
    fn client_sort_respects_numeric_values_and_restores_original_order() {
        let original = vec![
            vec![serde_json::json!(20), serde_json::json!("b")],
            vec![serde_json::json!(5), serde_json::json!("a")],
            vec![serde_json::Value::Null, serde_json::json!("z")],
        ];
        let mut rows = original.clone();
        sort_delegate_rows(&mut rows, &original, 0, ColumnSort::Ascending, true);
        assert_eq!(rows[0][0], serde_json::json!(5));
        assert_eq!(rows[1][0], serde_json::json!(20));
        assert!(rows[2][0].is_null());

        sort_delegate_rows(&mut rows, &original, 0, ColumnSort::Default, true);
        assert_eq!(rows, original);
    }

    #[gpui_kit::test]
    fn deleting_a_row_without_a_primary_key_never_matches_on_leading_columns(cx: &mut gpui_kit::TestAppContext) {
        use serde_json::json;
        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let cx = cx.add_empty_window();
        let columns = vec![
            catalog_column("a", "INTEGER", false),
            catalog_column("b", "INTEGER", false),
            catalog_column("c", "INTEGER", false),
            catalog_column("note", "TEXT", false),
        ];
        let rows =
            vec![vec![json!(1), json!(1), json!(1), json!("keep")], vec![json!(1), json!(1), json!(1), json!("drop")]];
        let grid = grid_with(columns, rows, cx);
        cx.update(|_, cx| {
            grid.update(cx, |g, cx| g.table_state.update(cx, |t, _| t.delegate_mut().deleted_rows.push(1)));
            let save = grid.read(cx).prepare_save(cx);
            assert_eq!(save.validation_error, None);
            assert_eq!(save.statements.len(), 1, "{:?}", save.statements);
            assert!(save.statements[0].contains("'drop'"), "every column identifies the row: {}", save.statements[0]);
            assert!(!save.keyless_guards.is_empty(), "a keyless delete must be counted before it runs");
        });
    }

    #[gpui_kit::test]
    fn saving_is_refused_when_the_table_structure_is_unknown(cx: &mut gpui_kit::TestAppContext) {
        use serde_json::json;
        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let cx = cx.add_empty_window();
        let grid = grid_with(vec![catalog_column("id", "INTEGER", true)], vec![vec![json!(1)]], cx);
        cx.update(|_, cx| {
            grid.update(cx, |g, cx| {
                g.set_column_metadata(Err("permission denied".into()), cx);
                g.table_state.update(cx, |t, _| t.delegate_mut().deleted_rows.push(0));
            });
            let save = grid.read(cx).prepare_save(cx);
            assert!(save.validation_error.is_some_and(|e| e.contains("permission denied")));
            assert!(save.statements.is_empty());
        });
    }

    #[gpui_kit::test]
    fn in_place_edit_stages_while_typing_and_escape_restores(cx: &mut gpui_kit::TestAppContext) {
        use serde_json::json;
        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let cx = cx.add_empty_window();
        let columns = vec![
            catalog_column("id", "INTEGER", true),
            catalog_column("note", "TEXT", false),
            catalog_column("paid", "BOOLEAN", false),
        ];
        let grid = grid_with(columns, vec![vec![json!(1), json!("old"), json!(false)]], cx);
        let staged = |cx: &App, col| {
            let del = grid.read(cx).table_state.read(cx).delegate();
            del.staged_edits.get(&CellCoord { row: 0, col }).cloned()
        };
        let editor =
            |cx: &App| grid.read(cx).table_state.read(cx).delegate().editing.as_ref().map(|(_, input)| input.clone());
        let edit = |end: CellEditEnd, cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| grid.update(cx, |g, cx| g.begin_cell_edit(0, 1, window, cx)));
            cx.update(|window, cx| {
                let input = editor(cx).expect("the cell is being edited");
                input.update(cx, |input, cx| {
                    input.select_all(window, cx);
                    input.replace("new", window, cx);
                });
            });
            assert_eq!(cx.update(|_, cx| staged(cx, 1)), Some(json!("new")), "typing stages the value at once");
            cx.update(|window, cx| grid.update(cx, |g, cx| g.end_cell_edit(end, window, cx)));
        };

        // "Stage" in the information pane writes what its field shows.
        let in_pane = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|_, cx| grid.read(cx).cell_edit_input.read(cx).value().to_string())
        };
        cx.update(|window, cx| grid.update(cx, |g, cx| g.select_inspected_cell(0, 1, window, cx)));

        edit(CellEditEnd::Revert, cx);
        assert_eq!(cx.update(|_, cx| staged(cx, 1)), None, "Escape restores the previous state");
        assert_eq!(in_pane(cx), "old");
        edit(CellEditEnd::Keep, cx);
        assert_eq!(in_pane(cx), "new", "the pane must not hold the value from before the edit");
        cx.update(|window, cx| grid.update(cx, |g, cx| g.discard_staged(window, cx)));
        assert_eq!(in_pane(cx), "old");
        assert!(cx.update(|_, cx| editor(cx).is_none()));
        edit(CellEditEnd::Keep, cx);
        assert_eq!(cx.update(|_, cx| staged(cx, 1)), Some(json!("new")));

        cx.update(|window, cx| grid.update(cx, |g, cx| g.begin_cell_edit(0, 2, window, cx)));
        assert_eq!(cx.update(|_, cx| staged(cx, 2)), Some(json!(true)), "a boolean toggles");
        cx.update(|window, cx| {
            grid.update(cx, |g, cx| {
                g.read_only = true;
                g.begin_cell_edit(0, 1, window, cx);
            });
        });
        assert!(cx.update(|_, cx| editor(cx).is_none()), "a read-only table cannot be edited");
    }

    #[test]
    fn clipboard_text_splits_like_a_spreadsheet() {
        let cells = parse_clipboard;
        assert_eq!(cells("a\tb\r\n\n1\t"), [vec!["a", "b"], vec![""], vec!["1", ""]]);
        assert_eq!(cells("\"x\ty\n\"\"z\"\"\"\t2\n"), [vec!["x\ty\n\"z\"", "2"]]);
        assert_eq!(cells("\"open\t5\" pipe"), [vec!["\"open", "5\" pipe"]]);
        for text in ["", "a\tb", "\"", "line\nbreak", "\"\"", "é\r\n\"q\""] {
            assert_eq!(cells(&clipboard_cell(text.into())), [vec![text]], "{text:?} survives copy and paste");
        }
    }

    #[gpui_kit::test]
    fn pasting_stages_every_value_or_none(cx: &mut gpui_kit::TestAppContext) {
        use serde_json::json;
        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let cx = cx.add_empty_window();
        let columns = vec![
            catalog_column("id", "INTEGER", true),
            catalog_column("zip", "TEXT", false),
            catalog_column("photo", "BLOB", false),
        ];
        let rows = vec![vec![json!(1), json!("10110"), json!(null)], vec![json!(2), json!("10200"), json!(null)]];
        let grid = grid_with(columns, rows, cx);
        cx.update(|window, cx| {
            grid.update(cx, |g, cx| {
                assert!(g.paste("7", window, cx).is_err(), "nothing is selected");
                // Column 0 of the table shows the row numbers.
                g.table_state.update(cx, |t, cx| t.set_selected_cell(1, 1, cx));
                assert!(g.paste("7\t00731\tx", window, cx).is_err(), "text for a binary column");
                assert!(g.paste("7\t1\t2\t3", window, cx).is_err(), "too many columns");
                assert_eq!(g.staged_count(cx), 0);

                assert_eq!(g.paste("2\t00731\n3\t", window, cx), Ok(4));
                let del = g.table_state.read(cx).delegate();
                assert_eq!(del.rows.len(), 3, "a row was added for the second line");
                assert_eq!(del.effective_value(1, 1), &json!("00731"));
                assert_eq!(del.effective_value(2, 0), &json!("3"));
                assert_eq!(del.effective_value(2, 1), &json!(""));
                assert_eq!(g.copy_selection(cx).as_deref(), Some("2"));
                g.table_state.update(cx, |t, cx| t.set_selected_row(1, cx));
                assert_eq!(g.copy_selection(cx).as_deref(), Some("2\t00731\t"));

                g.table_state.update(cx, |t, cx| {
                    t.delegate_mut().deleted_rows.push(1);
                    t.set_selected_cell(0, 2, cx);
                });
                assert!(g.paste("a\nb", window, cx).is_err(), "the second row is marked for deletion");
                g.read_only = true;
                assert!(g.paste("a", window, cx).is_err());
            });
        });
    }

    #[gpui_kit::test]
    fn a_foreign_key_leads_to_exactly_the_referenced_row(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let cx = cx.add_empty_window();
        let columns = vec![
            catalog_column("id", "INTEGER", true),
            catalog_column("region", "TEXT", false),
            catalog_column("customer", "INTEGER", false),
        ];
        let grid = grid_with(
            columns,
            vec![vec![1.into(), "O'Hara".into(), 7.into()], vec![2.into(), "x".into(), serde_json::Value::Null]],
            cx,
        );
        let key = |column: &str, ref_column: &str| ForeignKeyInfo {
            name: "fk_customer".into(),
            column: column.into(),
            ref_schema: None,
            ref_table: "customers".into(),
            ref_column: ref_column.into(),
            on_update: None,
            on_delete: None,
        };
        cx.update(|window, cx| {
            grid.update(cx, |grid, cx| {
                grid.set_foreign_keys(vec![key("region", "area"), key("customer", "number")]);
                assert!(grid.referenced_rows(0, 0, cx).is_empty(), "the column belongs to no key");
                assert!(grid.referenced_rows(1, 1, cx).is_empty(), "an incomplete key points nowhere");
                let target = grid.referenced_rows(0, 2, cx).remove(0);
                assert_eq!((target.database.as_str(), target.table.as_str()), ("main", "customers"));
                assert_eq!(target.filter, "\"area\" = 'O''Hara' AND \"number\" = 7");

                // Freezing keeps the leading columns in place, next to the row numbers.
                grid.open_cell_menu(0, 1, window, cx);
                assert!(grid.cell_menu.is_some());
                grid.table_state.update(cx, |table, _| table.delegate_mut().frozen_columns = 2);
                let del = grid.table_state.read(cx).delegate();
                let fixed: Vec<_> = (0..4).map(|ix| del.column(ix, cx).fixed.is_some()).collect();
                assert_eq!(fixed, [true, true, true, false]);
            });
        });
    }

    #[gpui_kit::test]
    fn edits_keep_text_types_and_discard_removes_added_rows(cx: &mut gpui_kit::TestAppContext) {
        use serde_json::json;
        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let cx = cx.add_empty_window();
        let columns = vec![catalog_column("id", "INTEGER", true), catalog_column("zip", "TEXT", false)];
        let grid = grid_with(columns, vec![vec![json!(1), json!("10110")]], cx);
        cx.update(|window, cx| {
            grid.update(cx, |g, cx| {
                g.table_state.update(cx, |t, _| {
                    t.delegate_mut().stage_cell(0, 1, json!("00731"));
                    let added = t.delegate_mut().add_blank_row();
                    t.delegate_mut().stage_cell(added, 0, json!("2"));
                    t.delegate_mut().stage_cell(added, 1, json!("NULL"));
                });
            });
            let save = grid.read(cx).prepare_save(cx);
            assert_eq!(save.validation_error, None);
            let sql = save.statements.join("\n");
            assert!(sql.contains("'00731'"), "leading zeros must survive: {sql}");
            assert!(sql.contains("'NULL'"), "the text NULL is not SQL NULL: {sql}");
            grid.update(cx, |g, cx| g.discard_staged(window, cx));
            assert_eq!(grid.read(cx).staged_count(cx), 0);
            assert_eq!(grid.read(cx).table_state.read(cx).delegate().rows.len(), 1);
        });
    }

    #[gpui_kit::test]
    fn a_superseded_page_load_is_cancelled_and_ignored(cx: &mut gpui_kit::TestAppContext) {
        use serde_json::json;
        cx.update(|cx| prism_ui::init(Default::default(), cx));
        let cx = cx.add_empty_window();
        let grid = grid_with(vec![catalog_column("id", "INTEGER", true)], vec![vec![json!(1)]], cx);
        cx.update(|_, cx| {
            grid.update(cx, |g, _| {
                let first_token = CancellationToken::new();
                let first = g.begin_load(first_token.clone());
                let second = g.begin_load(CancellationToken::new());
                assert!(first_token.is_cancelled());
                assert!(!g.accepts_load(first));
                assert!(g.accepts_load(second));
            });
        });
    }
}
