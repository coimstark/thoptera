use dbx_types::database_manifest;
use dbx_types::models::connection::{ConnectionConfig, DatabaseType};
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{
    AnyElement, App, Entity, InteractiveElement as _, StatefulInteractiveElement as _, div,
    prelude::FluentBuilder as _, px,
};
use prism_ui::prelude::*;

use super::{ConnectionEditorState, type_label};
use crate::components::ProviderIcon;
use crate::theme::NavicatPalette;

/// The types most people look for come first; the rest follow by name.
const COMMON: [DatabaseType; 10] = [
    DatabaseType::Mysql,
    DatabaseType::Postgres,
    DatabaseType::SqlServer,
    DatabaseType::Oracle,
    DatabaseType::Sqlite,
    DatabaseType::Tibero,
    DatabaseType::MongoDb,
    DatabaseType::Redis,
    DatabaseType::Snowflake,
    DatabaseType::ClickHouse,
];

/// Connection types that match `query`, common ones first.
fn matching_types(query: &str) -> Vec<(DatabaseType, String)> {
    let query = query.trim().to_lowercase();
    let mut types: Vec<_> = database_manifest::entries()
        .iter()
        .filter(|e| e.label.to_lowercase().contains(&query) || e.db_type.as_str().to_lowercase().contains(&query))
        .map(|e| (e.db_type, type_label(e.db_type).to_string()))
        .collect();
    types.sort_by_key(|(db_type, label)| {
        (COMMON.iter().position(|c| c == db_type).unwrap_or(COMMON.len()), label.to_lowercase())
    });
    types
}

/// Types already in use, newest connection first.
fn recent_types(connections: &[ConnectionConfig]) -> Vec<(DatabaseType, String)> {
    let mut recent: Vec<(DatabaseType, String)> = Vec::new();
    for connection in connections.iter().rev() {
        if !recent.iter().any(|(t, _)| *t == connection.db_type) {
            recent.push((connection.db_type, type_label(connection.db_type).to_string()));
        }
    }
    recent.truncate(5);
    recent
}

/// First step of a new connection: pick the type, then fill in its form.
pub(super) fn render_type_chooser(
    editor: &Entity<ConnectionEditorState>,
    connections: &[ConnectionConfig],
    on_cancel: crate::features::UiFn,
    cx: &App,
) -> AnyElement {
    let c = *cx.prism().colors();
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let ed = editor.read(cx);
    let query = ed.type_search_input.read(cx).value().to_string();
    let types = matching_types(&query);
    let recent = if query.trim().is_empty() { recent_types(connections) } else { Vec::new() };

    let tile = |group: &'static str, (db_type, label): (DatabaseType, String)| {
        let selected = ed.chosen_type == Some((group, db_type));
        let editor = editor.clone();
        div()
            .id((group, db_type as usize))
            .w(px(126.0))
            .py(px(8.0))
            .rounded(px(8.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .when(selected, |d| d.bg(pal.toolbar_btn_selected.hsla()))
            .on_click(move |event, window, cx| {
                editor.update(cx, |ed, cx| {
                    ed.chosen_type = Some((group, db_type));
                    if event.click_count() >= 2 {
                        ed.open_form(db_type, window, cx);
                    }
                    cx.notify();
                });
            })
            .child(ProviderIcon::new(db_type).size(46.0).monochrome_badge(true))
            .child(div().w_full().px(px(4.0)).text_center().child(Text::caption(label)))
    };
    let section = |title: &'static str| {
        div().pt(px(6.0)).child(Text::new(title).role(TextRole::Subheadline).tone(Tone::Secondary))
    };
    let grid = || div().flex().flex_wrap().gap_y(px(10.0));

    let chosen = ed.chosen_type.map(|(_, db_type)| db_type);
    let (editor_next, editor_uri) = (editor.clone(), editor.clone());
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(
            div()
                .h(px(48.0))
                .px(px(18.0))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .child(Text::headline("Select a connection type"))
                .child(div().w(px(220.0)).child(control_sized(
                    Input::new(&ed.type_search_input),
                    ControlSize::Small,
                    cx,
                ))),
        )
        .child(
            div()
                .id("connection-types")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .px(px(18.0))
                .pb(px(12.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .when(!recent.is_empty(), |d| {
                    d.child(section("Recents")).child(grid().children(recent.into_iter().map(|t| tile("recent", t))))
                })
                .child(section("All"))
                .when(types.is_empty(), |d| d.child(Text::caption("No connection type matches.").tone(Tone::Secondary)))
                .child(grid().children(types.into_iter().map(|t| tile("all", t)))),
        )
        .child(
            div()
                .h(px(44.0))
                .px(px(14.0))
                .border_t_1()
                .border_color(pal.separator.hsla())
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .child(Button::new("type-uri", "New Connection with URI").outline().small().on_click(
                    move |_, window, cx| {
                        editor_uri.update(cx, |ed, cx| {
                            ed.choosing_type = false;
                            ed.uri_input.update(cx, |input, cx| input.focus(window, cx));
                            cx.notify();
                        });
                    },
                ))
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(
                            Button::new("type-cancel", "Cancel")
                                .outline()
                                .small()
                                .on_click(move |_, window, cx| on_cancel(window, cx)),
                        )
                        .child(Button::new("type-next", "Next").primary().small().disabled(chosen.is_none()).on_click(
                            move |_, window, cx| {
                                if let Some(db_type) = chosen {
                                    editor_next.update(cx, |ed, cx| ed.open_form(db_type, window, cx));
                                }
                            },
                        )),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_finds_every_registered_type_and_lists_common_ones_first() {
        let all = matching_types("");
        assert_eq!(all.len(), database_manifest::entries().len());
        assert_eq!(all[0].0, DatabaseType::Mysql);
        assert!(all.iter().position(|(t, _)| *t == DatabaseType::Tibero).is_some_and(|at| at < COMMON.len()));
        assert_eq!(matching_types(" tibERO ").iter().map(|(t, _)| *t).collect::<Vec<_>>(), [DatabaseType::Tibero]);
        assert!(matching_types("no such engine").is_empty());
    }
}
