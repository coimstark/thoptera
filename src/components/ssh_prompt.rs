//! Questions the engine asks while it connects: whether an SSH server can be trusted, and
//! secrets that were not saved. Without this, DBX refuses every server it does not know.

use crate::components::toast;
use std::cell::RefCell;
use std::rc::Rc;

use dbx_core::db::ssh_prompt::{
    SshHostKeyNotice, SshPromptAnswer, SshPromptEnvelope, SshPromptKind, SshPromptRequest, install_ssh_notice_gateway,
    install_ssh_prompt_gateway,
};
use gpui_kit::{App, AsyncWindowContext, Window};
use prism_ui::prelude::*;
use tokio::sync::mpsc;

use super::{DialogField, field_dialog};

/// Shows the engine's questions in whichever Thoptera window is in front.
pub fn install_ssh_prompts(window: &mut Window, cx: &mut App) {
    let (prompt_tx, mut prompts) = mpsc::channel::<SshPromptEnvelope>(16);
    let (notice_tx, mut notices) = mpsc::channel::<SshHostKeyNotice>(16);
    install_ssh_prompt_gateway(prompt_tx);
    install_ssh_notice_gateway(notice_tx);
    window
        .spawn(cx, async move |cx| {
            while let Some(prompt) = prompts.recv().await {
                // If no window can show it, dropping the prompt refuses the connection.
                in_front_window(cx, move |window, cx| show(prompt, window, cx));
            }
        })
        .detach();
    window
        .spawn(cx, async move |cx| {
            while let Some(notice) = notices.recv().await {
                in_front_window(cx, move |window, cx| {
                    toast(window, cx, Status::Warning, "SSH server key", Some(notice.message.into()));
                });
            }
        })
        .detach();
}

pub(super) fn in_front_window(cx: &mut AsyncWindowContext, show: impl FnOnce(&mut Window, &mut App) + 'static) {
    let front = cx.update(|window, cx| cx.active_window().unwrap_or_else(|| window.window_handle()));
    if let Ok(front) = front {
        let _ = front.update(cx, |_, window, cx| show(window, cx));
    }
}

fn show(prompt: SshPromptEnvelope, window: &mut Window, cx: &mut App) {
    let SshPromptEnvelope { request, responder } = prompt;
    let (title, message, ok) = wording(&request);
    let asks_for_text = matches!(request.kind, SshPromptKind::SecretInput | SshPromptKind::UserInput);
    let mut fields = Vec::new();
    if asks_for_text {
        let field = DialogField::new("Answer", request.default_value.clone().unwrap_or_default());
        fields.push(if request.echo { field } else { field.masked() });
    }
    // Closing the dialog drops the sender, which the engine takes as a refusal.
    let responder = Rc::new(RefCell::new(Some(responder)));
    field_dialog(window, cx, title, message, fields, ok, move |mut values, _, _| {
        let answer = match values.pop() {
            Some(text) => SshPromptAnswer::Secret(text),
            None => SshPromptAnswer::Accept { remember: true },
        };
        if let Some(responder) = responder.borrow_mut().take() {
            let _ = responder.send(answer);
        }
        Ok(())
    });
}

fn wording(request: &SshPromptRequest) -> (String, String, &'static str) {
    let server = format!("{}:{}", request.host, request.port);
    let key = format!(
        "{} {}",
        request.key_type.as_deref().unwrap_or("Key"),
        request.fingerprint.as_deref().unwrap_or("without a fingerprint")
    );
    match request.kind {
        SshPromptKind::HostKeyVerify => (
            "Unknown SSH Server".into(),
            format!(
                "Thoptera has not connected to {server} before. Its key is {key}. \
                 Continue only if this is the fingerprint the server's administrator gave you."
            ),
            "Trust and Connect",
        ),
        SshPromptKind::HostKeyChanged => (
            "The SSH Server's Key Has Changed".into(),
            format!(
                "Someone may be intercepting the connection to {server}, or the server was reinstalled. \
                 The saved key was {}, the new one is {key}. Do not continue unless you know why it changed.",
                request.previous_fingerprint.as_deref().unwrap_or("unknown")
            ),
            "Replace the Saved Key",
        ),
        SshPromptKind::WorkerUploadConsent => (
            request.title.clone().unwrap_or_else(|| format!("Allow a Helper Program on {}", request.host)),
            request.prompt.clone().unwrap_or_else(|| format!("DBX has to copy a helper program to {server}.")),
            "Allow",
        ),
        SshPromptKind::SecretInput | SshPromptKind::UserInput => {
            let mut message = request.prompt.clone().unwrap_or_else(|| "The server asks for a reply.".into());
            if !request.options.is_empty() {
                let options: Vec<_> = request.options.iter().map(|o| format!("{} ({})", o.value, o.label)).collect();
                message = format!("{message} Possible answers: {}.", options.join(", "));
            }
            (request.title.clone().unwrap_or(server), message, "Continue")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbx_core::db::ssh_prompt::{host_key_changed_request, host_key_verify_request};

    #[test]
    fn host_key_questions_show_what_has_to_be_compared() {
        let fingerprint = Some("SHA256:new".to_string());
        let (_, text, _) = wording(&host_key_verify_request("db.example", 2222, None, fingerprint.clone()));
        assert!(text.contains("db.example:2222") && text.contains("SHA256:new"));
        let changed = host_key_changed_request("db.example", 22, None, fingerprint, Some("SHA256:old".into()));
        let (title, text, _) = wording(&changed);
        assert!(title.contains("Changed") && text.contains("SHA256:old") && text.contains("SHA256:new"));
    }
}
