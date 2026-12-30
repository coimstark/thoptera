use dbx_types::models::connection::DatabaseType;
use gpui_kit::{ParentElement as _, Styled as _, div, prelude::FluentBuilder as _, px};
use prism_ui::prelude::*;

use crate::components::ProviderIcon;
use crate::theme::{ConnectionEnv, NavicatPalette};

pub struct StatusStripProps {
    pub db_type: Option<DatabaseType>,
    pub connection_label: Option<SharedString>,
    pub environment: Option<ConnectionEnv>,
    pub database: Option<SharedString>,
    pub dialect: Option<SharedString>,
    pub read_only: bool,
    pub in_transaction: bool,
    pub summary_text: SharedString,
    pub metrics: SharedString,
    pub running_tasks: usize,
    /// A new version: that it is there, how far its download is, or that it is ready.
    pub update: Option<SharedString>,
}

pub fn render_status_strip(
    props: StatusStripProps,
    on_open_tasks: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    on_open_update: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let dark = cx.prism().is_dark();
    let pal = NavicatPalette::for_theme(dark, &c);

    let left_group = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .min_w_0()
        .when_some(props.connection_label, |d, conn| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .when_some(props.db_type, |d2, dt| d2.child(ProviderIcon::new(dt).size(13.0)))
                    .child(Text::caption(conn).tone(Tone::Primary)),
            )
        })
        .when_some(props.database, |d, db| d.child(Text::caption(db).tone(Tone::Secondary)))
        .when_some(props.dialect, |d, dia| d.child(Text::caption(dia).tone(Tone::Secondary)))
        .when(props.read_only, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .child(Icon::new(IconName::Lock).size(11.0).tone(Tone::Accent))
                    .child(Text::caption("Read-only").tone(Tone::Secondary)),
            )
        })
        .when(props.in_transaction, |d| d.child(Badge::new("Transaction").status(Status::Warning).plain()));

    let center_summary = div()
        .flex_1()
        .min_w_0()
        .flex()
        .justify_center()
        .child(Text::caption(props.summary_text).tone(Tone::Secondary).truncate());

    let right_group = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .flex_shrink_0()
        .when(!props.metrics.is_empty(), |d| d.child(Text::caption(props.metrics).tone(Tone::Secondary)))
        .when_some(props.update, |d, label| {
            d.child(
                Button::new("status-update", label).ghost().small().icon(IconName::Download).on_click(on_open_update),
            )
        })
        .when(props.running_tasks > 0, |d| {
            let label = if props.running_tasks == 1 {
                "1 active task".to_string()
            } else {
                format!("{} active tasks", props.running_tasks)
            };
            d.child(
                Button::new("status-tasks", label).ghost().small().icon(IconName::LoaderCircle).on_click(on_open_tasks),
            )
        });

    div()
        .id("thoptera-navicat-status-bar")
        .w_full()
        .h(px(24.0))
        .px(px(10.0))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .bg(pal.status_bar_bg.hsla())
        .border_t_1()
        .border_color(pal.separator.hsla())
        .child(left_group)
        .child(center_summary)
        .child(right_group)
        .into_any_element()
}
