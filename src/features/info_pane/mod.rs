use dbx_types::models::connection::ConnectionConfig;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::text::TextView;
use gpui_kit::{
    AnyElement, ClipboardItem, Entity, InteractiveElement as _, MouseButton, ParentElement as _, Role, Styled as _,
    TestSupportExt as _, div, prelude::FluentBuilder as _, px,
};
use prism_ui::prelude::*;

use crate::components::toast;
use crate::components::{NavIcon, NavIconKind, ProviderIcon};
use crate::features::data_grid::{DataGridViewState, InspectedCell, render_details_panel_body};
use crate::features::explorer::{ExplorerQueryEntry, ExplorerState};
use crate::features::objects::ObjectDetailItem;
use crate::persistence::Snippet;
use crate::theme::NavicatPalette;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InfoPaneTab {
    #[default]
    General,
    Ddl,
    Properties,
    Snippets,
    History,
}

pub struct InfoPaneProps<'a> {
    pub active_tab: InfoPaneTab,
    pub connection: Option<&'a ConnectionConfig>,
    pub database: Option<&'a str>,
    pub selected_object: Option<&'a ObjectDetailItem>,
    pub active_grid: Option<&'a Entity<DataGridViewState>>,
    pub query_inspected: Option<(&'a InspectedCell, &'a Entity<gpui_kit::component::input::InputState>)>,
    pub query_tab_active: bool,
    pub snippets: &'a [Snippet],
    pub explorer: &'a Entity<ExplorerState>,
}

pub struct InfoPaneCallbacks {
    pub on_select_tab: crate::features::UiFn1<InfoPaneTab>,
    pub on_open_object: crate::features::UiFn1<ObjectDetailItem>,
    pub on_design_object: crate::features::UiFn1<ObjectDetailItem>,
    pub on_insert_snippet: crate::features::UiFn1<String>,
    pub on_add_snippet: crate::features::UiFn,
    pub on_delete_snippet: crate::features::UiFn1<Snippet>,
    pub on_open_sql: crate::features::UiFn1<String>,
    pub on_clear_history: crate::features::UiFn,
}

fn info_meta_row(label: &str, value: impl Into<String>, c: &prism_ui::tokens::SemanticColors) -> AnyElement {
    let value = value.into();
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(1.5))
        .child(Text::caption(label.to_string()).tone(Tone::Secondary))
        .child(
            Text::new(if value.is_empty() { "—".to_string() } else { value })
                .role(TextRole::Caption)
                .weight(prism_ui::tokens::Weight::MEDIUM)
                .truncate(),
        )
        .border_b_1()
        .border_color(c.separator.with_alpha(0.45).hsla())
        .pb(px(5.0))
        .into_any_element()
}

