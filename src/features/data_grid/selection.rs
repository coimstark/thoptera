//! What every grid does with selected cells: ranges, a summary, and copying in several formats.
//! Tables, query results and comparisons share it.

use dbx_core::db::QueryResult;
use dbx_formats::csv_export::format_query_result_csv;
use dbx_formats::text_export::{
    QueryResultTextExportData, format_html, format_json, format_markdown, format_transposed_markdown,
};
use dbx_sql::data_grid_sql::{DataGridColumnInfo, format_grid_sql_literal};
use dbx_types::models::connection::DatabaseType;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Entity, InteractiveElement as _, KeyDownEvent, Window, div, prelude::*, px,
};
use prism_ui::prelude::*;
use serde_json::Value;

use super::{GRID_ROW_SIZE, GridTableDelegate, clipboard_cell, extend_range, format_cell_edit_value};
use crate::app::decimal::Decimal;
use crate::app::query_ops::empty_query_result;
use crate::components::toast;

/// Columns and rows for copying, exporting, charts and comparisons.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    pub columns: Vec<String>,
    pub types: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub database: Option<DatabaseType>,
}

/// A summary, and the range it belongs to.
pub(super) type SummaryOfRange = (((usize, usize), (usize, usize)), SharedString);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyFormat {
    TextWithNames,
    Csv,
    Json,
    JsonLines,
    Markdown,
    Html,
    Transposed,
    ValueList,
}

impl CopyFormat {
    pub const ALL: [(Self, &'static str); 8] = [
        (Self::TextWithNames, "Text with Column Names"),
        (Self::Csv, "CSV"),
        (Self::Json, "JSON"),
        (Self::JsonLines, "JSON Lines"),
        (Self::Markdown, "Markdown"),
        (Self::Html, "HTML"),
        (Self::Transposed, "Transposed (Markdown)"),
        (Self::ValueList, "List of Values for SQL"),
    ];
}

fn text(value: &Value) -> String {
    clipboard_cell(format_cell_edit_value(value))
}

/// One JSON object for each line, with the columns in their order.
pub fn json_lines(block: &Block) -> String {
    let mut out = String::new();
    for row in &block.rows {
        let object: serde_json::Map<_, _> = block.columns.iter().cloned().zip(row.iter().cloned()).collect();
        out.push_str(&Value::Object(object).to_string());
        out.push('\n');
    }
    out
}

impl Block {
    pub fn as_format(&self, format: CopyFormat) -> Result<String, String> {
        let data = || QueryResultTextExportData { title: None, columns: self.columns.clone(), rows: self.rows.clone() };
        Ok(match format {
            CopyFormat::TextWithNames => {
                let line = |cells: Vec<String>| cells.join("\t");
                std::iter::once(line(self.columns.iter().cloned().map(clipboard_cell).collect()))
                    .chain(self.rows.iter().map(|row| line(row.iter().map(text).collect())))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            CopyFormat::Csv => format_query_result_csv(&self.columns, &self.rows),
            CopyFormat::Json => format_json(&data())?,
            CopyFormat::JsonLines => json_lines(self),
            CopyFormat::Markdown => format_markdown(&data()),
            CopyFormat::Html => format_html(&data()),
            CopyFormat::Transposed => format_transposed_markdown(&data(), "Column", "Row"),
            CopyFormat::ValueList => {
                let mut seen = std::collections::HashSet::new();
                let values = self.rows.iter().flat_map(|row| row.iter().enumerate());
                // `IN` never matches NULL.
                let written = values.filter(|(_, value)| !value.is_null()).map(|(col, value)| {
                    let data_type = self.types.get(col).cloned().unwrap_or_default();
                    let column = DataGridColumnInfo {
                        name: self.columns[col].clone(),
                        data_type,
                        is_nullable: true,
                        is_primary_key: false,
                        column_default: None,
                        extra: None,
                        collation: None,
                    };
                    format_grid_sql_literal(value, self.database, Some(&column))
                });
                let list: Vec<_> = written.filter(|value| seen.insert(value.clone())).collect();
                format!("({})", list.join(", "))
            }
        })
    }

    pub fn into_result(self) -> QueryResult {
        QueryResult { columns: self.columns, column_types: self.types, rows: self.rows, ..empty_query_result() }
    }

    /// Rows become columns. The first column holds the names.
    pub fn transposed(&self) -> Self {
        let columns: Vec<_> =
            std::iter::once("Column".to_string()).chain((1..=self.rows.len()).map(|n| format!("Row {n}"))).collect();
        let rows = self.columns.iter().enumerate().map(|(col, name)| {
            let values = self.rows.iter().map(|row| row.get(col).cloned().unwrap_or(Value::Null));
            std::iter::once(Value::String(name.clone())).chain(values).collect()
        });
        Self { types: vec![String::new(); columns.len()], rows: rows.collect(), columns, database: self.database }
    }
}

/// Count, sum, average, least and greatest of the selected cells.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub cells: usize,
    pub nulls: usize,
    pub numbers: usize,
    pub sum: Decimal,
    /// Of the numbers, or of points in time if there are no numbers.
    pub least: Option<String>,
    pub greatest: Option<String>,
}

impl Summary {
    pub fn of(block: &Block) -> Self {
        let mut found = Self::default();
        let mut numbers: Option<(Decimal, Decimal)> = None;
        let mut times: Option<(&str, &str)> = None;
        let kinds: Vec<_> = block
            .types
            .iter()
            .map(|ty| {
                let lower = ty.to_ascii_lowercase();
                (super::is_numeric_sql_type(ty), lower.contains("date") || lower.contains("timestamp"))
            })
            .collect();
        for row in &block.rows {
            for (col, value) in row.iter().enumerate() {
                found.cells += 1;
                let (numeric, temporal) = kinds.get(col).copied().unwrap_or_default();
                if value.is_null() {
                    found.nulls += 1;
                } else if let Some(number) = Decimal::of_cell(value, numeric) {
                    found.numbers += 1;
                    found.sum = found.sum.add(&number);
                    numbers = Some(match numbers.take() {
                        None => (number.clone(), number),
                        Some((least, greatest)) => (least.min(number.clone()), greatest.max(number)),
                    });
                } else if let (true, Value::String(time)) = (temporal, value) {
                    let time = time.as_str();
                    times = Some(times.map_or((time, time), |(least, greatest)| (least.min(time), greatest.max(time))));
                }
            }
        }
        let ends = numbers
            .map(|(least, greatest)| (least.to_string(), greatest.to_string()))
            .or_else(|| times.map(|(least, greatest)| (least.to_string(), greatest.to_string())));
        (found.least, found.greatest) = ends.unzip();
        found
    }

