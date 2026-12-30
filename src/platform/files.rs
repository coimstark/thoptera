//! Files and folders that the user chooses in a dialog of the system.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

use gpui_kit::{App, Global, PathPromptOptions, Task, Window};
use prism_ui::prelude::Status;

use crate::components::toast;

/// What the next dialogs answer, where nobody can operate a dialog of the system: in the tests.
#[derive(Default)]
pub struct FileAnswers(pub VecDeque<Option<PathBuf>>);

impl Global for FileAnswers {}

pub fn choose_file(prompt: &str, window: &mut Window, cx: &mut App) -> Task<Option<PathBuf>> {
    choose(false, prompt, window, cx)
}

pub fn choose_folder(prompt: &str, window: &mut Window, cx: &mut App) -> Task<Option<PathBuf>> {
    choose(true, prompt, window, cx)
}

/// Where a new file goes. The dialog of the system asks before it replaces one.
pub fn choose_new_file(name: &str, window: &mut Window, cx: &mut App) -> Task<Option<PathBuf>> {
    if cx.has_global::<FileAnswers>() {
        return Task::ready(cx.global_mut::<FileAnswers>().0.pop_front().expect("an answer for the dialog"));
    }
    let folder = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default();
    let name = name.replace(['/', '\\', ':'], "_");
    let chosen = cx.prompt_for_new_path(&folder, Some(&name));
    window.spawn(cx, async move |cx| match chosen.await {
        Ok(Ok(path)) => path,
        Ok(Err(error)) => {
            let detail = Some(format!("{error:#}").into());
            let _ = cx
                .update(|window, cx| toast(window, cx, Status::Danger, "The file dialog could not be opened", detail));
            None
        }
        Err(_) => None,
    })
}

/// `None` when the user closed the dialog. That it cannot be opened is said here.
fn choose(folder: bool, prompt: &str, window: &mut Window, cx: &mut App) -> Task<Option<PathBuf>> {
    if cx.has_global::<FileAnswers>() {
        return Task::ready(cx.global_mut::<FileAnswers>().0.pop_front().expect("an answer for the dialog"));
    }
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: !folder,
        directories: folder,
        multiple: false,
        prompt: Some(prompt.to_string().into()),
    });
    window.spawn(cx, async move |cx| match chosen.await {
        Ok(Ok(paths)) => paths?.into_iter().next(),
        Ok(Err(error)) => {
            let detail = Some(format!("{error:#}").into());
            let _ = cx
                .update(|window, cx| toast(window, cx, Status::Danger, "The file dialog could not be opened", detail));
            None
        }
        Err(_) => None,
    })
}

/// `stem.extension` in `dir`, with a number when that file exists: nothing is overwritten.
pub fn unused_path(dir: &Path, stem: &str, extension: &str) -> PathBuf {
    let stem = stem.replace(['/', '\\', ':'], "_");
    let numbered = (2..).map(|n| dir.join(format!("{stem} {n}.{extension}")));
    std::iter::once(dir.join(format!("{stem}.{extension}")))
        .chain(numbered)
        .find(|path| !path.exists())
        .expect("an unused file name exists")
}
