//! The master password in Preferences: set, change and remove.

use dbx_core::persistence::secret_access::MASTER_PASSWORD_MIN_CHARS;
use dbx_core::persistence::storage::Storage;
use gpui_kit::{App, Context, Window};
use prism_ui::prelude::*;
use tokio_util::sync::CancellationToken;

use super::ThopteraWorkspace;
use crate::app::{AppServices, secret_error};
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

    pub(crate) fn ask_new_master_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(storage) = storage(cx) else { return };
        let this = cx.entity().downgrade();
        field_dialog(
            window,
            cx,
            "Master Password",
            "It protects the passwords saved on this computer. Nobody can recover it for you.",
            vec![DialogField::new("New password", "").masked(), DialogField::new("Repeat it", "").masked()],
            "Save",
            move |values, window, cx| {
                let [new, repeated] = values.as_slice() else { return Ok(()) };
                check(new, repeated)?;
                let (storage, new) = (storage.clone(), new.clone());
                let _ = this.update(cx, |ws, cx| {
                    ws.change_password_protection(
                        "The master password is set",
                        async move { storage.set_master_password(&new).await },
                        window,
                        cx,
                    )
                });
                Ok(())
            },
        );
    }

    pub(crate) fn remove_master_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(storage) = storage(cx) else { return };
        self.change_password_protection(
            "Saved passwords use the system's store",
            async move { storage.remove_master_password().await },
            window,
            cx,
        );
    }

    fn change_password_protection(
        &mut self,
        done: &'static str,
        change: impl Future<Output = Result<(), String>> + Send + 'static,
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
                        toast(window, cx, Status::Danger, "Password protection was not changed", Some(error.into()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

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
