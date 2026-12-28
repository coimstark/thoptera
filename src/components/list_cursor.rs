use gpui_kit::{App, Context, Entity, FocusHandle, KeyDownEvent, ScrollStrategy, UniformListScrollHandle};

/// How far Page Up and Page Down go.
const PAGE: usize = 15;

/// The row of a list that the keyboard is on.
pub struct ListCursor {
    pub focus: FocusHandle,
    pub scroll: UniformListScrollHandle,
    /// The key of the row. The list decides what a key is.
    pub at: Option<String>,
}

impl ListCursor {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self { focus: cx.focus_handle().tab_stop(true), scroll: UniformListScrollHandle::new(), at: None }
    }
}

/// Puts the cursor on the row `ix` with this key, and shows it.
pub fn put_cursor(cursor: &Entity<ListCursor>, ix: usize, key: &str, cx: &mut App) {
    cursor.update(cx, |cursor, cx| {
        cursor.at = Some(key.to_owned());
        cursor.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        cx.notify();
    });
}

/// The row that a key leads to from `at`, in a list of `len` rows, or `None` if the key does not move.
pub fn step(event: &KeyDownEvent, at: Option<usize>, len: usize) -> Option<usize> {
    let last = len.checked_sub(1)?;
    let m = &event.keystroke.modifiers;
    if m.control || m.alt || m.platform {
        return None;
    }
    match event.keystroke.key.as_str() {
        "down" => Some(at.map_or(0, |ix| (ix + 1).min(last))),
        "up" => Some(at.map_or(last, |ix| ix.saturating_sub(1))),
        "pagedown" => Some((at.unwrap_or(0) + PAGE).min(last)),
        "pageup" => Some(at.unwrap_or(0).saturating_sub(PAGE)),
        "home" => Some(0),
        "end" => Some(last),
        _ => None,
    }
}

/// Whether a key opens the row that the cursor is on.
pub fn opens(event: &KeyDownEvent) -> bool {
    event.keystroke.key == "enter" && !event.keystroke.modifiers.modified()
}
