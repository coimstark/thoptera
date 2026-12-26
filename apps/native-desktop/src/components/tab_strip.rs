use std::rc::Rc;

use dbx_types::models::connection::DatabaseType;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::{MouseButton, ScrollHandle, prelude::FluentBuilder as _};
use prism_ui::prelude::*;

use crate::components::{NavIcon, NavIconKind, ProviderIcon};
use crate::theme::NavicatPalette;

#[derive(Clone, Copy, Debug)]
pub enum TabIcon {
    Provider(DatabaseType),
    Nav(NavIconKind),
    Named(IconName),
}

pub struct TabItemView {
    pub id: SharedString,
    pub title: SharedString,
    pub icon: TabIcon,
    pub dirty: bool,
    pub active: bool,
    pub closable: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn render_tab_strip(
    objects_active: bool,
    tabs: Vec<TabItemView>,
    on_select_objects: impl Fn(&mut Window, &mut App) + 'static,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    on_close: impl Fn(usize, &mut Window, &mut App) + 'static,
    // Panes that change the width of the strip when they open or close.
    panes: (bool, bool),
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let active = tabs.iter().position(|tab| tab.active).filter(|_| !objects_active);
    let shown = (active, tabs.len(), panes, window.viewport_size().width);
    let reveal = window.use_keyed_state("thoptera-tab-reveal", cx, |_, _| (ScrollHandle::new(), None));
    // Only when something changed: otherwise the strip could not be scrolled by hand.
    let scroll = reveal.update(cx, |(scroll, last), _| {
        if last.replace(shown) != Some(shown)
            && let Some(active) = active
        {
            scroll.scroll_to_item(active);
        }
        scroll.clone()
    });
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let dark = cx.prism().is_dark();
    let pal = NavicatPalette::for_theme(dark, &c);
    let on_select = Rc::new(on_select);
    let on_close = Rc::new(on_close);
    let list: Vec<_> = tabs.iter().map(|tab| (tab.title.clone(), tab.active && !objects_active)).collect();
    let on_pick = on_select.clone();

    let objects_tab = div()
        .id("tab-objects-pinned")
        .cursor_pointer()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .w(px(124.0))
        .h_full()
        .px(px(12.0))
        .border_r_1()
        .border_color(pal.separator.hsla())
        .bg(if objects_active { pal.content_bg } else { pal.tab_bar_bg }.hsla())
        .when(!objects_active, |d| d.hover(move |s| s.bg(pal.content_bg.with_alpha(0.55).hsla())))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| on_select_objects(window, cx))
        .child(audited_text(
            div()
                .text_size(px(12.0))
                .font_weight(if objects_active { gpui_kit::FontWeight::SEMIBOLD } else { gpui_kit::FontWeight::MEDIUM })
                .text_color(if objects_active { c.text } else { c.text_secondary }.hsla()),
            "Objects",
        ));

    div()
        .id("thoptera-tab-strip")
        .flex()
        .flex_shrink_0()
        .items_center()
        .w_full()
        .h(px(28.0))
        .bg(pal.tab_bar_bg.hsla())
        .border_b_1()
        .border_color(pal.separator.hsla())
        .child(objects_tab)
        .child(
            div()
                .id("thoptera-tab-scroll")
                .flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .overflow_x_scroll()
                .track_scroll(&scroll)
                .children(tabs.into_iter().enumerate().map(|(ix, tab)| {
                    let on_select = on_select.clone();
                    let on_close = on_close.clone();
                    let is_active = !objects_active && tab.active;
                    let tab_bg = if is_active { pal.content_bg } else { pal.tab_bar_bg };
                    let text_tone = if is_active { Tone::Primary } else { Tone::Secondary };

                    div()
                        .id(("tab-item", ix))
                        .flex()
                        .flex_shrink_0()
                        .min_w(px(120.0))
                        .max_w(px(230.0))
                        .h_full()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(10.0))
                        .border_r_1()
                        .border_color(pal.separator.hsla())
                        .bg(tab_bg.hsla())
                        .when(!is_active, |d| d.hover(move |s| s.bg(pal.content_bg.with_alpha(0.55).hsla())))
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            on_select(ix, window, cx);
                        })
                        .when(tab.closable, |d| {
                            let on_close = on_close.clone();
                            d.child(
                                IconButton::new(("tab-close", ix), IconName::X, "Close tab")
                                    .small()
                                    .variant(ButtonVariant::Ghost)
                                    .on_click(move |_, window, cx| on_close(ix, window, cx)),
                            )
                        })
                        .child(match tab.icon {
                            TabIcon::Provider(db_type) => ProviderIcon::new(db_type).size(14.0).into_any_element(),
                            TabIcon::Nav(kind) => NavIcon::new(kind).size(14.0).into_any_element(),
                            TabIcon::Named(icon_name) => Icon::new(icon_name)
                                .size(14.0)
                                .tone(if is_active { Tone::Accent } else { Tone::Secondary })
                                .into_any_element(),
                        })
                        .child(
                            div().min_w_0().flex_1().child(
                                Text::new(tab.title)
                                    .role(TextRole::Caption)
                                    .tone(text_tone)
                                    .weight(if is_active {
                                        prism_ui::tokens::Weight::SEMIBOLD
                                    } else {
                                        prism_ui::tokens::Weight::MEDIUM
                                    })
                                    .truncate(),
                            ),
                        )
                        .when(tab.dirty, |d| {
                            d.child(div().flex_shrink_0().size(px(5.0)).rounded_full().bg(c.warning.base.hsla()))
                        })
                })),
        )
        .when(list.len() > 1, |d| {
            d.child(
                div().flex_shrink_0().px(px(4.0)).child(MenuButton::new(
                    "tab-list-menu",
                    IconButton::new("tab-list", IconName::ChevronsRight, "List Open Tabs")
                        .small()
                        .variant(ButtonVariant::Ghost),
                    move |menu, _, _| {
                        list.iter().enumerate().fold(menu, |menu, (ix, (title, active))| {
                            let on_pick = on_pick.clone();
                            menu.item(
                                PopupMenuItem::new(title.clone())
                                    .checked(*active)
                                    .on_click(move |_, window, cx| on_pick(ix, window, cx)),
                            )
                        })
                    },
                )),
            )
        })
        .into_any_element()
}
