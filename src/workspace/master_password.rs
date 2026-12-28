//! The master password in Preferences: set, change, remove, lock, and what to do without it.

use std::pin::Pin;

use dbx_core::persistence::secret_access::MASTER_PASSWORD_MIN_CHARS;
use dbx_core::persistence::storage::Storage;
use gpui_kit::{App, Context, Window};
use prism_ui::prelude::*;
use tokio_util::sync::CancellationToken;

use super::ThopteraWorkspace;
use crate::app::{AppServices, lock_saved_secrets, secret_error};
use crate::components::toast;
use crate::components::{DialogField, field_dialog};
use crate::tasks::DbRuntime;

fn storage(cx: &App) -> Option<Storage> {
    cx.global::<AppServices>().app_state().ok().map(|state| state.storage.clone())
}

fn check(new: &str, repeated: &str) -> Result<(), String> {
    if new.chars().count() < MASTER_PASSWORD_MIN_CHARS {
        return Err(format!("Use at least {MASTER_PASSWORD_MIN_CHARS} characters."));
    }
    if new != repeated {
        return Err("The two passwords are not the same.".into());
    }
    Ok(())
}

impl ThopteraWorkspace {
    pub(crate) fn uses_master_password(&self, cx: &App) -> bool {
        storage(cx).is_some_and(|storage| storage.uses_master_password())
    }

    pub(crate) fn saved_passwords_locked(&self, cx: &App) -> bool {
        storage(cx).is_some_and(|storage| storage.is_secret_store_locked())
    }

    /// Sets a master password, or changes the one there is.
    pub(crate) fn ask_new_master_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let changes = self.uses_master_password(cx);
        let mut fields =
            vec![DialogField::new("New password", "").masked(), DialogField::new("Repeat it", "").masked()];
        if changes {
            fields.insert(0, DialogField::new("Current", "").masked());
        }
        self.ask_protection(
            if changes { "Change the Master Password" } else { "Set a Master Password" },
            "Thoptera asks for it once each time you start it, when a saved password is first needed. If you forget \
             it, nobody can recover the saved passwords. Backups made earlier can still be opened without it.",
            fields,
            "Save",
            if changes { "The master password is changed" } else { "The master password is set" },
            move |storage, values| {
                let (new, repeated) = (&values[values.len() - 2], &values[values.len() - 1]);
                check(new, repeated)?;
                let (current, new) = (changes.then(|| values[0].clone()), new.clone());
                Ok(Box::pin(async move {
                    match current {
                        Some(current) => storage.change_master_password(&current, &new).await,
                        None => storage.set_master_password(&new).await,
                    }
                }))
            },
            window,
            cx,
        );
    }

    pub(crate) fn remove_master_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_protection(
            "Remove the Master Password",
            "Your saved passwords stay, encrypted on this computer, and are used without a question.",
            vec![DialogField::new("Current", "").masked()],
            "Remove",
            "The master password is removed",
            |storage, values| {
                let current = values[0].clone();
                Ok(Box::pin(async move { storage.remove_master_password(&current).await }))
            },
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn ask_protection(
        &mut self,
        title: &'static str,
        message: &'static str,
        fields: Vec<DialogField>,
        ok: &'static str,
        done: &'static str,
        change: impl Fn(Storage, &[String]) -> Result<Change, String> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(storage) = storage(cx) else { return };
        let this = cx.entity().downgrade();
        field_dialog(window, cx, title, message, fields, ok, move |values, window, cx| {
            let change = change(storage.clone(), &values)?;
            let _ = this.update(cx, |ws, cx| ws.change_password_protection(done, change, window, cx));
            Ok(())
        });
    }

    pub(crate) fn lock_saved_passwords(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        self.mask_open_editors(window, cx);
        let change = Box::pin(async move { lock_saved_secrets(&state).await });
        self.change_password_protection("Saved passwords are locked", change, window, cx);
    }

    fn mask_open_editors(&self, window: &mut Window, cx: &mut Context<Self>) {
        for editor in [&self.standalone_editor, &self.connection_center.read(cx).editor.clone()].into_iter().flatten() {
            editor.update(cx, |editor, cx| editor.mask_secrets(window, cx));
        }
    }

    pub(crate) fn delete_saved_passwords(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let this = cx.entity().downgrade();
        confirm(
            window,
            cx,
            "Delete All Saved Passwords?",
            "Use this only if you have forgotten the master password. Every saved password, passphrase and token of \
             this profile is deleted, and this cannot be undone. Your connections stay, and you enter the passwords \
             again.",
            "Delete Saved Passwords",
            true,
            move |window, cx| {
                let state = state.clone();
                let change = Box::pin(async move {
                    state.storage.discard_saved_secrets().await?;
                    lock_saved_secrets(&state).await
                });
                let _ = this.update(cx, |ws, cx| {
                    ws.change_password_protection("The saved passwords are deleted", change, window, cx)
                });
            },
        );
    }

    fn change_password_protection(
        &mut self,
        done: &'static str,
        change: Change,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fut = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| change);
        cx.spawn_in(window, async move |this, cx| {
            let result = fut.await;
            let _ = this.update_in(cx, |_, window, cx| {
                match result {
                    Ok(()) => toast(window, cx, Status::Success, done, None),
                    Err(error) => {
                        let error = secret_error(error);
                        toast(window, cx, Status::Danger, "Nothing was changed", Some(error.into()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

type Change = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

#[cfg(test)]
mod tests {
    use super::check;

    #[test]
    fn a_new_master_password_must_be_long_enough_and_repeated() {
        assert!(check("short", "short").is_err());
        assert!(check("long enough", "long enougj").is_err());
        assert!(check("long enough", "long enough").is_ok());
    }
}
