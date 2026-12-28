//! A field for a password or token.

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{App, ClipboardItem, Entity, IntoElement, ParentElement as _, Styled as _, Window, div, px};
use prism_ui::prelude::*;
use tokio_util::sync::CancellationToken;

use super::ConnectionEditorState;
use crate::app::{AppServices, secret_error};
use crate::components::toast;
use crate::tasks::DbRuntime;

/// The secret is hidden until the user asks for it. While the saved passwords are locked, showing
/// or copying one of a saved connection asks for the master password first.
pub fn secret_field(
    editor: &Entity<ConnectionEditorState>,
    id: &'static str,
    name: &'static str,
    input: &Entity<InputState>,
    cx: &App,
) -> impl IntoElement {
    let hidden = is_hidden(input, cx);
    let empty = input.read(cx).value().is_empty();
    let is_saved = editor.read(cx).base.is_some();
    let button = |ix: usize, icon: IconName, label: String| {
        IconButton::new((id, ix), icon, label).small().variant(ButtonVariant::Ghost)
    };
    let (to_show, to_copy, to_remove) = (input.clone(), input.clone(), input.clone());
    div()
        .flex()
        .items_center()
        .gap(px(2.0))
        .child(div().flex_1().min_w_0().child(control_sized(Input::new(input), ControlSize::Small, cx)))
        .child(
            button(
                0,
                if hidden { IconName::Eye } else { IconName::EyeOff },
                format!("{} the {name}", if hidden { "Show" } else { "Hide" }),
            )
            .on_click(move |_, window, cx| toggle(&to_show, is_saved, window, cx)),
        )
        .child(
            button(1, IconName::Copy, format!("Copy the {name}"))
                .disabled(empty)
                .on_click(move |_, window, cx| copy(&to_copy, name, is_saved, window, cx)),
        )
        .child(
            button(2, IconName::X, format!("Remove the {name}"))
                .disabled(empty)
                .on_click(move |_, window, cx| to_remove.update(cx, |input, cx| input.set_value("", window, cx))),
        )
}

fn is_hidden(input: &Entity<InputState>, cx: &App) -> bool {
    input.read(cx).presentation().is_masked()
}

fn toggle(input: &Entity<InputState>, is_saved: bool, window: &mut Window, cx: &mut App) {
    if !is_hidden(input, cx) {
        return input.update(cx, |input, cx| input.set_masked(true, window, cx));
    }
    let input = input.clone();
    once_unlocked(is_saved, window, cx, move |window, cx| {
        input.update(cx, |input, cx| input.set_masked(false, window, cx));
    });
}

fn copy(input: &Entity<InputState>, name: &'static str, is_saved: bool, window: &mut Window, cx: &mut App) {
    let input = input.clone();
    once_unlocked(is_saved, window, cx, move |window, cx| {
        let text = input.read(cx).value().to_string();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        toast(window, cx, Status::Success, format!("Copied the {name}"), None);
    });
}

