//! Reads a file into a table, after its first rows and its columns were looked at.

use std::path::PathBuf;
use std::sync::Arc;

use dbx_core::db::QueryResult;
use dbx_core::table_import::{TableImportConflictPolicy, TableImportSummary, TableImportTextEncoding};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::table::TableState;
use gpui_kit::{Context, Entity, Render, Window, div, prelude::*, px};
use prism_ui::prelude::*;

use super::engine::EngineSetup;
use super::{Job, Source, Tool, ToolKind, ToolPlace, field, line, page, switch};
use crate::app::local_engine::Workplace;
use crate::app::query_ops::empty_query_result;
use crate::app::{ImportPlan, ImportSettings, TransferEndpoint, plan_import_with, run_import_watched};
use crate::components::confirm_destructive_sql;
use crate::features::data_grid::GridTableDelegate;
use crate::features::data_grid::selection::{new_table, render_result_table};
use crate::platform::files::choose_file;

const ENCODINGS: [(TableImportTextEncoding, &str); 6] = [
    (TableImportTextEncoding::Auto, "Recognize"),
    (TableImportTextEncoding::Utf8, "UTF-8"),
    (TableImportTextEncoding::Windows1252, "Windows-1252"),
    (TableImportTextEncoding::Utf16Le, "UTF-16 LE"),
    (TableImportTextEncoding::Utf16Be, "UTF-16 BE"),
    (TableImportTextEncoding::Gbk, "GB18030"),
];
const CONFLICTS: [(TableImportConflictPolicy, &str); 3] = [
    (TableImportConflictPolicy::Error, "Stop at a row that is there"),
    (TableImportConflictPolicy::Skip, "Leave out rows that are there"),
    (TableImportConflictPolicy::UpdateExisting, "Update rows that are there"),
];

struct Review {
    plan: ImportPlan,
    /// The target and the type of every column of the file.
    fields: Vec<(Entity<InputState>, Entity<InputState>)>,
}

impl Review {
    fn plan(&self, cx: &gpui_kit::App) -> ImportPlan {
        let mut plan = self.plan.clone();
        for (column, (target, data_type)) in plan.columns.iter_mut().zip(&self.fields) {
            column.target = target.read(cx).value().trim().to_string();
            column.data_type = data_type.read(cx).value().trim().to_string();
        }
        plan
    }
}

pub struct ImportView {
    place: ToolPlace,
    file: Option<PathBuf>,
    /// Holds the text that came from the clipboard.
    pasted: Option<Arc<Workplace>>,
    settings: ImportSettings,
    table: Entity<InputState>,
    delimiter: Entity<InputState>,
    null_text: Entity<InputState>,
    sheet: Entity<InputState>,
    preview: Entity<TableState<GridTableDelegate>>,
    review: Option<Review>,
    engine: Entity<EngineSetup>,
    job: Option<Job>,
    writing: bool,
    written: (u64, Option<u64>),
    done: Option<TableImportSummary>,
    error: Option<String>,
}

impl Tool for ImportView {
    fn busy(&self) -> Option<&'static str> {
        self.job.as_ref().filter(|_| self.writing).map(|_| "an import that is not finished")
    }
}

