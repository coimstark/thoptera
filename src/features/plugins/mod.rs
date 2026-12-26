use dbx_plugin_runtime::plugins::{InstalledPlugin, PluginContribution, PluginRepositoryCatalogResult};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{AnyElement, App, Context, Entity, Subscription, Window, div, prelude::FluentBuilder as _, px};
use prism_ui::prelude::*;
use std::collections::HashSet;

use crate::theme::NavicatPalette;

pub struct PluginsWorkbenchState {
    pub active_tab: usize, // 0=Installed, 1=Catalog
    pub search_input: Entity<InputState>,
    pub search_query: String,
    pub installed: Vec<InstalledPlugin>,
    pub active_ids: HashSet<String>,
    pub catalogs: Vec<PluginRepositoryCatalogResult>,
    pub loading: bool,
    pub error: Option<String>,
    _sub: Subscription,
}

impl PluginsWorkbenchState {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter extensions and drivers…"));
        let sub = cx.subscribe(&search_input, |this, inp, ev, cx| {
            if matches!(ev, InputEvent::Change) {
                this.search_query = inp.read(cx).value().to_string();
                cx.notify();
            }
        });
        Self {
            active_tab: 0,
            search_input,
            search_query: String::new(),
            installed: Vec::new(),
            active_ids: HashSet::new(),
            catalogs: Vec::new(),
            loading: false,
            error: None,
            _sub: sub,
        }
    }
}

pub struct PluginsCallbacks {
    pub on_refresh_installed: crate::features::UiFn,
    pub on_refresh_marketplace: crate::features::UiFn,
    pub on_activate: crate::features::UiFn1<String>,
    pub on_stop: crate::features::UiFn1<String>,
    pub on_uninstall: crate::features::UiFn1<String>,
    pub on_close: crate::features::UiFn,
}