fn once_unlocked(
    is_saved: bool,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(&mut Window, &mut App) + 'static,
) {
    let storage = cx.try_global::<AppServices>().and_then(|services| services.app_state().ok());
    let Some(storage) = storage.map(|state| state.storage.clone()).filter(|s| is_saved && s.is_secret_store_locked())
    else {
        return then(window, cx);
    };
    let unlocked = cx
        .global::<DbRuntime>()
        .run(CancellationToken::new(), move |_| async move { storage.unlock_secret_store().await });
    window
        .spawn(cx, async move |cx| {
            let result = unlocked.await;
            let _ = cx.update(|window, cx| match result {
                Ok(()) => then(window, cx),
                Err(error) => {
                    let error = secret_error(error);
                    toast(window, cx, Status::Danger, "The saved password stays locked", Some(error.into()));
                }
            });
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use dbx_core::connection::AppState;
    use dbx_core::models::connection::DatabaseType;
    use dbx_core::persistence::secret_access::SecretAccessRequest;
    use dbx_core::persistence::secret_codec::SecretKeyPolicy;
    use dbx_core::persistence::storage::Storage;
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::app::{completed, default_connection_config, load_connections, lock_saved_secrets, save_connection};

    /// The form shows and copies what was saved, and nothing while the store is locked.
    #[gpui_kit::test]
    fn a_saved_password_is_shown_and_copied_only_on_request(cx: &mut gpui_kit::TestAppContext) {
        let dir = tempfile::tempdir().expect("temp dir");
        let runtime = DbRuntime::new().expect("runtime");
        let mut config = default_connection_config(DatabaseType::Postgres, "Example");
        (config.username, config.password) = ("u".into(), "s3cret w\u{f6}rd".into());
        let (state, listed, mut questions) = runtime.block_on(async {
            let open = async || {
                let storage = Storage::open_unmigrated(&dir.path().join("dbx.db")).await.expect("storage");
                let storage = storage.with_secret_key_policy(SecretKeyPolicy::ProfileStore);
                Arc::new(AppState::new_with_plugin_dir(storage, dir.path().join("plugins")))
            };
            save_connection(open().await, config.clone()).await.expect("save");
            let state = open().await;
            let (tx, questions) = tokio::sync::mpsc::channel::<SecretAccessRequest>(1);
            state.storage.install_secret_access_gateway(tx);
            let listed = load_connections(state.clone()).await.expect("list").remove(0);
            (state.clone(), completed(&state, listed).await.expect("open"), questions)
        });

        cx.executor().allow_parking();
        cx.update(|cx| {
            prism_ui::init(Default::default(), cx);
            cx.set_global(AppServices { state: Some(state.clone()), ..AppServices::fixture() });
            cx.set_global(runtime);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|_| gpui_kit::Empty);
            gpui_kit::component::Root::new(view, window, cx)
        });
        let editor = cx.update(|window, cx| ConnectionEditorState::from_config(&listed, false, window, cx));
        let input = cx.update(|_, cx| editor.read(cx).password_input.clone());
        let clipboard = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
        };
        cx.update(|window, cx| {
            assert!(is_hidden(&input, cx));
            toggle(&input, true, window, cx);
            assert!(!is_hidden(&input, cx));
            assert_eq!(input.read(cx).value().as_ref(), config.password);
            toggle(&input, true, window, cx);
            assert!(is_hidden(&input, cx));
            assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()), None);
            copy(&input, "password", true, window, cx);
        });
        assert_eq!(clipboard(cx).as_deref(), Some(config.password.as_str()));

        // Locked: refused without an answer, and possible with the right one.
        let runtime = cx.update(|_, cx| cx.global::<DbRuntime>().handle().clone());
        runtime.block_on(async {
            state.storage.set_master_password("correct horse").await.expect("master password");
            lock_saved_secrets(&state).await.expect("lock");
        });
        for (answer, shown) in [(None, false), (Some("correct horse"), true)] {
            cx.update(|window, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
                toggle(&input, true, window, cx);
                copy(&input, "password", true, window, cx);
                assert!(is_hidden(&input, cx));
            });
            // One answer, a refusal too, serves every action that was waiting for it.
            let request = runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(30), questions.recv()).await.expect("in time")
            });
            let _ = request.expect("a question").responder.send(answer.map(str::to_string));
            let expected = if shown { config.password.as_str() } else { "before" };
            for _ in 0..200 {
                cx.run_until_parked();
                if shown && clipboard(cx).as_deref() == Some(expected) && !cx.update(|_, cx| is_hidden(&input, cx)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(if shown { 50 } else { 5 }));
            }
            assert_eq!(clipboard(cx).as_deref(), Some(expected));
            assert_eq!(cx.update(|_, cx| is_hidden(&input, cx)), !shown);
        }
    }
}