    pub fn average(&self) -> Option<Decimal> {
        (self.numbers > 0).then(|| self.sum.divided_by(self.numbers))
    }

    pub fn text(&self) -> String {
        let mut parts = vec![format!("{} cells", self.cells)];
        if self.nulls > 0 {
            parts.push(format!("{} NULL", self.nulls));
        }
        if let Some(average) = self.average() {
            parts.push(format!("Sum {}", self.sum));
            parts.push(format!("Average {average}"));
        }
        if let (Some(least), Some(greatest)) = (&self.least, &self.greatest) {
            parts.push(format!("Min {least}"));
            parts.push(format!("Max {greatest}"));
        }
        parts.join(" · ")
    }
}

impl GridTableDelegate {
    /// These rows and columns, with the pending edits a person sees.
    fn block_of(&self, rows: impl Iterator<Item = usize>, columns: &[usize]) -> Block {
        Block {
            columns: columns.iter().map(|col| self.columns.get(*col).cloned().unwrap_or_default()).collect(),
            types: columns.iter().map(|col| self.column_types.get(*col).cloned().unwrap_or_default()).collect(),
            rows: rows.map(|row| columns.iter().map(|col| self.effective_value(row, *col).clone()).collect()).collect(),
            database: self.database,
        }
    }

    /// The selected range, if there is one.
    pub fn selected_block(&self) -> Option<Block> {
        let (rows, columns) = self.block()?;
        Some(self.block_of(rows, &columns))
    }

    /// Every loaded row with the visible columns.
    pub fn whole_block(&self) -> Block {
        self.block_of(0..self.rows.len(), &self.visible_col_indices())
    }

    /// What a command acts on: the range, or everything that is loaded.
    pub fn block_in_use(&self) -> Block {
        self.selected_block().unwrap_or_else(|| self.whole_block())
    }

