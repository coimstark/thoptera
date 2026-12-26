//! The About box.
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::img;
use prism_ui::prelude::*;

use crate::assets::APP_ICON;

/// The DBX release that the pinned engine commit is based on (see `docs/upstream-baseline.md`).
pub const ENGINE_VERSION: &str = "0.6.85";
const PROJECT_PAGE: &str = "https://github.com/coimstark/thoptera";

pub fn open_about(window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, |dialog, _, cx| {
        let line = |text: String| Text::caption(text).tone(Tone::Secondary);
        dialog
            .title("About Thoptera")
            .w(px(360.0))
            .bg(cx.prism().colors().overlay.hsla())
            .rounded(px(cx.prism().tokens().geometry.dialog_radius))
            .close_button(false)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.0))
                    .child(img(APP_ICON).size(px(96.0)))
                    .child(Text::title("Thoptera"))
                    .child(line(format!("Version {} · COIM", env!("CARGO_PKG_VERSION"))))
                    .child(line(format!("Database engine: DBX {ENGINE_VERSION}")))
                    .child(line("Apache License 2.0".to_string())),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("about-project", "Project Page")
                            .ghost()
                            .on_click(|_, _, cx| cx.open_url(PROJECT_PAGE)),
                    )
                    .child(Button::new("about-close", "Close").primary().on_click(|_, w, cx| w.close_dialog(cx))),
            )
    });
}
