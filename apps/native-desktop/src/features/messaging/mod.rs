use dbx_core::mq::types::{MqClusterInfo, TopicInfo};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement as _, ParentElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use prism_ui::prelude::*;

use crate::components::{NavIcon, NavIconKind};
use crate::theme::NavicatPalette;

pub struct MessagingWorkbenchState {
    pub connection_id: String,
    pub tenant_input: Entity<InputState>,
    pub namespace_input: Entity<InputState>,
    pub cluster: Option<MqClusterInfo>,
    pub topics: Vec<TopicInfo>,
    pub loading: bool,
    pub error: Option<String>,
}

impl MessagingWorkbenchState {
    pub fn new(connection_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tenant_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("tenant");
            s.set_value("public", window, cx);
            s
        });
        let namespace_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("namespace");
            s.set_value("default", window, cx);
            s
        });
        Self {
            connection_id,
            tenant_input,
            namespace_input,
            cluster: None,
            topics: Vec::new(),
            loading: false,
            error: None,
        }
    }
}

pub struct MessagingCallbacks {
    pub on_refresh: crate::features::UiFn2<String, String>,
}

pub fn render_messaging_workbench(
    mq: &Entity<MessagingWorkbenchState>,
    callbacks: MessagingCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let space = tokens.spacing;
    let st = mq.read(cx);
    let t_inp = st.tenant_input.clone();
    let n_inp = st.namespace_input.clone();
    let on_refresh = callbacks.on_refresh.clone();

    let total_partitions: u32 = st.topics.iter().map(|t| t.partitions.unwrap_or(1)).sum();

    let header = div()
        .h(px(34.0))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .px(px(10.0))
        .bg(pal.toolbar_bg.hsla())
        .border_b_1()
        .border_color(pal.separator.hsla())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(NavIcon::new(NavIconKind::Topic).size(15.0))
                .child(Text::headline("Message Broker Console"))
                .child(Badge::new(format!("{} topics", st.topics.len())).status(Status::Info)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(space.xs))
                .child(div().w(px(120.0)).child(control_sized(Input::new(&st.tenant_input), ControlSize::Small, cx)))
                .child(div().w(px(120.0)).child(control_sized(Input::new(&st.namespace_input), ControlSize::Small, cx)))
                .child(Button::new("mq-refresh-btn", "Load Topics").primary().small().loading(st.loading).on_click(
                    move |_, window, cx| {
                        let tenant = t_inp.read(cx).value().to_string();
                        let ns = n_inp.read(cx).value().to_string();
                        on_refresh(tenant, ns, window, cx);
                    },
                )),
        );

    let body: AnyElement = if st.topics.is_empty() {
        div()
            .flex_1()
            .child(
                EmptyState::new(IconName::Radio, "Broker Topics & Queues")
                    .message("Enter tenant and namespace scope and click Load Topics to inspect topics, partitions, and broker metadata."),
            )
            .into_any_element()
    } else {
        let mut tbl = Table::new("mq-topics-table", "Broker Topics")
            .column(TableColumn::new("Topic").grow(1.0))
            .column(TableColumn::new("Partitions").width(100.0).trailing())
            .column(TableColumn::new("Kind").width(140.0));
        for t in &st.topics {
            tbl = tbl.row([
                Text::new(t.name.clone()).weight(prism_ui::tokens::Weight::MEDIUM).truncate().into_any_element(),
                Text::new(t.partitions.unwrap_or(1).to_string()).into_any_element(),
                Badge::new(if t.persistent { "Persistent" } else { "Non-persistent" })
                    .status(if t.persistent { Status::Success } else { Status::Neutral })
                    .into_any_element(),
            ]);
        }

        div()
            .id("mq-topics-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .p(px(space.md))
            .flex()
            .flex_col()
            .gap(px(space.lg))
            .child(
                div()
                    .flex()
                    .gap(px(space.md))
                    .child(div().flex_1().child(
                        Stat::new("mq-stat-topics", "Topics", st.topics.len().to_string()).icon(IconName::Radio),
                    ))
                    .child(
                        div().flex_1().child(
                            Stat::new("mq-stat-parts", "Total Partitions", total_partitions.to_string())
                                .icon(IconName::Layers),
                        ),
                    )
                    .child(
                        div().flex_1().child(
                            Stat::new(
                                "mq-stat-cluster",
                                "Cluster Status",
                                if st.cluster.is_some() { "Connected" } else { "Ready" },
                            )
                            .icon(IconName::Server),
                        ),
                    ),
            )
            .child(Section::new("Topics & Queues").child(tbl))
            .into_any_element()
    };

    div()
        .id("messaging-workbench-root")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(header)
        .when_some(st.error.clone(), |d, err| d.child(div().p(px(space.xs)).child(Banner::new(Status::Danger, err))))
        .child(body)
        .into_any_element()
}