    /// What is selected, in words. `None` unless there is a range.
    pub fn summary(&self) -> Option<SharedString> {
        let range = self.range?;
        if let Some((_, text)) = self.summary.borrow().as_ref().filter(|(of, _)| *of == range) {
            return Some(text.clone());
        }
        let text = SharedString::from(Summary::of(&self.selected_block()?).text());
        *self.summary.borrow_mut() = Some((range, text.clone()));
        Some(text)
    }
}

/// A table of a grid. It keeps track of the selected range itself.
pub fn new_table(
    delegate: GridTableDelegate,
    window: &mut Window,
    cx: &mut App,
) -> Entity<TableState<GridTableDelegate>> {
    cx.new(|cx| {
        cx.subscribe_self(|table: &mut TableState<GridTableDelegate>, event: &TableEvent, cx| {
            let del = table.delegate_mut();
            match event {
                TableEvent::SelectCell(row, col) | TableEvent::DoubleClickedCell(row, col) => {
                    let to = (*row, *col);
                    del.range = del.range_from.take().filter(|from| *from != to).map(|from| (from, to));
                }
                TableEvent::SelectRow(_) => del.range = None,
                _ => return,
            }
            cx.notify();
        })
        .detach();
        TableState::new(delegate, window, cx)
            .cell_selectable(true)
            .row_selectable(true)
            .col_resizable(true)
            .sortable(true)
    })
}

/// Selects a block, as the table counts rows and columns.
pub(super) fn select_range(
    table: &Entity<TableState<GridTableDelegate>>,
    from: (usize, usize),
    to: (usize, usize),
    cx: &mut App,
) {
    table.update(cx, |table, cx| {
        table.delegate_mut().range_from = Some(from);
        table.set_selected_cell(to.0, to.1, cx);
    });
}

/// Every loaded row and visible column.
pub(super) fn select_all(table: &Entity<TableState<GridTableDelegate>>, cx: &mut App) {
    let del = table.read(cx).delegate();
    let first = usize::from(del.data_col_ix(0).is_none());
    let (rows, columns) = (del.rows.len(), del.visible_col_indices().len());
    if rows > 0 && columns > 0 {
        select_range(table, (0, first), (rows - 1, first + columns - 1), cx);
    }
}

/// Every loaded value of one data column.
pub(super) fn select_column(table: &Entity<TableState<GridTableDelegate>>, column: usize, cx: &mut App) {
    let del = table.read(cx).delegate();
    let place = (0..=del.columns.len()).find(|place| del.data_col_ix(*place) == Some(column));
    let rows = del.rows.len();
    if let Some(place) = place.filter(|_| rows > 0) {
        select_range(table, (0, place), (rows - 1, place), cx);
    }
}

/// The selected cells as tab-separated text, for a spreadsheet.
pub(super) fn selected_text(table: &TableState<GridTableDelegate>) -> Option<String> {
    let del = table.delegate();
    let line = |row: &Vec<Value>| row.iter().map(text).collect::<Vec<_>>().join("\t");
    if let Some(block) = del.selected_block() {
        return Some(block.rows.iter().map(line).collect::<Vec<_>>().join("\n"));
    }
    let cell = table.selected_cell();
    if let Some((row, col)) = cell.and_then(|(row, col)| Some((row, del.data_col_ix(col)?))) {
        return Some(format_cell_edit_value(del.effective_value(row, col)));
    }
    let row = cell.map(|(row, _)| row).or(table.selected_row())?;
    del.block_of(row..row + 1, &del.visible_col_indices()).rows.first().map(line)
}

/// Keys that every grid understands: Shift with an arrow, and with the command key A and C.
/// Returns whether the key was used.
pub(super) fn handle_key(
    table: &Entity<TableState<GridTableDelegate>>,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if table.read(cx).delegate().editing.is_some() {
        return false;
    }
    let key = &event.keystroke;
    let step = match key.key.as_str() {
        "up" => (-1, 0),
        "down" => (1, 0),
        "left" => (0, -1),
        "right" => (0, 1),
        _ => (0, 0),
    };
    let secondary = key.modifiers.secondary(cx);
    if step != (0, 0) && key.modifiers.shift && !secondary && !key.modifiers.alt {
        table.update(cx, |table, cx| {
            let Some((row, col)) = table.selected_cell() else { return };
            let del = table.delegate();
            let columns = del.visible_col_indices().len() + usize::from(del.show_row_numbers);
            let to = (row.saturating_add_signed(step.0), col.saturating_add_signed(step.1));
            if to.0 < del.rows.len() && to.1 < columns {
                extend_range(table, to, cx);
                table.scroll_to_row(to.0, cx);
                table.scroll_to_col(to.1, cx);
            }
        });
        return true;
    }
    if !secondary || key.modifiers.shift || key.modifiers.alt {
        return false;
    }
    match key.key.as_str() {
        "a" => select_all(table, cx),
        "c" => {
            let Some(text) = selected_text(table.read(cx)) else { return false };
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            let _ = window;
        }
        _ => return false,
    }
    true
}

/// "Copy As", with everything that is not specific to a database.
pub fn copy_items(mut menu: PopupMenu, block: impl Fn(&App) -> Block + Clone + 'static) -> PopupMenu {
    for (format, label) in CopyFormat::ALL {
        let block = block.clone();
        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let block = block(cx);
            match block.as_format(format) {
                Ok(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    let size = format!("{} rows, {} columns", block.rows.len(), block.columns.len());
                    toast(window, cx, Status::Info, format!("Copied as {label}"), Some(size.into()));
                }
                Err(problem) => toast(window, cx, Status::Danger, "Nothing was copied", Some(problem.into())),
            }
        }));
    }
    menu
}

