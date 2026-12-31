//! The line under the editor: what a function takes, and how a statement can go on.

use gpui_kit::component::input::{Rope, RopeExt as _};
use gpui_kit::{AnyElement, App, Entity, div, prelude::FluentBuilder as _, px};
use prism_ui::prelude::*;

use super::SqlCompletionProvider;
use super::context::{Expects, Statement, call_at};
use super::problems::Severity;
use super::words::help;
use crate::features::query::QueryTabState;
use crate::theme::NavicatPalette;

/// The guide looks at less of a long text than the list does: it follows every step of the cursor.
const REACH: usize = 32 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Guide {
    #[default]
    Nothing,
    /// Nothing is written yet.
    Empty,
    /// Inside the parentheses of a function.
    Call { name: String, parameters: Vec<String>, current: usize, meaning: &'static str },
    /// What can stand at the cursor.
    Next(String),
    /// A field of a template, and how many there are.
    Field(usize, usize),
}

impl SqlCompletionProvider {
    pub fn guide(&self, text: &Rope, cursor: usize) -> Guide {
        let from = match cursor.checked_sub(REACH) {
            Some(from) => text.line_start_offset(text.offset_to_point(from).row),
            None => 0,
        };
        let to = (cursor + REACH).min(text.len());
        let to = (to..=text.len()).find(|at| text.is_char_boundary(*at)).unwrap_or(text.len());
        let part = text.slice(from..to).to_string();
        if from == 0 && part.trim().is_empty() {
            return Guide::Empty;
        }
        let cursor = cursor - from;
        for (name, current) in call_at(&part, cursor, self.db_type) {
            let Some(parameters) = self.words.functions.get(name.as_str()).filter(|p| !p.is_empty()) else { continue };
            let parameters: Vec<String> = parameters.split(',').map(|p| p.trim().to_string()).collect();
            // The last one can be repeated, as in `CONCAT(value, ...values)`.
            let current = current.min(parameters.len() - 1);
            let meaning = help(&name).map(|(meaning, _)| meaning).unwrap_or_default();
            return Guide::Call { name, parameters, current, meaning };
        }
        let Some((statement, place)) = Statement::at(&part, cursor, self.db_type) else { return Guide::Nothing };
        if !place.qualifier.is_empty() || place.quoted {
            return Guide::Nothing;
        }
        let known = |word: &&&str| self.words.keywords.contains(*word);
        let next: Vec<&str> = statement.next(&place).iter().filter(known).copied().collect();
        match place.expects {
            Expects::Table => Guide::Next("the name of a table or view".into()),
            Expects::Value => Guide::Next("a column, a value or a function".into()),
            _ if next.is_empty() => Guide::Nothing,
            _ => Guide::Next(next.join("  ")),
        }
    }
}

/// One line of its own height, so that the text above never moves.
pub fn render_guide(query: &Entity<QueryTabState>, cx: &App) -> AnyElement {
    let state = query.read(cx);
    let c = cx.prism().tokens().colors;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let menu = state.editor.read(cx).completion_menu_state().open;
    let quiet = |text: String| Text::caption(text).tone(Tone::Secondary).truncate();
    let shortcut = if cfg!(target_os = "macos") { "⌃Space" } else { "Ctrl+Space" };
    let line = div().flex().items_center().min_w_0().flex_1().gap(px(6.0));
    let problems = state.completion.problems.borrow();
    let first = problems.iter().find(|problem| problem.severity != Severity::Notice).or(problems.first());
    let line = match (&state.guide, first) {
        (Guide::Nothing | Guide::Empty | Guide::Next(_), Some(problem)) => {
            let fix = if cfg!(target_os = "macos") { "⌥↩ on it for a fix" } else { "Alt+Enter on it for a fix" };
            let tone = if problem.severity == Severity::Error { Tone::Danger } else { Tone::Warning };
            line.child(Text::caption(problem.message.clone()).tone(tone).truncate())
                .when(problems.len() > 1, |d| d.child(quiet(format!("and {} more", problems.len() - 1))))
                .when(!problem.fixes.is_empty(), |d| d.child(quiet(fix.into())))
        }
        (Guide::Nothing, None) => line,
        (Guide::Empty, _) => {
            line.child(quiet("Write SELECT to read rows, or the name of a table for statements made for it".into()))
        }
        (Guide::Next(what), _) => line.child(quiet(format!("Next: {what}"))),
        (Guide::Field(at, of), _) => {
            line.child(quiet(format!("Field {at} of {of}: write over it. Tab goes on, Shift+Tab goes back, Esc ends")))
        }
        (Guide::Call { name, parameters, current, meaning }, _) => {
            let mut call = div().flex().flex_shrink_0().items_center().child(Text::caption(format!("{name}(")));
            for (ix, parameter) in parameters.iter().enumerate() {
                let here = ix == *current;
                let comma = if ix + 1 < parameters.len() { ", " } else { "" };
                call = call.child(
                    div().when(here, |d| d.text_color(c.accent.hsla())).child(
                        Text::caption(format!("{parameter}{comma}"))
                            .when(here, |t| t.weight(prism_ui::tokens::Weight::SEMIBOLD)),
                    ),
                );
            }
            line.child(call.child(Text::caption(")"))).child(quiet((*meaning).into()))
        }
    };
    let keys = if menu { "↑↓ choose · Tab accept · Esc close".into() } else { format!("{shortcut} suggestions") };
    div()
        .id("query-guide")
        .w_full()
        .h(px(22.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .bg(pal.toolbar_bg.hsla())
        .border_t_1()
        .border_color(pal.separator.hsla())
        .child(line)
        .child(div().flex_shrink_0().child(Text::caption(keys).tone(Tone::Secondary)))
        .into_any_element()
}