pub fn render_plugins_view(
    pl: &Entity<PluginsWorkbenchState>,
    callbacks: PluginsCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let dark = cx.prism().is_dark();
    let pal = NavicatPalette::for_theme(dark, &c);
    let st = pl.read(cx);
    let query = st.search_query.trim().to_ascii_lowercase();

    let pl_tab = pl.clone();
    let on_ref_inst = callbacks.on_refresh_installed.clone();
    let on_ref_mkt = callbacks.on_refresh_marketplace.clone();
    let on_close_done = callbacks.on_close.clone();

    let controls_bar = div()
        .h(px(42.0))
        .px(px(14.0))
        .border_b_1()
        .border_color(pal.separator.hsla())
        .bg(pal.toolbar_bg.hsla())
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            SegmentedControl::new("plugins-seg")
                .option(format!("Installed ({})", st.installed.len()))
                .option("Catalog")
                .selected(st.active_tab)
                .on_select(move |ix, window, cx| {
                    pl_tab.update(cx, |s, cx| {
                        s.active_tab = ix;
                        cx.notify();
                    });
                    if ix == 0 {
                        on_ref_inst(window, cx);
                    } else {
                        on_ref_mkt(window, cx);
                    }
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div().w(px(210.0)).child(control_sized(
                        Input::new(&st.search_input)
                            .prefix(Icon::new(IconName::Search).size(13.0).tone(Tone::Secondary))
                            .cleanable(true),
                        ControlSize::Small,
                        cx,
                    )),
                )
                .child(Button::new("pl-refresh", "Refresh").ghost().small().icon(IconName::RefreshCw).on_click({
                    let on_ref = callbacks.on_refresh_installed.clone();
                    let on_mkt = callbacks.on_refresh_marketplace.clone();
                    let active = st.active_tab;
                    move |_, window, cx| {
                        if active == 0 {
                            on_ref(window, cx);
                        } else {
                            on_mkt(window, cx);
                        }
                    }
                })),
        );

    let mut body = div()
        .id("plugins-scroll-body")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(14.0))
        .py(px(10.0))
        .flex()
        .flex_col()
        .gap(px(6.0));

    if let Some(err) = &st.error {
        body = body.child(Banner::new(Status::Danger, err.clone()));
    }

    if st.active_tab == 0 {
        let filtered: Vec<_> = st
            .installed
            .iter()
            .filter(|item| {
                query.is_empty()
                    || item.manifest.name.to_ascii_lowercase().contains(&query)
                    || item.manifest.id.to_ascii_lowercase().contains(&query)
                    || item.manifest.description.to_ascii_lowercase().contains(&query)
            })
            .collect();

        if filtered.is_empty() {
            let empty_title =
                if st.installed.is_empty() { "No extensions installed" } else { "No matching extensions" };
            let empty_msg = if st.installed.is_empty() {
                "Explore verified drivers, formatters, and agent tool packs in the Catalog tab."
            } else {
                "Clear your search filter to see all installed extensions."
            };
            let pl_switch = pl.clone();
            let on_mkt = callbacks.on_refresh_marketplace.clone();
            body = body.child(div().flex_1().flex().items_center().justify_center().child(
                EmptyState::new(IconName::Blocks, empty_title).message(empty_msg).action(
                    Button::new("pl-browse-cat", "Browse Catalog").primary().small().on_click(move |_, window, cx| {
                        pl_switch.update(cx, |s, cx| {
                            s.active_tab = 1;
                            cx.notify();
                        });
                        on_mkt(window, cx);
                    }),
                ),
            ));
        } else {
            for (ix, item) in filtered.into_iter().enumerate() {
                let id = item.manifest.id.clone();
                let running = st.active_ids.contains(&id);
                let compat_ok = item.compatibility.compatible;
                let has_legacy_ui = item
                    .manifest
                    .contributions
                    .iter()
                    .any(|contrib| matches!(contrib, PluginContribution::Workbench(_)));
                let id_act = id.clone();
                let id_stop = id.clone();
                let id_un = id.clone();
                let on_act = callbacks.on_activate.clone();
                let on_stop = callbacks.on_stop.clone();
                let on_un = callbacks.on_uninstall.clone();

                body = body.child(
                    div()
                        .id(("plugin-row", ix))
                        .h(px(48.0))
                        .px(px(10.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(pal.separator.hsla())
                        .bg(c.surface_raised.hsla())
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(IconTile::new(IconName::Blocks, 225.0).size(26.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(
                                                    Text::new(format!(
                                                        "{} v{}",
                                                        item.manifest.name, item.manifest.version
                                                    ))
                                                    .role(TextRole::Subheadline)
                                                    .weight(prism_ui::tokens::Weight::SEMIBOLD)
                                                    .truncate(),
                                                )
                                                .child(
                                                    Badge::new(if running { "Running" } else { "Stopped" })
                                                        .status(if running { Status::Success } else { Status::Neutral })
                                                        .plain(),
                                                )
                                                .when(!compat_ok, |d| {
                                                    d.child(Badge::new("Incompatible").status(Status::Warning))
                                                }),
                                        )
                                        .child(
                                            Text::caption(item.manifest.description.clone())
                                                .tone(Tone::Secondary)
                                                .truncate(),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap(px(4.0))
                                .when(has_legacy_ui, |d| {
                                    d.child(
                                        Button::new(("pl-web", ix), "Web UI")
                                            .ghost()
                                            .small()
                                            .on_click(|_, _, cx| cx.open_url("http://127.0.0.1:3000")),
                                    )
                                })
                                .when(!running, |d| {
                                    d.child(
                                        Button::new(("pl-start", ix), "Enable")
                                            .primary()
                                            .small()
                                            .on_click(move |_, window, cx| on_act(id_act.clone(), window, cx)),
                                    )
                                })
                                .when(running, |d| {
                                    d.child(
                                        Button::new(("pl-stop", ix), "Disable")
                                            .outline()
                                            .small()
                                            .on_click(move |_, window, cx| on_stop(id_stop.clone(), window, cx)),
                                    )
                                })
                                .child(
                                    IconButton::new(("pl-del", ix), IconName::Trash, "Remove extension")
                                        .small()
                                        .variant(ButtonVariant::Ghost)
                                        .on_click(move |_, window, cx| on_un(id_un.clone(), window, cx)),
                                ),
                        ),
                );
            }
        }
    } else if st.catalogs.is_empty() {
        let on_mkt = callbacks.on_refresh_marketplace.clone();
        body = body.child(
            div().flex_1().flex().items_center().justify_center().child(
                EmptyState::new(IconName::Blocks, "Extension Catalog")
                    .message("Load configured extension repositories to browse verified drivers and tool packs.")
                    .action(
                        Button::new("pl-load-cat", "Load Catalog")
                            .primary()
                            .small()
                            .on_click(move |_, window, cx| on_mkt(window, cx)),
                    ),
            ),
        );
    } else {
        for cat_res in &st.catalogs {
            let title = format!("{} ({})", cat_res.repository.name, cat_res.target);
            if let Some(cat) = &cat_res.catalog {
                body =
                    body.child(Text::caption(title).weight(prism_ui::tokens::Weight::SEMIBOLD).tone(Tone::Secondary));
                for (ix, p) in cat.plugins.iter().enumerate() {
                    if !query.is_empty()
                        && !p.name.to_ascii_lowercase().contains(&query)
                        && !p.description.to_ascii_lowercase().contains(&query)
                    {
                        continue;
                    }
                    body = body.child(
                        div()
                            .id(("cat-row", ix))
                            .h(px(46.0))
                            .px(px(10.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(pal.separator.hsla())
                            .bg(c.surface_raised.hsla())
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(IconTile::new(IconName::Blocks, 225.0).size(24.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(1.0))
                                            .child(Text::new(p.name.clone()).role(TextRole::Subheadline).truncate())
                                            .child(
                                                Text::caption(p.description.clone()).tone(Tone::Secondary).truncate(),
                                            ),
                                    ),
                            )
                            .child(Badge::new(format!("{} release(s)", p.versions.len())).status(Status::Neutral)),
                    );
                }
            } else if let Some(err) = &cat_res.error {
                body = body.child(Text::caption(format!("{title}: {err}")).tone(Tone::Warning));
            }
        }
    }

    let footer = div()
        .h(px(42.0))
        .px(px(14.0))
        .border_t_1()
        .border_color(pal.separator.hsla())
        .bg(pal.toolbar_bg.hsla())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    Text::caption("Browser-based legacy plugin panels open in DBX Web.")
                        .tone(Tone::Secondary)
                        .truncate(),
                )
                .child(
                    Button::new("pl-open-dbx-web", "Open DBX Web")
                        .ghost()
                        .small()
                        .on_click(|_, _, cx| cx.open_url("http://127.0.0.1:3000")),
                ),
        )
        .child(Button::new("pl-done", "Done").primary().small().on_click(move |_, w, cx| on_close_done(w, cx)));

    div()
        .id("thoptera-plugins-window")
        .size_full()
        .bg(pal.content_bg.hsla())
        .flex()
        .flex_col()
        .child(controls_bar)
        .child(body)
        .child(footer)
        .into_any_element()
}
