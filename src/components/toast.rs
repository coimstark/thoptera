use gpui_kit::component::Theme;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::{App, Pixels, Role, TestSupportExt as _, Window, div, px};
use prism_ui::prelude::*;

const BESIDE_THE_LAST_BUTTONS: Pixels = px(110.);

/// A message at the top of the window. It looks like PRISM's, but a screen reader can read it too.
pub fn toast(
    window: &mut Window,
    cx: &mut App,
    status: Status,
    title: impl Into<SharedString>,
    message: Option<SharedString>,
) {
    let kind = match status {
        Status::Success => NotificationType::Success,
        Status::Warning => NotificationType::Warning,
        Status::Danger => NotificationType::Error,
        _ => NotificationType::Info,
    };
    let title = title.into();
    let spoken: SharedString = match &message {
        Some(message) => format!("{title}: {message}").into(),
        None => title.clone(),
    };
    let note = Notification::new().with_type(kind).content(move |_, _, _| {
        div()
            .id("toast-text")
            .test_support()
            .role(Role::Alert)
            .aria_label(spoken.clone())
            .flex()
            .flex_col()
            .text_sm()
            .child(div().font_weight(gpui_kit::FontWeight::SEMIBOLD).child(title.clone()))
            .children(message.clone().map(|message| div().child(message)))
            .into_any_element()
    });
    // The right of the toolbar is the only place where nobody has anything to press.
    if Theme::global(cx).notification.margins.right != BESIDE_THE_LAST_BUTTONS {
        let margins = &mut Theme::global_mut(cx).notification.margins;
        margins.top = px(30.);
        margins.right = BESIDE_THE_LAST_BUTTONS;
    }
    window.push_notification(note, cx);
}
