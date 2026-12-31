//! What a tool shows that needs DuckDB, as long as it is not there.

use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{Context, Render, Window, div, prelude::*, px};
use prism_ui::prelude::*;

use super::Job;
use crate::app::{AppServices, local_engine};

#[derive(Default)]
pub struct EngineSetup {
    job: Option<Job>,
    said: Option<String>,
    error: Option<String>,
}

impl EngineSetup {
    pub fn is_ready(cx: &gpui_kit::App) -> bool {
        cx.global::<AppServices>().app_state().is_ok_and(|state| local_engine::is_installed(&state))
    }

    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.said = Some("Fetching DuckDB…".into());
        self.job = Some(Job::start(
            window,
            cx,
            |state, events: UnboundedSender<(u64, Option<u64>)>, cancel| async move {
                let report = move |bytes, all| {
                    let _ = events.unbounded_send((bytes, all));
                };
                local_engine::install(state, report, cancel).await
            },
            |this: &mut Self, events, _, cx| {
                if let Some((bytes, all)) = events.last() {
                    let mb = |bytes: u64| bytes as f64 / 1_048_576.0;
                    let of = all.map(|all| format!(" of {:.1}", mb(all))).unwrap_or_default();
                    this.said = Some(format!("Fetching DuckDB… {:.1}{of} MB", mb(*bytes)));
                    cx.notify();
                }
            },
            |this, result, _, cx| {
                this.job = None;
                this.said = None;
                this.error = result.err();
                cx.notify();
            },
        ));
        cx.notify();
    }
}

impl Render for EngineSetup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if Self::is_ready(cx) {
            return div().into_any_element();
        }
        let button = match &self.job {
            Some(_) => Button::new("engine-stop", "Cancel").outline().small().on_click(cx.listener(|this, _, _, _| {
                if let Some(job) = &this.job {
                    job.cancel();
                }
            })),
            None => Button::new("engine-install", "Install DuckDB")
                .primary()
                .small()
                .on_click(cx.listener(|this, _, window, cx| this.install(window, cx))),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(Banner::new(Status::Info, local_engine::ABOUT))
            .child(
                div().flex().items_center().gap(px(8.0)).child(button).children(self.said.clone().map(Text::caption)),
            )
            .children(self.error.clone().map(|error| Banner::new(Status::Danger, error)))
            .into_any_element()
    }
}
