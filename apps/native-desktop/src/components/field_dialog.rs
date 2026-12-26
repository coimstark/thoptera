use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::dialog::{DialogButtonProps, DialogFooter};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{App, Window, div, px};
use prism_ui::prelude::*;

/// One line of a [`field_dialog`].
pub struct DialogField {
    label: SharedString,
    value: String,
    placeholder: SharedString,
    masked: bool,
}

impl DialogField {
    pub fn new(label: impl Into<SharedString>, value: impl Into<String>) -> Self {
        Self { label: label.into(), value: value.into(), placeholder: "".into(), masked: false }
    }

    pub fn placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.placeholder = text.into();
        self
    }

    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }
}

/// Asks for a few values. `on_submit` gets them in the order of `fields`; when it returns
/// an error, the dialog stays open and shows it.
pub fn field_dialog(
    window: &mut Window,
    cx: &mut App,
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    fields: Vec<DialogField>,
    ok_label: impl Into<SharedString>,
    on_submit: impl Fn(Vec<String>, &mut Window, &mut App) -> Result<(), String> + 'static,
) {
    let (title, message, ok_label) = (title.into(), message.into(), ok_label.into());
    let inputs: Vec<_> = fields
        .into_iter()
        .map(|field| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(field.placeholder)
                    .masked(field.masked)
                    .default_value(field.value)
            });
            (field.label, input)
        })
        .collect();
    let error = cx.new(|_| None::<SharedString>);
    let submit = {
        let (inputs, error) = (inputs.clone(), error.clone());
        Rc::new(move |window: &mut Window, cx: &mut App| {
            let values = inputs.iter().map(|(_, input)| input.read(cx).value().to_string()).collect();
            if let Err(problem) = on_submit(values, window, cx) {
                error.update(cx, |error, cx| {
                    *error = Some(problem.into());
                    cx.notify();
                });
                window.refresh();
                return false;
            }
            // The dialog may outlive this call for its closing animation.
            for (_, input) in &inputs {
                input.update(cx, |input, cx| input.set_value("", window, cx));
            }
            true
        })
    };
    let first = inputs.first().map(|(_, input)| input.clone());
    window.open_dialog(cx, move |dialog, _, cx| {
        let (on_ok, on_click) = (submit.clone(), submit.clone());
        let problem = error.read(cx).clone();
        let rows = inputs.iter().map(|(label, input)| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().w(px(100.0)).flex().justify_end().child(Text::caption(format!("{label}:"))))
                .child(div().flex_1().child(Input::new(input)))
        });
        dialog
            .title(title.clone())
            .w(px(440.0))
            .bg(cx.prism().colors().overlay.hsla())
            .rounded(px(cx.prism().tokens().geometry.dialog_radius))
            .close_button(false)
            // The second click of a double-click that opened it must not dismiss it.
            .overlay_closable(false)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(Text::new(message.clone()).tone(Tone::Secondary))
                    .children(rows)
                    .children(problem.map(|text| Banner::new(Status::Danger, text))),
            )
            .button_props(DialogButtonProps::default().show_cancel(true))
            .on_ok(move |_, window, cx| on_ok(window, cx))
            .footer(
                DialogFooter::new()
                    .child(Button::new("field-cancel", "Cancel").ghost().on_click(|_, w, cx| w.close_dialog(cx)))
                    .child(Button::new("field-ok", ok_label.clone()).primary().on_click(move |_, window, cx| {
                        if on_click(window, cx) {
                            window.close_dialog(cx);
                        }
                    })),
            )
    });
    if let Some(input) = first {
        input.update(cx, |input, cx| input.focus(window, cx));
    }
}
