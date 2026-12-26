use std::collections::VecDeque;
use std::rc::Rc;

use dbx_core::driver_runtime::DriverRuntimeSummary;
use gpui_kit::{AnyElement, App, Entity, Window, div, prelude::FluentBuilder as _, px};
use prism_ui::prelude::*;

use crate::components::{NavIcon, NavIconKind};
use crate::theme::NavicatPalette;

pub struct MonitoringState {
    pub paused: bool,
    pub latency_samples: VecDeque<f32>,
    pub summary: DriverRuntimeSummary,
    pub logs: Rc<Vec<LogLine>>,
    pub active_connections: usize,
    pub running_tasks: usize,
}

impl Default for MonitoringState {
    fn default() -> Self {
        Self {
            paused: false,
            latency_samples: VecDeque::new(),
            summary: DriverRuntimeSummary::default(),
            logs: Rc::new(vec![LogLine {
                time: "now".into(),
                level: LogLevel::Info,
                source: "telemetry".into(),
                message: "Host observation bus active (bounded ring buffer: 512 events)".into(),
            }]),
            active_connections: 0,
            running_tasks: 0,
        }
    }
}

impl MonitoringState {
    pub fn record_sample(&mut self, latency_ms: f32, log_line: Option<LogLine>) {
        if self.paused {
            return;
        }
        if self.latency_samples.len() >= 32 {
            self.latency_samples.pop_front();
        }
        self.latency_samples.push_back(latency_ms);
        if let Some(line) = log_line {
            let mut lines = Rc::unwrap_or_clone(self.logs.clone());
            if lines.len() >= 512 {
                lines.remove(0);
            }
            lines.push(line);
            self.logs = Rc::new(lines);
        }
    }
}

pub struct MonitoringCallbacks {
    pub on_refresh: crate::features::UiFn,
    pub on_stop_runtime: crate::features::UiFn1<String>,
}

pub fn render_monitoring_view(
    mon: &Entity<MonitoringState>,
    callbacks: MonitoringCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let st = mon.read(cx);
    let on_refresh = callbacks.on_refresh.clone();
    let latency_label = if st.latency_samples.is_empty() {
        "—".to_string()
    } else {
        let avg_ms = st.latency_samples.iter().sum::<f32>() / st.latency_samples.len() as f32;
        format!("{avg_ms:.1} ms")
    };
    let mem_mb = st.summary.total_memory_bytes / (1024 * 1024);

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
                .child(NavIcon::new(NavIconKind::Monitor).size(15.0))
                .child(Text::headline("Runtime Monitor"))
                .child(Badge::new(if st.paused { "Paused" } else { "Live" }).status(if st.paused {
                    Status::Warning
                } else {
                    Status::Success
                })),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(Button::new("mon-pause", if st.paused { "Resume" } else { "Pause" }).outline().small().on_click(
                    {
                        let mon = mon.clone();
                        move |_, _, cx| {
                            mon.update(cx, |m, cx| {
                                m.paused = !m.paused;
                                cx.notify();
                            });
                        }
                    },
                ))
                .child(
                    Button::new("mon-refresh", "Sample Now")
                        .primary()
                        .small()
                        .icon(IconName::RefreshCw)
                        .on_click(move |_, window, cx| on_refresh(window, cx)),
                ),
        );

    let spark: Vec<f32> = st.latency_samples.iter().copied().collect();
    let metrics = div()
        .flex()
        .flex_shrink_0()
        .gap(px(8.0))
        .p(px(10.0))
        .child(div().flex_1().child(
            Stat::new("mon-conns", "Active Connections", st.active_connections.to_string()).caption("Live DB pools"),
        ))
        .child(
            div().flex_1().child(
                Stat::new("mon-tasks", "Running Tasks", st.running_tasks.to_string())
                    .caption("Tokio workers (16 MiB stack)"),
            ),
        )
        .child(div().flex_1().child(
            Stat::new("mon-lat", "Query Latency", latency_label).caption("Rolling 32-sample window").spark(spark),
        ))
        .child(
            div().flex_1().child(
                Stat::new("mon-rt", "External Runtimes", format!("{} ({} MB)", st.summary.running_count, mem_mb))
                    .caption(if st.summary.health.is_empty() { "Idle".to_string() } else { st.summary.health.clone() }),
            ),
        );

    let mut rt_section = div().flex().flex_col().gap(px(4.0)).px(px(10.0));
    if !st.summary.runtimes.is_empty() {
        for (ix, rt) in st.summary.runtimes.iter().enumerate() {
            let rt_id = rt.id.clone();
            let on_stop = callbacks.on_stop_runtime.clone();
            rt_section = rt_section.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p(px(6.0))
                    .rounded(px(6.0))
                    .bg(c.surface.hsla())
                    .border_1()
                    .border_color(pal.separator.hsla())
                    .child(Text::new(format!("{} · {} ({})", rt.label, rt.kind, rt.status)).role(TextRole::Subheadline))
                    .when(rt.can_stop, |d| {
                        d.child(
                            Button::new(("rt-stop", ix), "Stop")
                                .destructive()
                                .small()
                                .on_click(move |_, window, cx| on_stop(rt_id.clone(), window, cx)),
                        )
                    }),
            );
        }
    }

    div()
        .id("monitoring-root")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(header)
        .child(metrics)
        .child(rt_section)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .p(px(10.0))
                .child(LogView::new("mon-log-view", st.logs.clone()).follow(!st.paused)),
        )
        .into_any_element()
}
