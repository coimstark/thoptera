use prism_ui::prelude::*;

pub fn confirm_destructive_sql(
    window: &mut Window,
    cx: &mut App,
    action_title: impl Into<SharedString>,
    summary: impl Into<SharedString>,
    confirm_label: impl Into<SharedString>,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
) {
    confirm(window, cx, action_title, summary, confirm_label, true, on_confirm);
}
