use gpui_kit::{App, Window};
use prism_ui::prelude::*;

use super::{DialogField, field_dialog};

/// Asks for a password that was deliberately not saved.
pub fn prompt_password(
    window: &mut Window,
    cx: &mut App,
    connection: SharedString,
    account: SharedString,
    on_submit: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    let message = if account.is_empty() {
        "Enter the password. It is kept until you quit.".to_string()
    } else {
        format!("Enter the password for {account}. It is kept until you quit.")
    };
    let title = format!("Password for {connection}");
    let field = DialogField::new("Password", "").masked();
    field_dialog(window, cx, title, message, vec![field], "Connect", move |mut values, window, cx| {
        let password = values.pop().filter(|p| !p.is_empty()).ok_or("Enter a password.")?;
        on_submit(password, window, cx);
        Ok(())
    });
}
