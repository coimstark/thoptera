//! Explains why a saved password needs permission before the system asks for it, and asks for
//! the master password of a profile that has one.

use std::cell::RefCell;
use std::rc::Rc;

use dbx_core::persistence::secret_access::{SecretAccessQuestion, SecretAccessRequest};
use dbx_core::persistence::storage::Storage;
use gpui_kit::{App, Window};
use tokio::sync::mpsc;

use super::ssh_prompt::in_front_window;
use super::{DialogField, field_dialog};

pub fn install_secret_prompts(storage: &Storage, window: &mut Window, cx: &mut App) {
    let (tx, mut requests) = mpsc::channel::<SecretAccessRequest>(4);
    storage.install_secret_access_gateway(tx);
    window
        .spawn(cx, async move |cx| {
            while let Some(request) = requests.recv().await {
                // If no window can show it, dropping the request refuses the access.
                in_front_window(cx, move |window, cx| show(request, window, cx));
            }
        })
        .detach();
}

fn show(request: SecretAccessRequest, window: &mut Window, cx: &mut App) {
    let (title, message, fields, ok) = match request.question {
        SecretAccessQuestion::PlatformStore => (
            "Allow Access to Your Saved Passwords",
            "Your saved passwords are encrypted, and their key is in your macOS keychain. macOS asks before an app \
             that was just installed or updated may read it.\n\nmacOS now shows its own dialog. Enter your Mac login \
             password there and choose Always Allow. It then does not ask again until the next update.\n\nTo avoid \
             the keychain, set a master password in Preferences.",
            Vec::new(),
            "Continue",
        ),
        SecretAccessQuestion::MasterPassword { previous_was_wrong } => (
            "Master Password",
            if previous_was_wrong {
                "That was not the master password. Try again."
            } else {
                "Enter the master password to use your saved passwords. They stay available until you quit."
            },
            vec![DialogField::new("Password", "").masked()],
            "Unlock",
        ),
    };
    let asks_for_text = !fields.is_empty();
    // Closing the dialog drops the sender, which the engine takes as a refusal.
    let responder = Rc::new(RefCell::new(Some(request.responder)));
    field_dialog(window, cx, title, message, fields, ok, move |mut values, _, _| {
        let answer = values.pop().unwrap_or_default();
        if asks_for_text && answer.is_empty() {
            return Err("Enter the master password.".into());
        }
        if let Some(responder) = responder.borrow_mut().take() {
            let _ = responder.send(Some(answer));
        }
        Ok(())
    });
}
