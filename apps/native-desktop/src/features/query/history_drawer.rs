use dbx_core::history::HistoryEntry;
use dbx_core::saved_sql::SavedSqlFile;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{AnyElement, App, Context, Entity, Subscription, Window, div, prelude::FluentBuilder as _, px};
use prism_ui::prelude::*;

pub struct QueryLibraryState {
    pub mode_saved: bool, // false = History, true = Saved SQL
    pub filter_input: Entity<InputState>,
    pub filter: String,
    pub history: Vec<HistoryEntry>,
    pub saved: Vec<SavedSqlFile>,
    _sub: Subscription,
}

impl QueryLibraryState {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter history or saved SQL…"));
        let sub = cx.subscribe(&filter_input, |this, inp, ev, cx| {
            if matches!(ev, InputEvent::Change) {
                this.filter = inp.read(cx).value().to_string();
                cx.notify();
            }
        });
        Self {
            mode_saved: false,
            filter_input,
            filter: String::new(),
            history: Vec::new(),
            saved: Vec::new(),
            _sub: sub,
        }
    }
}

pub struct HistoryDrawerCallbacks {
    pub on_load_sql: crate::features::UiFn1<String>,
    pub on_refresh: crate::features::UiFn,
    pub on_delete_history: crate::features::UiFn1<String>,
    pub on_clear_history: crate::features::UiFn,
    pub on_save_current: crate::features::UiFn,
    pub on_delete_saved: crate::features::UiFn1<String>,
}

