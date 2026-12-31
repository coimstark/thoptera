//! Tools that work on a whole database, each in a tab of its own. They share how they are opened,
//! how they run in the background and how their pages look.

pub mod compare;
pub mod dependencies;
pub mod dictionary;
pub mod engine;
pub mod export;
pub mod generate;
pub mod import;
pub mod profile;
pub mod search;

use std::rc::Rc;
use std::sync::Arc;

use dbx_core::connection::AppState;
use dbx_core::models::connection::ConnectionConfig;
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    Action, AnyElement, AnyView, App, Context, Entity, Render, Task, WeakEntity, Window, div, prelude::*, px,
};
use prism_ui::prelude::*;
use tokio_util::sync::CancellationToken;

use crate::app::AppServices;
use crate::app::export::Statement;
use crate::components::{NavIcon, NavIconKind};
use crate::features::data_grid::selection::Block;
use crate::tasks::DbRuntime;
use crate::theme::NavicatPalette;
use crate::workspace::ThopteraWorkspace;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolKind {
    Search,
    Profile,
    Export,
    Import,
    Compare,
    Dependencies,
    Dictionary,
    Generate,
}

impl ToolKind {
    pub const ALL: [Self; 8] = [
        Self::Search,
        Self::Profile,
        Self::Export,
        Self::Import,
        Self::Compare,
        Self::Dependencies,
        Self::Dictionary,
        Self::Generate,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Search => "Find in Database",
            Self::Profile => "Data Profile",
            Self::Export => "Export",
            Self::Import => "Import",
            Self::Compare => "Compare Rows",
            Self::Dependencies => "Dependencies",
            Self::Dictionary => "Data Dictionary",
            Self::Generate => "Generate Data",
        }
    }

    pub fn icon(self) -> NavIconKind {
        match self {
            Self::Search => NavIconKind::Others,
            Self::Profile => NavIconKind::Monitor,
            Self::Export => NavIconKind::Export,
            Self::Import => NavIconKind::Import,
            Self::Compare => NavIconKind::GridView,
            Self::Dependencies => NavIconKind::Model,
            Self::Dictionary => NavIconKind::Info,
            Self::Generate => NavIconKind::AddRow,
        }
    }

    /// It works on the rows of one document, so that each of them can have its own tab.
    pub fn is_about_rows(self) -> bool {
        matches!(self, Self::Profile | Self::Export | Self::Compare)
    }

    /// Whether it needs an open connection to begin with.
    pub fn needs_connection(self) -> bool {
        true
    }
}

/// Opens a tool for the connection of the document in front.
#[derive(Clone, Debug, PartialEq, Eq, Action)]
#[action(namespace = thoptera, no_json)]
pub struct OpenTool(pub ToolKind);

/// Where a tool begins: the connection, database and schema of the document in front.
#[derive(Clone)]
pub struct ToolPlace {
    pub config: Option<ConnectionConfig>,
    pub database: String,
    pub schema: String,
    pub source: Source,
    pub workspace: WeakEntity<ThopteraWorkspace>,
}

impl ToolPlace {
    pub fn block(&self) -> Option<&Block> {
        match &self.source {
            Source::Table { block, .. } | Source::Query { block, .. } => Some(block),
            Source::None => None,
        }
    }

    /// The statement that returns all rows of the source, or some of its columns.
    pub fn statement(&self, columns: Option<&[String]>) -> Result<Statement, String> {
        const ONE: &str = "Only one statement that reads can be read completely.";
        let config = self.config.clone().ok_or("The connection is gone.")?;
        let (database, schema) = (self.database.clone(), self.schema.clone());
        let all = match &self.source {
            Source::Table { name, filter, .. } => Statement::table(config, database, schema, name, filter),
            Source::Query { sql: Some(sql), .. } if columns.is_some() => {
                let from = crate::app::profile::relation_of_query(sql, config.db_type).ok_or(ONE)?;
                Statement { config, database, schema, sql: format!("SELECT * FROM {from}") }
            }
            Source::Query { sql: Some(sql), .. } => {
                let sql = sql.trim().trim_end_matches(';').to_string();
                Statement { config, database, schema, sql }
            }
            _ => return Err(ONE.into()),
        };
        Ok(match columns {
            Some(columns) => all.with_columns(columns),
            None => all,
        })
    }

    /// The source in words, with its connection.
    pub fn label(&self) -> String {
        let source = self.source.title().unwrap_or("nothing");
        match &self.config {
            Some(config) => format!("{source} · {}", config.name),
            None => source.to_string(),
        }
    }
}

/// The rows a tool begins with: those of the document in front.
#[derive(Clone, Default)]
pub enum Source {
    #[default]
    None,
    Table {
        name: String,
        /// The filter of the grid, without `WHERE`.
        filter: String,
        /// The columns of the primary key.
        key: Vec<String>,
        /// The rows that are loaded, or the selected ones.
        block: Block,
        /// Something is selected.
        selected: bool,
    },
    Query {
        title: String,
        /// What was run, if it was one statement that reads.
        sql: Option<String>,
        /// The rows that are loaded, or the selected ones.
        block: Block,
        selected: bool,
        /// The result was cut.
        cut: bool,
    },
}

impl Source {
    pub fn title(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Table { name, .. } => Some(name),
            Self::Query { title, .. } => Some(title),
        }
    }
}

/// A view that can stand in a tab.
pub trait Tool: Render {
    /// What would be lost when the tab closes now.
    fn busy(&self) -> Option<&'static str> {
        None
    }
}

type Busy = Rc<dyn Fn(&App) -> Option<&'static str>>;

/// A tab with a tool in it.
#[derive(Clone)]
pub struct ToolTab {
    pub kind: ToolKind,
    pub title: SharedString,
    pub connection_id: Option<String>,
    pub database: String,
    pub view: AnyView,
    busy: Busy,
}