pub fn render_info_pane(props: InfoPaneProps<'_>, cb: InfoPaneCallbacks, cx: &App) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let space = tokens.spacing;
    let dark = cx.prism().is_dark();
    let pal = NavicatPalette::for_theme(dark, &c);

    let on_tab = cb.on_select_tab.clone();
    let tab = |id: &'static str, icon: AnyElement, tip: &'static str, target: InfoPaneTab| {
        let active = props.active_tab == target;
        let on_tab = on_tab.clone();
        div()
            .id(id)
            .test_support()
            .cursor_pointer()
            .size(px(24.0))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .role(Role::Tab)
            .aria_label(tip)
            .aria_selected(active)
            .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip).build(w, cx))
            .bg(if active { pal.toolbar_btn_selected } else { Rgba::TRANSPARENT }.hsla())
            .hover(move |s| s.bg(pal.hover_bg.with_alpha(0.6).hsla()))
            .on_mouse_down(MouseButton::Left, move |_, w, cx| on_tab(target, w, cx))
            .child(icon)
            .into_any_element()
    };
    let tab_btn = |id, icon, tip, target| tab(id, NavIcon::new(icon).size(15.0).into_any_element(), tip, target);

    let sub_header = div()
        .id("navicat-info-subtabs")
        .w_full()
        .h(px(28.0))
        .px(px(8.0))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .bg(pal.info_pane_bg.hsla())
        .border_b_1()
        .border_color(pal.separator.hsla())
        .child(tab_btn("info-tab-gen", NavIconKind::Info, "General", InfoPaneTab::General))
        .child(tab_btn("info-tab-ddl", NavIconKind::Ddl, "DDL", InfoPaneTab::Ddl))
        .child(tab_btn("info-tab-prop", NavIconKind::Others, "Properties", InfoPaneTab::Properties))
        .when(props.query_tab_active, |d| {
            d.child(tab_btn("info-tab-snip", NavIconKind::Snippet, "Snippets", InfoPaneTab::Snippets)).child(tab(
                "info-tab-hist",
                Icon::new(IconName::Clock).size(14.5).tone(Tone::Primary).into_any_element(),
                "History",
                InfoPaneTab::History,
            ))
        });

    let body: AnyElement = match props.active_tab {
        InfoPaneTab::General => {
            if props.active_grid.is_some() || props.query_inspected.is_some() {
                render_details_panel_body(props.active_grid, props.query_inspected, cx)
            } else if let Some(obj) = props.selected_object {
                let conn_name = props.connection.map(|x| x.name.clone()).unwrap_or_else(|| "Connection".into());
                let db_name = props.database.filter(|s| !s.is_empty()).unwrap_or("main").to_string();
                let obj_open = obj.clone();
                let obj_des = obj.clone();
                let on_open = cb.on_open_object.clone();
                let on_des = cb.on_design_object.clone();

                let mut scroll = div()
                    .id("info-general-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div().flex().items_center().gap(px(10.0)).child(NavIcon::new(obj.icon).size(42.0)).child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .gap(px(2.0))
                                .child(Text::new(obj.name.clone()).role(TextRole::Headline).truncate())
                                .child(Text::caption(obj.kind_label.clone()).tone(Tone::Secondary))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .pt(px(2.0))
                                        .child(
                                            Button::new("info-open-btn", "Open")
                                                .ghost()
                                                .small()
                                                .on_click(move |_, w, cx| on_open(obj_open.clone(), w, cx)),
                                        )
                                        .when(obj.is_table(), |d| {
                                            d.child(
                                                Button::new(
                                                    "info-design-btn",
                                                    if props.connection.is_some_and(|cfg| cfg.read_only) {
                                                        "Structure"
                                                    } else {
                                                        "Design"
                                                    },
                                                )
                                                .ghost()
                                                .small()
                                                .on_click(move |_, w, cx| on_des(obj_des.clone(), w, cx)),
                                            )
                                        }),
                                ),
                        ),
                    );

                if let Some(cfg) = props.connection {
                    scroll = scroll.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .py(px(6.0))
                            .border_t_1()
                            .border_b_1()
                            .border_color(pal.separator.hsla())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(ProviderIcon::new(cfg.db_type).size(14.0).connected(true))
                                    .child(Text::caption(conn_name).truncate()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(NavIcon::new(NavIconKind::DbOpen).size(14.0))
                                    .child(Text::caption(db_name).truncate()),
                            )
                            .when(!obj.schema.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(NavIcon::new(NavIconKind::Schema).size(14.0))
                                        .child(Text::caption(obj.schema.clone()).truncate()),
                                )
                            }),
                    );
                }

                scroll = scroll
                    .child(info_meta_row("Object Type", &obj.kind_label, &c))
                    .child(info_meta_row("Schema / Scope", &obj.schema, &c))
                    .child(info_meta_row(
                        "Engine / Dialect",
                        props
                            .connection
                            .map(|cfg| {
                                dbx_types::database_manifest::dialect_name(&cfg.db_type)
                                    .unwrap_or(cfg.db_type.as_str())
                                    .to_string()
                            })
                            .unwrap_or_default(),
                        &c,
                    ))
                    .child(info_meta_row(
                        "Safety Mode",
                        if props.connection.is_some_and(|cfg| cfg.read_only) {
                            "Read-only Guard"
                        } else {
                            "Read & Write"
                        },
                        &c,
                    ))
                    .when(!obj.comment.is_empty(), |d| d.child(info_meta_row("Remarks", &obj.comment, &c)));

                scroll.into_any_element()
            } else {
                div()
                    .flex_1()
                    .p(px(space.md))
                    .child(
                        EmptyState::new(IconName::Info, "No selection")
                            .message("Select a table, view, query, or cell to inspect its metadata and DDL."),
                    )
                    .into_any_element()
            }
        }
        InfoPaneTab::Ddl => {
            let ddl_text = if let Some(grid) = props.active_grid {
                let raw = grid.read(cx).ddl_editor.read(cx).value().to_string();
                if raw.trim().is_empty() {
                    let g = grid.read(cx);
                    let prefix =
                        if g.schema.is_empty() { g.table.clone() } else { format!("{}.{}", g.schema, g.table) };
                    format!("-- DDL preview for {prefix}\nSELECT * FROM {prefix} LIMIT 200;")
                } else {
                    raw
                }
            } else if let Some(obj) = props.selected_object {
                if !obj.detail_sql_or_meta.is_empty() {
                    obj.detail_sql_or_meta.clone()
                } else {
                    let prefix =
                        if obj.schema.is_empty() { obj.name.clone() } else { format!("{}.{}", obj.schema, obj.name) };
                    format!("-- Object definition for {prefix}\nSELECT * FROM {prefix} LIMIT 200;")
                }
            } else {
                "-- Select a table or object to preview DDL.".to_string()
            };
            let ddl_copy = ddl_text.clone();
            let ddl_open = ddl_text.clone();
            let on_open_sql = cb.on_open_sql.clone();
            div()
                .id("info-ddl-body")
                .flex_1()
                .min_h_0()
                .p(px(10.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(Text::caption("Object DDL / SQL").weight(prism_ui::tokens::Weight::SEMIBOLD))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(Button::new("info-ddl-cp", "Copy").ghost().small().on_click(move |_, w, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(ddl_copy.clone()));
                                    toast(w, cx, Status::Info, "DDL copied", None);
                                }))
                                .child(
                                    Button::new("info-ddl-open", "Open")
                                        .outline()
                                        .small()
                                        .on_click(move |_, w, cx| on_open_sql(ddl_open.clone(), w, cx)),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .p(px(8.0))
                        .rounded(px(4.0))
                        .bg(c.code_background.hsla())
                        .border_1()
                        .border_color(pal.separator.hsla())
                        .child(TextView::markdown("info-ddl-md", format!("```sql\n{ddl_text}\n```")).selectable(true)),
                )
                .into_any_element()
        }
        InfoPaneTab::Properties => {
            if let Some(grid) = props.active_grid {
                let tbl = grid.read(cx).table_state.read(cx);
                let del = tbl.delegate();
                let cols: Vec<(String, String, bool)> = del
                    .columns
                    .iter()
                    .enumerate()
                    .map(|(ix, name)| {
                        let ty = del.column_types.get(ix).cloned().unwrap_or_default();
                        let pk = del.primary_key_cols.contains(name);
                        (name.clone(), ty, pk)
                    })
                    .collect();
                let mut list = div()
                    .id("info-props-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        Text::caption(format!("{} Column(s)", cols.len())).weight(prism_ui::tokens::Weight::SEMIBOLD),
                    );
                for (ix, (name, dtype, is_pk)) in cols.into_iter().enumerate() {
                    list = list.child(
                        div()
                            .id(("info-prop-col", ix))
                            .px(px(6.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .bg(c.surface.hsla())
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .when(is_pk, |d| d.child(NavIcon::new(NavIconKind::PrimaryKey).size(12.0)))
                                    .child(Text::caption(name)),
                            )
                            .child(Text::caption(dtype).tone(Tone::Secondary)),
                    );
                }
                list.into_any_element()
            } else {
                div()
                    .flex_1()
                    .p(px(12.0))
                    .child(
                        EmptyState::new(IconName::SlidersHorizontal, "No table active")
                            .message("Open a table or result set to inspect column types and indexes."),
                    )
                    .into_any_element()
            }
        }
        InfoPaneTab::Snippets => {
            let built_in: [(&str, &str, &str, &str); 6] = [
                (
                    "SELECT Syntax",
                    "DML",
                    "Retrieve selected rows with filter & sort",
                    "SELECT * FROM table_name WHERE condition ORDER BY id DESC LIMIT 100;",
                ),
                (
                    "INSERT Syntax",
                    "DML",
                    "Insert new row into an existing table",
                    "INSERT INTO table_name (col1, col2) VALUES ('val1', 'val2');",
                ),
                (
                    "UPDATE Syntax",
                    "DML",
                    "Update filtered rows safely inside a transaction",
                    "UPDATE table_name SET col1 = 'value' WHERE id = 1;",
                ),
                (
                    "CTE Query",
                    "Query",
                    "Common table expression with aggregation",
                    "WITH summary AS (\n  SELECT group_id, COUNT(*) AS item_count\n  FROM table_name\n  GROUP BY group_id\n)\nSELECT * FROM summary ORDER BY item_count DESC LIMIT 50;",
                ),
                (
                    "CREATE TABLE",
                    "DDL",
                    "Create normalized table with primary key",
                    "CREATE TABLE new_table (\n  id BIGINT PRIMARY KEY,\n  name TEXT NOT NULL,\n  created_at TIMESTAMPTZ DEFAULT CURRENT_TIMESTAMP\n);",
                ),
                (
                    "EXPLAIN ANALYZE",
                    "Plan",
                    "Inspect query execution plan and timings",
                    "EXPLAIN SELECT * FROM table_name WHERE status <> 'archived';",
                ),
            ];
            let mut list = div()
                .id("info-snippets-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .p(px(8.0))
                .flex()
                .flex_col()
                .gap(px(4.0));
            let on_add = cb.on_add_snippet.clone();
            list = list.child(
                Button::new("info-snip-add", "Save Query as Snippet…")
                    .small()
                    .outline()
                    .on_click(move |_, window, cx| on_add(window, cx)),
            );
            let own = props.snippets.iter().map(|s| {
                let line = s.sql.split_whitespace().collect::<Vec<_>>().join(" ");
                (s.name.clone(), "Own", line, s.sql.clone(), Some(s.clone()))
            });
            let built_in = built_in
                .into_iter()
                .map(|(title, cat, desc, sql)| (title.to_string(), cat, desc.to_string(), sql.to_string(), None));
            for (ix, (title, cat, desc, sql_s, own)) in own.chain(built_in).enumerate() {
                let on_ins = cb.on_insert_snippet.clone();
                list = list.child(
                    div()
                        .id(("info-snip", ix))
                        .cursor_pointer()
                        .p(px(7.0))
                        .rounded(px(5.0))
                        .bg(c.surface.hsla())
                        .border_1()
                        .border_color(pal.separator.with_alpha(0.6).hsla())
                        .hover(move |s| s.bg(pal.hover_bg.with_alpha(0.55).hsla()))
                        .on_click(move |_, w, cx| on_ins(sql_s.clone(), w, cx))
                        .flex()
                        .items_start()
                        .gap(px(7.0))
                        .child(NavIcon::new(NavIconKind::Snippet).size(18.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(Text::caption(title).weight(prism_ui::tokens::Weight::SEMIBOLD))
                                        .child(Text::caption(cat).tone(Tone::Secondary)),
                                )
                                .flex_1()
                                .child(Text::caption(desc).tone(Tone::Secondary).truncate()),
                        )
                        .when_some(own, |d, snippet| {
                            let on_delete = cb.on_delete_snippet.clone();
                            d.child(
                                IconButton::new(("info-snip-del", ix), IconName::Trash, "Delete Snippet")
                                    .small()
                                    .variant(ButtonVariant::Ghost)
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        on_delete(snippet.clone(), window, cx);
                                    }),
                            )
                        }),
                );
            }
            list.into_any_element()
        }
        InfoPaneTab::History => {
            let entries: Vec<ExplorerQueryEntry> = props.explorer.read(cx).history_entries.clone();
            if entries.is_empty() {
                div()
                    .flex_1()
                    .p(px(12.0))
                    .child(EmptyState::new(IconName::Clock, "No recent queries"))
                    .into_any_element()
            } else {
                let mut list = div()
                    .id("info-hist-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(3.0));
                for (ix, item) in entries.into_iter().enumerate() {
                    let sql = item.sql.clone();
                    let on_open = cb.on_open_sql.clone();
                    let line: String = item.sql.split_whitespace().collect::<Vec<_>>().join(" ");
                    let dot = if item.success { c.success.base } else { c.danger.base };
                    list = list.child(
                        div()
                            .id(("info-hist-row", ix))
                            .cursor_pointer()
                            .px(px(6.0))
                            .py(px(5.0))
                            .rounded(px(4.0))
                            .hover(move |s| s.bg(pal.hover_bg.with_alpha(0.55).hsla()))
                            .on_click(move |_, w, cx| on_open(sql.clone(), w, cx))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().flex_shrink_0().size(px(6.0)).rounded_full().bg(dot.hsla()))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(Text::caption(line).truncate())
                                    .when(!item.subtitle.is_empty(), |d| {
                                        d.child(Text::caption(item.subtitle).tone(Tone::Secondary).truncate())
                                    }),
                            ),
                    );
                }
                let on_clear = cb.on_clear_history.clone();
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(list)
                    .child(
                        div().p(px(6.0)).flex().justify_end().border_t_1().border_color(pal.separator.hsla()).child(
                            Button::new("info-hist-clear", "Clear History…")
                                .ghost()
                                .small()
                                .on_click(move |_, window, cx| on_clear(window, cx)),
                        ),
                    )
                    .into_any_element()
            }
        }
    };

    div()
        .id("navicat-right-info-pane")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.info_pane_bg.hsla())
        .child(sub_header)
        .child(div().flex_1().min_h_0().flex().flex_col().child(body))
        .into_any_element()
}