pub fn render_history_drawer(
    lib: &Entity<QueryLibraryState>,
    callbacks: HistoryDrawerCallbacks,
    cx: &App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let space = tokens.spacing;
    let mono = cx.prism().mono_font();
    let ty_mono = tokens.typography.mono;
    let st = lib.read(cx);
    let filter = st.filter.trim().to_ascii_lowercase();

    let on_refresh = callbacks.on_refresh.clone();
    let on_clear = callbacks.on_clear_history.clone();
    let on_save = callbacks.on_save_current.clone();

    let header = div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(space.xs))
        .px(px(space.sm))
        .py(px(space.xs))
        .border_b_1()
        .border_color(c.separator.hsla())
        .child(Tabs::new("q-lib-mode").tab("History").tab("Saved").selected(usize::from(st.mode_saved)).on_select({
            let lib = lib.clone();
            move |ix, _, cx| {
                lib.update(cx, |s, cx| {
                    s.mode_saved = ix == 1;
                    cx.notify();
                });
            }
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(space.xs))
                .child(div().w(px(190.0)).child(control_sized(Input::new(&st.filter_input), ControlSize::Small, cx)))
                .when(st.mode_saved, |d| {
                    d.child(
                        Button::new("q-save-sql", "Save Current")
                            .tonal()
                            .small()
                            .icon(IconName::Bookmark)
                            .on_click(move |_, window, cx| on_save(window, cx)),
                    )
                })
                .when(!st.mode_saved, |d| {
                    d.child(
                        Button::new("q-clear-hist", "Clear")
                            .ghost()
                            .small()
                            .on_click(move |_, window, cx| on_clear(window, cx)),
                    )
                })
                .child(
                    IconButton::new("q-lib-refresh", IconName::RefreshCw, "Refresh list")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .on_click(move |_, window, cx| on_refresh(window, cx)),
                ),
        );

    let rows: AnyElement = if st.mode_saved {
        let items: Vec<_> = st
            .saved
            .iter()
            .filter(|f| {
                filter.is_empty()
                    || f.name.to_ascii_lowercase().contains(&filter)
                    || f.sql.to_ascii_lowercase().contains(&filter)
            })
            .cloned()
            .collect();
        if items.is_empty() {
            EmptyState::new(IconName::Bookmark, "No saved scripts")
                .message("Save reusable SQL queries for quick access across sessions.")
                .into_any_element()
        } else {
            let mut list = div()
                .id("saved-sql-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .p(px(space.xs))
                .flex()
                .flex_col()
                .gap(px(space.xs));
            for (ix, file) in items.into_iter().enumerate() {
                let sql_load = file.sql.clone();
                let id_del = file.id.clone();
                let on_load = callbacks.on_load_sql.clone();
                let on_del = callbacks.on_delete_saved.clone();
                list = list.child(
                    div()
                        .id(("saved-sql-row", ix))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(space.sm))
                        .px(px(space.sm))
                        .py(px(space.xs))
                        .rounded(px(tokens.geometry.radius_md))
                        .bg(c.surface.hsla())
                        .border_1()
                        .border_color(c.border.hsla())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(Text::new(file.name.clone()).role(TextRole::Subheadline).truncate())
                                .child(audited_text(
                                    div()
                                        .font_family(mono.clone())
                                        .text_size(px(ty_mono.size))
                                        .text_color(c.text_secondary.hsla())
                                        .truncate(),
                                    file.sql.lines().next().unwrap_or("").to_string(),
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(space.xs))
                                .child(
                                    Button::new(("load-saved", ix), "Load")
                                        .tonal()
                                        .small()
                                        .on_click(move |_, window, cx| on_load(sql_load.clone(), window, cx)),
                                )
                                .child(
                                    IconButton::new(("del-saved", ix), IconName::Trash, "Delete script")
                                        .small()
                                        .variant(ButtonVariant::Ghost)
                                        .on_click(move |_, window, cx| on_del(id_del.clone(), window, cx)),
                                ),
                        ),
                );
            }
            list.into_any_element()
        }
    } else {
        let items: Vec<_> = st
            .history
            .iter()
            .filter(|h| {
                filter.is_empty()
                    || h.sql.to_ascii_lowercase().contains(&filter)
                    || h.database.to_ascii_lowercase().contains(&filter)
            })
            .cloned()
            .collect();
        if items.is_empty() {
            EmptyState::new(IconName::Clock, "No query history")
                .message("Executed SQL queries are recorded automatically.")
                .into_any_element()
        } else {
            let mut list = div()
                .id("history-sql-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .p(px(space.xs))
                .flex()
                .flex_col()
                .gap(px(space.xs));
            for (ix, entry) in items.into_iter().take(100).enumerate() {
                let sql_load = entry.sql.clone();
                let id_del = entry.id.clone();
                let on_load = callbacks.on_load_sql.clone();
                let on_del = callbacks.on_delete_history.clone();
                let status = if entry.success { Status::Success } else { Status::Danger };
                list = list.child(
                    div()
                        .id(("hist-row", ix))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(space.sm))
                        .px(px(space.sm))
                        .py(px(space.xs))
                        .rounded(px(tokens.geometry.radius_md))
                        .bg(c.surface.hsla())
                        .border_1()
                        .border_color(c.border.hsla())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(space.xs))
                                        .child(Badge::new(format!("{} ms", entry.execution_time_ms)).status(status))
                                        .child(
                                            Text::caption(format!("{} · {}", entry.database, entry.executed_at))
                                                .tone(Tone::Tertiary)
                                                .truncate(),
                                        ),
                                )
                                .child(audited_text(
                                    div()
                                        .font_family(mono.clone())
                                        .text_size(px(ty_mono.size))
                                        .text_color(c.text.hsla())
                                        .truncate(),
                                    entry.sql.lines().next().unwrap_or("").to_string(),
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(space.xs))
                                .child(
                                    Button::new(("load-hist", ix), "Load")
                                        .tonal()
                                        .small()
                                        .on_click(move |_, window, cx| on_load(sql_load.clone(), window, cx)),
                                )
                                .child(
                                    IconButton::new(("del-hist", ix), IconName::Trash, "Remove entry")
                                        .small()
                                        .variant(ButtonVariant::Ghost)
                                        .on_click(move |_, window, cx| on_del(id_del.clone(), window, cx)),
                                ),
                        ),
                );
            }
            list.into_any_element()
        }
    };

    div().size_full().flex().flex_col().child(header).child(div().flex_1().min_h_0().child(rows)).into_any_element()
}
