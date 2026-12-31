//! Writes a data dictionary of a database.

use gpui_kit::component::input::InputState;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{Context, Entity, Render, Window, div, prelude::*, px};
use prism_ui::prelude::*;

use super::{Job, Tool, ToolKind, ToolPlace, field, line, page, problems, switch};
use crate::app::catalog::Place;
use crate::app::dictionary::{DictionaryFormat, DictionaryOptions, Written, write_dictionary};
use crate::platform::files::choose_new_file;

pub struct DictionaryView {
    place: ToolPlace,
    schema: Entity<InputState>,
    tables: Entity<InputState>,
    options: DictionaryOptions,
    job: Option<Job>,
    at: String,
    done: Option<(Written, std::path::PathBuf)>,
    error: Option<String>,
}

impl Tool for DictionaryView {}

impl DictionaryView {
    pub fn new(place: ToolPlace, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let schema = place.schema.clone();
        let schema = cx.new(|cx| InputState::new(window, cx).placeholder("All schemas").default_value(schema));
        let tables = cx.new(|cx| InputState::new(window, cx).placeholder("All tables, or: orders, log_*"));
        let options = DictionaryOptions {
            format: DictionaryFormat::Html,
            tables: String::new(),
            indexes: true,
            definitions: true,
            routines: true,
        };
        Self { place, schema, tables, options, job: None, at: String::new(), done: None, error: None }
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config) = self.place.config.clone() else { return };
        (self.done, self.error) = (None, None);
        let place =
            Place { database: self.place.database.clone(), schema: self.schema.read(cx).value().trim().to_string() };
        let options = DictionaryOptions { tables: self.tables.read(cx).value().to_string(), ..self.options.clone() };
        let name = if place.database.is_empty() { config.name.clone() } else { place.database.clone() };
        let name = std::path::Path::new(&name).file_stem().map_or(name.clone(), |stem| stem.to_string_lossy().into());
        let chosen = choose_new_file(&format!("{name}-dictionary.{}", options.format.extension()), window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = chosen.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let to = path.clone();
                this.job = Some(Job::start(
                    window,
                    cx,
                    move |state, events, cancel| async move {
                        let report = move |at| drop(events.unbounded_send(at));
                        crate::app::connect_connection(state.clone(), config.clone()).await?;
                        write_dictionary(&state, &config, &place, &options, &to, report, &cancel).await
                    },
                    |this: &mut Self, at, _, cx| {
                        this.at = at.last().cloned().unwrap_or_default();
                        cx.notify();
                    },
                    move |this, result, _, cx| {
                        this.job = None;
                        match result {
                            Ok(written) => this.done = Some((written, path)),
                            Err(problem) => this.error = Some(problem),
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

impl Render for DictionaryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let set = |change: fn(&mut DictionaryOptions, bool)| {
            let this = this.clone();
            move |on: bool, _: &mut Window, cx: &mut gpui_kit::App| {
                let _ = this.update(cx, |view, cx| {
                    change(&mut view.options, on);
                    cx.notify();
                });
            }
        };
        let on_format = this.clone();
        let button = if self.job.is_some() {
            Button::new("dictionary-stop", "Cancel").outline().small().on_click(cx.listener(|view, _, _, _| {
                if let Some(job) = &view.job {
                    job.cancel();
                }
            }))
        } else {
            Button::new("dictionary-start", "Write…")
                .primary()
                .small()
                .on_click(cx.listener(|view, _, window, cx| view.start(window, cx)))
        };
        let settings = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                line()
                    .child(field("Schema", &self.schema, 150.0, cx))
                    .child(field("Tables", &self.tables, 230.0, cx))
                    .child(
                        Picker::new("dictionary-format", "Format")
                            .size(ControlSize::Small)
                            .options(DictionaryFormat::ALL.map(DictionaryFormat::title))
                            .selected(usize::from(self.options.format == DictionaryFormat::Markdown))
                            .on_select(move |ix, _, cx| {
                                let _ = on_format.update(cx, |view, cx| {
                                    view.options.format = DictionaryFormat::ALL[ix];
                                    cx.notify();
                                });
                            }),
                    )
                    .child(button),
            )
            .child(
                line()
                    .child(switch("dictionary-indexes", "Indexes", self.options.indexes, set(|o, on| o.indexes = on)))
                    .child(switch(
                        "dictionary-definitions",
                        "Definitions of views",
                        self.options.definitions,
                        set(|o, on| o.definitions = on),
                    ))
                    .child(switch(
                        "dictionary-routines",
                        "Routines, triggers, sequences",
                        self.options.routines,
                        set(|o, on| o.routines = on),
                    )),
            )
            .child(
                Text::caption("Descriptions are the comments in the database. No row is read.").tone(Tone::Secondary),
            );
        let result = div()
            .size_full()
            .overflow_y_scrollbar()
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .when(self.job.is_some(), |d| d.child(Text::new(format!("Reading {}…", self.at))))
            .children(self.error.clone().map(|error| Banner::new(Status::Danger, error)))
            .children(self.done.as_ref().map(|(written, path)| {
                let reveal = path.clone();
                let counts = format!(
                    "{} tables, {} views and {} other objects are described.",
                    written.tables, written.views, written.routines
                );
                let undescribed =
                    format!("{} of {} columns have no comment in the database.", written.undescribed, written.columns);
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(8.0))
                    .child(Text::new(counts))
                    .child(Text::caption(undescribed).tone(Tone::Secondary))
                    .child(Text::caption(path.display().to_string()).tone(Tone::Secondary))
                    .children(problems(&written.warnings, cx))
                    .child(
                        Button::new("dictionary-reveal", "Show in Folder")
                            .outline()
                            .small()
                            .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                    )
            }));
        page(ToolKind::Dictionary, "Tables, columns, keys and routines as a document", settings, result, cx)
    }
}