impl ToolTab {
    pub fn new<T: Tool>(kind: ToolKind, place: &ToolPlace, view: Entity<T>) -> Self {
        let weak = view.downgrade();
        Self {
            kind,
            title: match place.source.title().filter(|_| kind.is_about_rows()) {
                Some(source) => format!("{}: {source}", kind.title()).into(),
                None => kind.title().into(),
            },
            connection_id: place.config.as_ref().map(|cfg| cfg.id.clone()),
            database: place.database.clone(),
            busy: Rc::new(move |cx| weak.upgrade()?.read(cx).busy()),
            view: view.into(),
        }
    }

    pub fn busy(&self, cx: &App) -> Option<&'static str> {
        (self.busy)(cx)
    }
}

/// Work in the background that belongs to a view. It is cancelled when it is dropped, so with its tab.
pub struct Job {
    cancel: CancellationToken,
    _task: Task<()>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Job {
    /// Runs `work` on the runtime of the databases. Events arrive in groups, so that a fast sender
    /// does not make the window draw for each of them.
    pub fn start<V, E, T, Fut>(
        window: &Window,
        cx: &mut Context<V>,
        work: impl FnOnce(Arc<AppState>, UnboundedSender<E>, CancellationToken) -> Fut + Send + 'static,
        on_events: impl Fn(&mut V, Vec<E>, &mut Window, &mut Context<V>) + 'static,
        on_done: impl FnOnce(&mut V, Result<T, String>, &mut Window, &mut Context<V>) + 'static,
    ) -> Self
    where
        V: 'static,
        E: Send + 'static,
        T: Send + 'static,
        Fut: Future<Output = Result<T, String>> + Send + 'static,
    {
        let cancel = CancellationToken::new();
        let (sender, mut events) = unbounded();
        let state = cx.global::<AppServices>().app_state();
        let running = state.map(|state| {
            let work = move |cancel| work(state, sender, cancel);
            cx.global::<DbRuntime>().run(cancel.clone(), work)
        });
        let task = cx.spawn_in(window, async move |view, cx| {
            while let Some(first) = events.next().await {
                let mut group = vec![first];
                while let Ok(event) = events.try_recv() {
                    group.push(event);
                }
                if view.update_in(cx, |view, window, cx| on_events(view, group, window, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
            }
            let result = match running {
                Ok(running) => running.await,
                Err(problem) => Err(problem),
            };
            let _ = view.update_in(cx, |view, window, cx| on_done(view, result, window, cx));
        });
        Self { cancel, _task: task }
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

/// The page of a tool: a title, a line that says what it does, settings and the result.
pub(crate) fn page(
    kind: ToolKind,
    says: &'static str,
    settings: impl IntoElement,
    result: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let c = *cx.prism().colors();
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(8.0))
                .min_h(px(34.0))
                .px(px(12.0))
                .bg(pal.toolbar_bg.hsla())
                .border_b_1()
                .border_color(pal.separator.hsla())
                .child(NavIcon::new(kind.icon()).size(15.0))
                .child(Text::headline(kind.title()))
                .child(div().min_w_0().child(Text::caption(says).tone(Tone::Secondary).truncate())),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap(px(8.0))
                .p(px(12.0))
                .border_b_1()
                .border_color(pal.separator.hsla())
                .child(settings),
        )
        .child(div().flex_1().min_h_0().child(result))
        .into_any_element()
}

/// Settings beside each other, which go to the next line where they do not fit.
pub(crate) fn line() -> gpui_kit::Div {
    div().flex().flex_wrap().items_center().gap_x(px(12.0)).gap_y(px(8.0))
}

pub(crate) fn field(label: &'static str, input: &Entity<InputState>, width: f32, cx: &App) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(Text::caption(label).tone(Tone::Secondary))
        .child(div().w(px(width)).child(control_sized(Input::new(input), ControlSize::Small, cx)))
        .into_any_element()
}

/// A switch with its label.
pub(crate) fn switch(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let label = label.into();
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .child(Switch::new(id).accessibility_label(label.clone()).checked(on).on_change(on_change))
        .child(Text::caption(label))
        .into_any_element()
}

/// A bar for a share of the whole, with its label on the left and its number on the right.
pub(crate) fn bar(label: String, share: f32, number: String, cx: &App) -> AnyElement {
    let c = cx.prism().colors();
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(18.0))
        .child(div().w(px(170.0)).flex_shrink_0().overflow_hidden().child(Text::caption(label).truncate()))
        .child(
            div().flex_1().min_w(px(40.0)).h(px(10.0)).rounded(px(2.0)).bg(c.surface_sunken.hsla()).child(
                div().h_full().rounded(px(2.0)).bg(c.accent.hsla()).w(gpui_kit::relative(share.clamp(0.0, 1.0))),
            ),
        )
        .child(div().w(px(96.0)).flex_shrink_0().child(Text::caption(number).tone(Tone::Secondary).truncate()))
        .into_any_element()
}

/// What could not be read or done, so that a list is not taken for complete.
pub(crate) fn problems(list: &[String], cx: &App) -> Option<AnyElement> {
    let space = cx.prism().tokens().spacing;
    let first = list.first()?;
    let text = match list.len() {
        1 => first.clone(),
        n => format!("{n} parts are incomplete. {}", list.iter().take(5).cloned().collect::<Vec<_>>().join(" ")),
    };
    Some(
        div()
            .id("tool-problems")
            .max_h(px(96.0))
            .overflow_y_scrollbar()
            .p(px(space.xs))
            .child(Banner::new(Status::Warning, text))
            .into_any_element(),
    )
}
