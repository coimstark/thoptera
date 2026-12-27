//! Asks for the master password of a profile that has one, and explains the one time that the
//! system asks for the key an earlier version kept in its credential store.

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
        SecretAccessQuestion::MigrateFromPlatformStore => (
            "Move Your Saved Passwords, Once",
            "An earlier version of Thoptera kept the key of your saved passwords in the macOS keychain. This version \
             keeps it with your profile, so that updates no longer ask.\n\nTo move your passwords, macOS now shows \
             its own dialog. Enter your Mac login password there and choose Allow. This happens once.\n\nIf you \
             cancel, nothing is changed or lost, and Thoptera asks again when a saved password is needed.",
            Vec::new(),
            "Continue",
        ),
        SecretAccessQuestion::MasterPassword { previous_was_wrong } => (
            "Master Password",
            if previous_was_wrong {
                "That was not the master password. Try again."
            } else {
                "Enter the master password to use your saved passwords. They stay available until you \
                 lock them or quit."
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