/// A grid that can only be read, with selecting and copying.
pub fn render_result_table(table: &Entity<TableState<GridTableDelegate>>) -> AnyElement {
    let keys = table.clone();
    div()
        .size_full()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .on_key_down(move |event, window, cx| {
            if handle_key(&keys, event, window, cx) {
                cx.stop_propagation();
            }
        })
        .child(DataTable::new(table).with_size(GRID_ROW_SIZE).header_row_height(px(36.0)).stripe(true).bordered(true))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn block(types: &[&str], rows: Value) -> Block {
        Block {
            columns: (0..types.len()).map(|ix| format!("c{ix}")).collect(),
            types: types.iter().map(ToString::to_string).collect(),
            rows: serde_json::from_value(rows).unwrap(),
            database: None,
        }
    }

    #[test]
    fn a_summary_is_exact_and_leaves_null_out() {
        let of = Summary::of(&block(
            &["numeric(30,2)", "text"],
            json!([["9007199254740993.01", "10"], [null, "x"], ["0.02", null], [3, "y"]]),
        ));
        assert_eq!((of.cells, of.nulls, of.numbers), (8, 2, 3));
        // The "10" is text, not a number.
        assert_eq!(of.sum.to_string(), "9007199254740996.03");
        assert_eq!(of.average().unwrap().to_string(), "3002399751580332.01");
        assert_eq!((of.least.as_deref(), of.greatest.as_deref()), (Some("0.02"), Some("9007199254740993.01")));
        assert!(Summary::of(&block(&["text"], json!([["a"], [null]]))).text() == "2 cells · 1 NULL");
    }

    #[test]
    fn dates_have_ends_but_no_sum() {
        let of = Summary::of(&block(&["DATE"], json!([["2026-03-01"], ["2025-12-31"]])));
        assert_eq!(of.text(), "2 cells · Min 2025-12-31 · Max 2026-03-01");
    }

    #[test]
    fn formats_keep_null_quotes_and_the_order_of_columns() {
        let of = block(&["int", "text"], json!([[1, "O'Neil"], [2, null], [1, "O'Neil"]]));
        assert_eq!(of.as_format(CopyFormat::ValueList).unwrap(), "(1, 'O''Neil', 2)");
        assert_eq!(of.as_format(CopyFormat::JsonLines).unwrap().lines().nth(1).unwrap(), r#"{"c0":2,"c1":null}"#);
        assert_eq!(of.as_format(CopyFormat::TextWithNames).unwrap().lines().next().unwrap(), "c0\tc1");
        let turned = of.transposed();
        assert_eq!(turned.columns, ["Column", "Row 1", "Row 2", "Row 3"]);
        assert_eq!(turned.rows[1], [json!("c1"), json!("O'Neil"), Value::Null, json!("O'Neil")]);
    }
}