impl ImportView {
    pub fn new(place: ToolPlace, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = |hint: &'static str, value: String| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(value))
        };
        let table = match &place.source {
            Source::Table { name, .. } => name.clone(),
            _ => String::new(),
        };
        let table = input("Existing or new", table);
        let delimiter = input("usual", String::new());
        let null_text = input("nothing", "\\N".into());
        let sheet = input("first", String::new());
        let mut delegate = GridTableDelegate::from_result(&empty_query_result());
        delegate.plain_menu = true;
        let preview = new_table(delegate, window, cx);
        let engine = cx.new(|_| EngineSetup::default());
        cx.observe(&engine, |_, _, cx| cx.notify()).detach();
        Self {
            place,
            file: None,
            pasted: None,
            settings: ImportSettings::default(),
            table,
            delimiter,
            null_text,
            sheet,
            preview,
            review: None,
            engine,
            job: None,
            writing: false,
            written: (0, None),
            done: None,
            error: None,
        }
    }

    fn extension(&self) -> String {
        let extension = self.file.as_ref().and_then(|file| file.extension());
        extension.map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default()
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = choose_file("Choose a CSV, TSV, JSON, JSON Lines, Excel or Parquet file", window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = chosen.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                this.pasted = None;
                this.take(path, window, cx);
            });
        })
        .detach();
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        if text.trim().is_empty() {
            self.error = Some("There is no text on the clipboard.".into());
            return cx.notify();
        }
        let extension = match text.trim_start().chars().next() {
            Some('[') => "json",
            Some('{') => "jsonl",
            _ if text.lines().next().is_some_and(|line| line.contains('\t')) => "tsv",
            _ => "csv",
        };
        let written = Workplace::new().and_then(|folder| {
            let path = folder.path().join(format!("Clipboard.{extension}"));
            std::fs::write(&path, text).map_err(|error| error.to_string()).map(|()| (folder, path))
        });
        match written {
            Ok((folder, path)) => {
                self.pasted = Some(Arc::new(folder));
                self.take(path, window, cx);
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }

    fn take(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.table.read(cx).value().is_empty() {
            let stem = path.file_stem().map(|stem| stem.to_string_lossy().to_lowercase()).unwrap_or_default();
            let name: String = stem.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
            self.table.update(cx, |table, cx| table.set_value(name, window, cx));
        }
        self.file = Some(path);
        self.look(window, cx);
    }

    /// Reads the first rows and proposes where the columns go.
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.error, self.done, self.review) = (None, None, None);
        let (Some(path), Some(config)) = (self.file.clone(), self.place.config.clone()) else { return cx.notify() };
        if self.extension() == "parquet" && !EngineSetup::is_ready(cx) {
            return cx.notify();
        }
        let table = self.table.read(cx).value().trim().to_string();
        if table.is_empty() {
            self.error = Some("Enter the table the rows go to.".into());
            return cx.notify();
        }
        self.settings.delimiter = self.delimiter.read(cx).value().to_string();
        self.settings.null_text = self.null_text.read(cx).value().to_string();
        self.settings.sheet = self.sheet.read(cx).value().to_string();
        let settings = self.settings.clone();
        let target = TransferEndpoint {
            connection_id: config.id.clone(),
            database: self.place.database.clone(),
            schema: self.place.schema.clone(),
        };
        self.writing = false;
        self.job = Some(Job::start(
            window,
            cx,
            move |state, _: futures::channel::mpsc::UnboundedSender<()>, _| async move {
                plan_import_with(state, target, table, path, settings).await
            },
            |_, _, _, _| {},
            |this: &mut Self, result, window, cx| {
                this.job = None;
                match result {
                    Ok((plan, first)) => {
                        let rows = first.rows.into_iter().take(200).collect();
                        let columns = first.columns;
                        let result = QueryResult { columns, rows, ..empty_query_result() };
                        this.preview.update(cx, |table, cx| {
                            table.delegate_mut().update_result(&result);
                            table.refresh(cx);
                        });
                        this.show(plan, window, cx);
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn show(&mut self, plan: ImportPlan, window: &mut Window, cx: &mut Context<Self>) {
        let mut field = |text: &str, hint: &'static str| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(text.to_string()));
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            input
        };
        let columns = plan.columns.iter();
        let fields = columns.map(|c| (field(&c.target, "Not imported"), field(&c.data_type, "Type"))).collect();
        self.review = Some(Review { plan, fields });
    }

    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config) = self.place.config.clone() else { return };
        let Some(review) = &self.review else { return };
        let mut plan = review.plan(cx);
        plan.settings = self.settings.clone();
        if config.read_only {
            self.error = Some("The connection is read-only.".into());
            return cx.notify();
        }
        let replace = plan.settings.replace && plan.table_exists;
        if !replace && !config.is_production {
            return self.write(plan, window, cx);
        }
        let what = if replace { "All rows are deleted first. " } else { "" };
        let place = if config.is_production { " (production)" } else { "" };
        let summary = format!("{what}Rows are written to {} on {}{place}.", plan.table, config.name);
        let this = cx.entity().downgrade();
        let title = if replace { "Replace the rows of this table?" } else { "Write to production?" };
        confirm_destructive_sql(window, cx, title, summary, "Import", move |window, cx| {
            let _ = this.update(cx, |this, cx| this.write(plan.clone(), window, cx));
        });
    }

    fn write(&mut self, plan: ImportPlan, window: &mut Window, cx: &mut Context<Self>) {
        (self.error, self.done, self.written, self.writing) = (None, None, (0, None), true);
        self.job = Some(Job::start(
            window,
            cx,
            move |state, events, cancel| async move {
                let report = move |rows, all| {
                    let _ = events.unbounded_send((rows, all));
                };
                run_import_watched(state, plan, report, cancel).await
            },
            |this: &mut Self, events, _, cx| {
                this.written = events.last().copied().unwrap_or(this.written);
                cx.notify();
            },
            |this, result, _, cx| {
                (this.job, this.writing) = (None, false);
                match result {
                    Ok(done) => (this.done, this.review) = (Some(done), None),
                    // Groups of rows are written one after the other, and each stays.
                    Err(error) if this.written.0 > 0 => {
                        let rows = this.written.0;
                        this.error =
                            Some(format!("{error} At least {rows} rows were written before and are still there."));
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn mapping(&self, review: &Review, cx: &Context<Self>) -> gpui_kit::AnyElement {
        let plan = review.plan(cx);
        let ddl = plan.create_table_sql();
        let says = if plan.table_exists {
            format!("Into the table {}. Clear a target to leave its column out.", plan.table)
        } else {
            format!("{} is a new table. Names and types can be changed.", plan.table)
        };
        let cell = |width: f32| div().w(px(width)).flex_shrink_0();
        let blocked = ddl.is_err() || plan.columns.iter().all(|column| column.target.is_empty());
        div()
            .size_full()
            .overflow_y_scrollbar()
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(Text::caption(says).tone(Tone::Secondary))
            .children(plan.columns.iter().zip(&review.fields).map(|(column, (target, data_type))| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(cell(130.0).child(Text::caption(column.source.clone()).truncate()))
                    .child(cell(130.0).child(control_sized(Input::new(target), ControlSize::Small, cx)))
                    .child(cell(120.0).child(control_sized(
                        Input::new(data_type).disabled(plan.table_exists),
                        ControlSize::Small,
                        cx,
                    )))
            }))
            .children(ddl.err().map(|error| Banner::new(Status::Warning, error)))
            .child(
                div().pt(px(6.0)).child(
                    Button::new("import-write", "Import")
                        .primary()
                        .small()
                        .disabled(blocked || self.job.is_some())
                        .on_click(cx.listener(|view, _, window, cx| view.ask(window, cx))),
                ),
            )
            .into_any_element()
    }
}

impl Render for ImportView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let extension = self.extension();
        let delimited = matches!(extension.as_str(), "csv" | "tsv" | "txt");
        let excel = extension.starts_with("xls");
        let needs_engine = extension == "parquet" && !EngineSetup::is_ready(cx);
        let set = |change: fn(&mut ImportSettings, bool)| {
            let this = this.clone();
            move |on: bool, _: &mut Window, cx: &mut gpui_kit::App| {
                let _ = this.update(cx, |view, cx| {
                    change(&mut view.settings, on);
                    cx.notify();
                });
            }
        };
        let name = match (&self.file, &self.pasted) {
            (_, Some(_)) => "The clipboard".to_string(),
            (Some(file), None) => file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
            (None, None) => "No file yet".into(),
        };
        let (on_encoding, on_conflict) = (this.clone(), this.clone());
        let busy = self.job.is_some();
        let settings = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                line()
                    .child(
                        Button::new("import-choose", "Choose File…")
                            .outline()
                            .small()
                            .disabled(busy)
                            .on_click(cx.listener(|view, _, window, cx| view.choose(window, cx))),
                    )
                    .child(
                        Button::new("import-paste", "From Clipboard")
                            .outline()
                            .small()
                            .disabled(busy)
                            .on_click(cx.listener(|view, _, window, cx| view.paste(window, cx))),
                    )
                    .child(Text::caption(name))
                    .child(field("Into table", &self.table, 170.0, cx))
                    .when(self.file.is_some(), |d| {
                        d.child(
                            Button::new("import-look", "Read Again")
                                .ghost()
                                .small()
                                .disabled(busy || needs_engine)
                                .on_click(cx.listener(|view, _, window, cx| view.look(window, cx))),
                        )
                    })
                    .when(busy, |d| {
                        d.child(Button::new("import-stop", "Cancel").outline().small().on_click(cx.listener(
                            |view, _, _, _| {
                                if let Some(job) = &view.job {
                                    job.cancel();
                                }
                            },
                        )))
                    }),
            )
            .when(delimited || excel, |d| {
                d.child(
                    line()
                        .when(delimited, |d| {
                            d.child(field("Separator", &self.delimiter, 60.0, cx))
                                .child(field("NULL is", &self.null_text, 70.0, cx))
                                .child(
                                    Picker::new("import-encoding", "Encoding")
                                        .size(ControlSize::Small)
                                        .options(ENCODINGS.map(|(_, name)| name))
                                        .selected(
                                            ENCODINGS.iter().position(|e| e.0 == self.settings.encoding).unwrap_or(0),
                                        )
                                        .on_select(move |ix, _, cx| {
                                            let _ = on_encoding.update(cx, |view, cx| {
                                                view.settings.encoding = ENCODINGS[ix].0;
                                                cx.notify();
                                            });
                                        }),
                                )
                        })
                        .when(excel, |d| d.child(field("Sheet", &self.sheet, 110.0, cx)))
                        .child(switch(
                            "import-header",
                            "Names in the first line",
                            self.settings.header,
                            set(|settings, on| settings.header = on),
                        ))
                        .child(switch(
                            "import-empty",
                            "Empty is NULL",
                            self.settings.empty_is_null,
                            set(|settings, on| settings.empty_is_null = on),
                        )),
                )
            })
            .when(self.review.is_some(), |d| {
                d.child(
                    line()
                        .child(
                            Picker::new("import-conflict", "Same key")
                                .size(ControlSize::Small)
                                .options(CONFLICTS.map(|(_, name)| name))
                                .selected(CONFLICTS.iter().position(|c| c.0 == self.settings.conflict).unwrap_or(0))
                                .on_select(move |ix, _, cx| {
                                    let _ = on_conflict.update(cx, |view, cx| {
                                        view.settings.conflict = CONFLICTS[ix].0;
                                        cx.notify();
                                    });
                                }),
                        )
                        .child(switch(
                            "import-go-on",
                            "Leave out refused rows and list them",
                            self.settings.continue_on_error,
                            set(|settings, on| settings.continue_on_error = on),
                        ))
                        .child(switch(
                            "import-replace",
                            "Delete the rows of the table first",
                            self.settings.replace,
                            set(|settings, on| settings.replace = on),
                        )),
                )
            })
            .when(needs_engine, |d| d.child(self.engine.clone()))
            .when(busy, |d| {
                let (rows, all) = self.written;
                d.child(Text::caption(match (self.writing, all) {
                    (false, _) => "Reading the file…".to_string(),
                    (true, Some(all)) => format!("{rows} of {all} rows are written…"),
                    (true, None) => format!("{rows} rows are written…"),
                }))
            })
            .children(self.error.clone().map(|error| Banner::new(Status::Danger, error)));
        let done = self.done.as_ref().map(|done| {
            let more = if done.failures_truncated { " The list is not complete." } else { "" };
            div()
                .size_full()
                .overflow_y_scrollbar()
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(Text::new(format!("{} of {} rows were imported.", done.rows_imported, done.total_rows)))
                .when(done.rows_failed > 0, |d| {
                    d.child(Banner::new(Status::Warning, format!("{} rows were refused.{more}", done.rows_failed)))
                        .children(done.failures.iter().map(|f| Text::caption(format!("Row {}: {}", f.row, f.error))))
                })
        });
        let result = match (&self.review, done) {
            (_, Some(done)) => done.into_any_element(),
            (Some(review), None) => h_resizable("import-split")
                .child(resizable_panel().size(px(430.0)).child(self.mapping(review, cx)))
                .child(resizable_panel().child(render_result_table(&self.preview)))
                .into_any_element(),
            (None, None) => {
                EmptyState::new(IconName::Download, "Choose a file to see its first rows").into_any_element()
            }
        };
        page(ToolKind::Import, "A file into a table, looked at before anything is written", settings, result, cx)
    }
}
