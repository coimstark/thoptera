//! Writes the rows of a table or a query into a file.

use gpui_kit::component::input::InputState;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{Context, Entity, Render, Window, div, prelude::*, px};
use prism_ui::prelude::*;

use super::engine::EngineSetup;
use super::{Job, Source, Tool, ToolKind, ToolPlace, field, line, page, switch};
use crate::app::export::{ExportOptions, Exported, FileFormat, Rows, Statement, export_rows};
use crate::app::search::is_meant;
use crate::features::data_grid::selection::Block;
use crate::platform::files::choose_new_file;

pub struct ExportView {
    place: ToolPlace,
    options: ExportOptions,
    /// All rows of the source, not only those that are here.
    all: bool,
    columns: Entity<InputState>,
    delimiter: Entity<InputState>,
    null_text: Entity<InputState>,
    table: Entity<InputState>,
    engine: Entity<EngineSetup>,
    job: Option<Job>,
    written: u64,
    done: Option<Exported>,
    error: Option<String>,
}

impl Tool for ExportView {
    fn busy(&self) -> Option<&'static str> {
        self.job.as_ref().map(|_| "an export that is not finished")
    }
}

impl ExportView {
    pub fn new(place: ToolPlace, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = |hint: &'static str, value: String| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(value))
        };
        let table = match &place.source {
            Source::Table { name, .. } => name.clone(),
            _ => "rows".into(),
        };
        let columns = input("All columns, or: price, date_*", String::new());
        let delimiter = input(",", ",".into());
        let null_text = input("empty", String::new());
        let table = input("Table", table);
        let engine = cx.new(|_| EngineSetup::default());
        cx.observe(&engine, |_, _, cx| cx.notify()).detach();
        let all = match &place.source {
            Source::Table { selected, .. } => !selected,
            Source::Query { sql, selected, .. } => sql.is_some() && !selected,
            Source::None => false,
        };
        let options = ExportOptions::default();
        let (job, done, error) = (None, None, None);
        Self { place, options, all, columns, delimiter, null_text, table, engine, job, written: 0, done, error }
    }

    fn block(&self) -> Option<(&Block, bool)> {
        match &self.place.source {
            Source::Table { block, selected, .. } | Source::Query { block, selected, .. } => Some((block, *selected)),
            Source::None => None,
        }
    }

    /// The rows as they are chosen now.
    fn rows(&self, cx: &Context<Self>) -> Result<Rows, String> {
        let (block, _) = self.block().ok_or("There are no rows to export.")?;
        let wanted = self.columns.read(cx).value().to_string();
        let places: Vec<usize> = (0..block.columns.len())
            .filter(|ix| wanted.trim().is_empty() || is_meant(&block.columns[*ix], &wanted))
            .collect();
        if places.is_empty() {
            return Err("No column has such a name.".into());
        }
        let some = places.len() < block.columns.len();
        if !self.all {
            let pick = |list: &[String]| places.iter().filter_map(|ix| list.get(*ix).cloned()).collect();
            let rows = block.rows.iter().map(|row| places.iter().filter_map(|ix| row.get(*ix).cloned()).collect());
            return Ok(Rows::Here { columns: pick(&block.columns), types: pick(&block.types), rows: rows.collect() });
        }
        let config = self.place.config.clone().ok_or("The connection is gone.")?;
        let (database, schema) = (self.place.database.clone(), self.place.schema.clone());
        let statement = match &self.place.source {
            Source::Table { name, filter, .. } => {
                let statement = Statement::table(config, database, schema, name, filter);
                let names: Vec<_> = places.iter().map(|ix| block.columns[*ix].clone()).collect();
                if some { statement.with_columns(&names) } else { statement }
            }
            Source::Query { sql: Some(sql), .. } if some => {
                let from = crate::app::profile::relation_of_query(sql, config.db_type);
                let from = from.ok_or("Only one statement that reads can be exported completely.")?;
                let sql = format!("SELECT * FROM {from}");
                let names: Vec<_> = places.iter().map(|ix| block.columns[*ix].clone()).collect();
                Statement { config, database, schema, sql }.with_columns(&names)
            }
            Source::Query { sql: Some(sql), .. } => {
                let sql = sql.trim().trim_end_matches(';').to_string();
                Statement { config, database, schema, sql }
            }
            _ => return Err("Only one statement that reads can be exported completely.".into()),
        };
        Ok(Rows::Statement(Box::new(statement)))
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.error, self.done, self.written) = (None, None, 0);
        let rows = match self.rows(cx) {
            Ok(rows) => rows,
            Err(error) => {
                self.error = Some(error);
                return cx.notify();
            }
        };
        let delimiter = self.delimiter.read(cx).value().to_string();
        let delimiter = match delimiter.as_str() {
            "\\t" | "tab" => Some('\t'),
            text => text.chars().next().filter(|c| text.chars().count() == 1 && !c.is_alphanumeric() && *c != '"'),
        };
        let Some(delimiter) = delimiter else {
            self.error = Some("The separator is one character, such as , or ; or \\t.".into());
            return cx.notify();
        };
        let options = ExportOptions {
            delimiter,
            null_text: self.null_text.read(cx).value().to_string(),
            table: self.table.read(cx).value().trim().to_string(),
            ..self.options.clone()
        };
        if options.format == FileFormat::Sql && options.table.is_empty() {
            self.error = Some("Enter the table of the INSERT statements.".into());
            return cx.notify();
        }
        let title = self.place.source.title().unwrap_or("rows").to_string();
        let chosen = choose_new_file(&format!("{title}.{}", options.format.extension()), window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = chosen.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                this.job = Some(Job::start(
                    window,
                    cx,
                    move |state, events, cancel| async move {
                        let report = move |rows| {
                            let _ = events.unbounded_send(rows);
                        };
                        export_rows(state, rows, options, path, report, cancel).await
                    },
                    |this: &mut Self, rows, _, cx| {
                        this.written = rows.last().copied().unwrap_or(this.written);
                        cx.notify();
                    },
                    |this, result, _, cx| {
                        this.job = None;
                        match result {
                            Ok(done) => this.done = Some(done),
                            Err(error) => this.error = Some(error),
                        }
                        cx.notify();
                    },
                ));
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ExportView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let format = self.options.format;
        let formats = FileFormat::ALL;
        let set = |change: fn(&mut ExportOptions, bool)| {
            let this = this.clone();
            move |on: bool, _: &mut Window, cx: &mut gpui_kit::App| {
                let _ = this.update(cx, |view, cx| {
                    change(&mut view.options, on);
                    cx.notify();
                });
            }
        };
        let here = match self.block() {
            Some((block, true)) => format!("Selection: {} rows, {} columns", block.rows.len(), block.columns.len()),
            Some((block, false)) => format!("The {} loaded rows", block.rows.len()),
            None => String::new(),
        };
        let can_all = match &self.place.source {
            Source::Table { .. } => true,
            Source::Query { sql, .. } => sql.is_some(),
            Source::None => false,
        };
        let what = match &self.place.source {
            Source::Table { name, filter, .. } if filter.is_empty() => format!("All rows of {name}"),
            Source::Table { name, .. } => format!("All rows of {name} with this filter"),
            _ => "All rows of the statement, which runs again".into(),
        };
        let choices: Vec<String> = if can_all { vec![what, here] } else { vec![here] };
        let (on_format, on_rows) = (this.clone(), this.clone());
        let needs_engine = format == FileFormat::Parquet && !EngineSetup::is_ready(cx);
        let button = if self.job.is_some() {
            Button::new("export-stop", "Cancel").outline().small().on_click(cx.listener(|view, _, _, _| {
                if let Some(job) = &view.job {
                    job.cancel();
                }
            }))
        } else {
            Button::new("export-start", "Export…")
                .primary()
                .small()
                .disabled(needs_engine)
                .on_click(cx.listener(|view, _, window, cx| view.start(window, cx)))
        };
        let settings = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                line()
                    .child(
                        Picker::new("export-rows", "Rows")
                            .size(ControlSize::Small)
                            .options(choices)
                            .selected(usize::from(can_all && !self.all))
                            .on_select(move |ix, _, cx| {
                                let _ = on_rows.update(cx, |view, cx| {
                                    view.all = can_all && ix == 0;
                                    cx.notify();
                                });
                            }),
                    )
                    .child(field("Columns", &self.columns, 230.0, cx)),
            )
            .child(
                line()
                    .child(
                        Picker::new("export-format", "Format")
                            .size(ControlSize::Small)
                            .options(formats.map(FileFormat::title))
                            .selected(formats.iter().position(|known| *known == format).unwrap_or(0))
                            .on_select(move |ix, _, cx| {
                                let _ = on_format.update(cx, |view, cx| {
                                    view.options.format = formats[ix];
                                    cx.notify();
                                });
                            }),
                    )
                    .when(format == FileFormat::Csv, |d| d.child(field("Separator", &self.delimiter, 44.0, cx)))
                    .when(format.is_delimited(), |d| {
                        d.child(field("NULL as", &self.null_text, 80.0, cx))
                            .child(switch(
                                "export-header",
                                "Names in the first line",
                                self.options.header,
                                set(|options, on| options.header = on),
                            ))
                            .child(switch(
                                "export-mark",
                                "Mark UTF-8 for Excel",
                                self.options.byte_order_mark,
                                set(|options, on| options.byte_order_mark = on),
                            ))
                            .child(switch(
                                "export-guard",
                                "Disarm formulas with '",
                                self.options.guard_formulas,
                                set(|options, on| options.guard_formulas = on),
                            ))
                    })
                    .when(format == FileFormat::Sql, |d| d.child(field("Into table", &self.table, 160.0, cx)))
                    .child(button),
            )
            .when(needs_engine, |d| d.child(self.engine.clone()));
        let result = div()
            .size_full()
            .overflow_y_scrollbar()
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .when(self.job.is_some(), |d| d.child(Text::new(format!("{} rows are written…", self.written))))
            .children(self.done.as_ref().map(|done| {
                let path = done.path.clone();
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(8.0))
                    .child(Text::new(format!("{} rows were exported.", done.rows)))
                    .child(Text::caption(done.path.display().to_string()).tone(Tone::Secondary))
                    .children(done.note.clone().map(|note| Banner::new(Status::Info, note)))
                    .child(
                        Button::new("export-reveal", "Show in Folder")
                            .outline()
                            .small()
                            .on_click(move |_, _, cx| cx.reveal_path(&path)),
                    )
            }))
            .children(self.error.clone().map(|error| Banner::new(Status::Danger, error)));
        page(ToolKind::Export, "Rows into a file that other programs read", settings, result, cx)
    }
}
