//! Reads what the suggestions need, without holding up the typing.

use gpui_kit::component::highlighter::{Diagnostic, DiagnosticSeverity};
use gpui_kit::component::input::{
    Backspace, Enter, Escape, IndentInline, MoveDown, MoveUp, OutdentInline, RopeExt as _,
};
use gpui_kit::{Context, Entity, Focusable as _, InteractiveElement, WeakEntity, Window};
use tokio_util::sync::CancellationToken;

use std::collections::HashMap;
use std::time::Duration;

use dbx_core::db::ForeignKeyInfo;
use dbx_core::query::ExecuteMultiResult;

use super::{Fields, Finding, Guide, Meaning, Need, Severity};
use crate::app::parameters::parameter_names;
use crate::app::{
    AppServices, NamedColumn, NamedObject, Places, list_completion_columns, list_completion_keys,
    list_completion_names, list_places,
};
use crate::features::query::QueryTabState;
use crate::tasks::DbRuntime;

enum Found {
    Schemas(Places),
    Objects(Vec<NamedObject>),
    Columns(Vec<NamedColumn>, Vec<ForeignKeyInfo>),
    Keys(HashMap<String, Vec<ForeignKeyInfo>>),
}

/// Reads `needs` and shows the open list again with what they bring.
pub fn load(query: &WeakEntity<QueryTabState>, needs: Vec<Need>, window: &mut Window, cx: &mut gpui_kit::App) {
    let _ = query.update(cx, |tab, cx| {
        for need in needs {
            tab.read_for_completion(need, window, cx);
        }
    });
}

impl QueryTabState {
    /// Forgets what is known about the database, and reads the beginning again.
    pub fn reload_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.completion_catalog.take();
        self.completion_epoch += 1;
        self.read_for_completion(Need::Schemas, window, cx);
    }

    fn read_for_completion(&mut self, need: Need, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let Some(connection) = self.connection_id.clone().filter(|_| !self.closed) else { return };
        if !self.completion_catalog.borrow_mut().asked.insert(need.clone()) {
            return;
        }
        let (epoch, wanted, db_type, database) =
            (self.completion_epoch, need.clone(), self.db_type, self.database.clone());
        let schema = self.schema.clone();
        let tables = match &need {
            Need::Keys { schema } => self.completion_catalog.borrow().objects.get(schema).map_or(0, Vec::len),
            _ => 0,
        };
        let reading = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| async move {
            Ok::<_, String>(match need {
                Need::Schemas => Found::Schemas(list_places(&state, &connection, db_type, &database, &schema).await?),
                Need::Objects { schema } => {
                    Found::Objects(list_completion_names(state, connection, db_type, database, schema).await?)
                }
                Need::Columns { schema, table } => {
                    let read = list_completion_columns(state, connection, db_type, database, schema, table);
                    let (columns, keys) = read.await?;
                    Found::Columns(columns, keys)
                }
                Need::Keys { schema } => {
                    Found::Keys(list_completion_keys(state, connection, db_type, database, schema, tables).await?)
                }
            })
        });
        cx.spawn_in(window, async move |tab, cx| {
            let found = reading.await;
            let _ = tab.update_in(cx, |tab, window, cx| {
                if tab.completion_epoch == epoch {
                    tab.found_for_completion(wanted, found, window, cx);
                }
            });
        })
        .detach();
    }

    fn found_for_completion(
        &mut self,
        need: Need,
        found: Result<Found, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut next = None;
        match (need, found) {
            (_, Ok(Found::Schemas(Places { schemas, schema: home, mariadb }))) => {
                let mut catalog = self.completion_catalog.borrow_mut();
                (catalog.known, catalog.schemas, catalog.home) = (true, schemas, home.clone());
                catalog.mariadb = mariadb;
                next = Some(Need::Objects { schema: home });
            }
            (Need::Objects { schema }, Ok(Found::Objects(objects))) => {
                self.completion_catalog.borrow_mut().objects.insert(schema, objects);
            }
            (Need::Columns { schema, table }, Ok(Found::Columns(columns, keys))) => {
                let mut catalog = self.completion_catalog.borrow_mut();
                catalog.keys.insert((schema.clone(), table.clone()), keys);
                catalog.columns.insert((schema, table), columns);
            }
            (Need::Keys { schema }, Ok(Found::Keys(keys))) => {
                let mut catalog = self.completion_catalog.borrow_mut();
                for (table, keys) in keys {
                    catalog.keys.insert((schema.clone(), table), keys);
                }
            }
            (need, Err(error)) => {
                let what = match need {
                    Need::Schemas => "the schemas".to_string(),
                    Need::Objects { schema } => format!("the names in {schema}"),
                    Need::Columns { table, .. } => format!("the columns of {table}"),
                    Need::Keys { schema } => format!("the foreign keys in {schema}"),
                };
                self.log_warning(format!("Suggestions lack {what}: {error}"), cx);
            }
            _ => {}
        }
        if let Some(need) = next {
            self.read_for_completion(need, window, cx);
        }
        self.present_completion(window, cx);
        self.check_soon(window, cx);
        // The builder's list of tables shows which are views.
        cx.notify();
    }

    /// Looks for problems in the text once nobody has typed for a moment.
    pub(in crate::features::query) fn check_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.checking = Some(cx.spawn_in(window, async move |tab, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let _ = tab.update_in(cx, |tab, window, cx| tab.check(window, cx));
        }));
    }

    fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let (rope, cursor) = (editor.text().clone(), editor.cursor());
        let text = rope.to_string();
        let (mut findings, needs) = self.completion.findings(&text, cursor);
        for need in needs {
            self.read_for_completion(need, window, cx);
        }
        // It says something about the text that was sent, and about no other.
        findings.extend(self.refused.as_ref().filter(|(sent, _)| *sent == text).map(|(_, finding)| finding.clone()));
        if *self.completion.problems.borrow() == findings
            && self.editor.read(cx).diagnostics().is_none_or(|shown| shown.len() == findings.len())
        {
            return;
        }
        self.editor.update(cx, |editor, cx| {
            let Some(shown) = editor.diagnostics_mut() else { return };
            shown.reset(&rope);
            for finding in &findings {
                let place = rope.offset_to_position(finding.range.start)..rope.offset_to_position(finding.range.end);
                let severity = match finding.severity {
                    Severity::Error => DiagnosticSeverity::Error,
                    Severity::Warning => DiagnosticSeverity::Warning,
                    Severity::Notice => DiagnosticSeverity::Hint,
                };
                shown.push(Diagnostic::new(place, finding.message.clone()).with_severity(severity));
            }
            cx.notify();
        });
        self.completion.problems.replace(findings);
        cx.notify();
    }

    /// Marks where the server found the mistake, if it said that.
    pub(in crate::features::query) fn mark_refusal(
        &mut self,
        failed: &ExecuteMultiResult,
        at: usize,
        message: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.editor.read(cx).value().to_string();
        self.refused = (|| {
            let position = failed.error.as_ref()?.error_position()?;
            let sql = self.executed_sql.as_deref()?;
            // With parameters another text was sent.
            if !parameter_names(sql, self.db_type).is_empty() {
                return None;
            }
            let statements = dbx_sql::sql::split_sql_statements(sql);
            let statement = statements.get(failed.statement_index.unwrap_or(at))?;
            let start = text.find(sql)? + sql.find(statement.as_str())?;
            let start = start + statement.char_indices().nth(position.offset as usize)?.0;
            let word = text[start..].find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(text.len() - start);
            let end = start + word.max(text[start..].chars().next()?.len_utf8());
            let range = start..end;
            Some(Finding { range, message: message.into(), severity: Severity::Error, fixes: Vec::new() })
        })()
        .map(|finding| (text, finding));
        self.check_soon(window, cx);
    }

    /// The name at the cursor, to search for.
    pub fn name_at_cursor(&self, cx: &gpui_kit::App) -> Option<String> {
        let editor = self.editor.read(cx);
        let (range, meaning) = self.completion.meaning(editor.text(), editor.cursor()).0?;
        Some(match meaning {
            Meaning::Object { object, .. } => object.name,
            Meaning::Column { column, .. } => column.name,
            _ => editor.text().slice(range).to_string(),
        })
    }

    /// Asks the last question again, if the user still waits where it was asked.
    fn present_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let provider = self.completion.clone();
        let Some((text, cursor, asked_for)) = provider.waiting.borrow().clone() else { return };
        let editor = self.editor.read(cx);
        if editor.cursor() != cursor || *editor.text() != text || !editor.focus_handle(cx).is_focused(window) {
            return;
        }
        // Through the editor's own request: the answer to the last key can still be under way, and
        // would replace a newer list. A second request cancels it.
        provider.again.set(Some(asked_for));
        self.editor.update(cx, |editor, cx| {
            editor.dismiss_completion_overlay(cx);
            editor.show_completions(window, cx);
        });
        provider.again.take();
    }
}

impl QueryTabState {
    /// Follows the text and the cursor: the fields of a template, and what the guide says.
    pub(in crate::features::query) fn follow_editor(&mut self, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let (text, cursor) = (editor.text().clone(), editor.cursor());
        let selected = editor.selected_range();
        let now = (text.len(), cursor);
        let before = std::mem::replace(&mut self.seen, now);
        let change = now.0 as isize - before.0 as isize;
        let mut select = None;
        if change != 0 {
            let offers = self.completion.offers.borrow();
            let accepted = offers.iter().find(|offer| {
                let start = cursor.checked_sub(offer.text.len());
                change == offer.text.len() as isize - offer.replaces as isize
                    && start
                        .is_some_and(|start| text.is_char_boundary(start) && text.slice(start..cursor) == *offer.text)
            });
            if let Some(offer) = accepted {
                let fields = Fields::new(offer.fields.clone(), cursor - offer.text.len());
                select = Some(fields.current());
                self.fields = Some(fields);
            }
        }
        if select.is_some() {
            self.completion.offers.borrow_mut().clear();
        } else if self.fields.as_mut().is_some_and(|fields| !fields.follow(change, selected.end)) {
            self.fields = None;
        }
        self.guide_after_fields(cx);
        if let Some(range) = select {
            self.select_field(range, cx);
        }
    }

    fn guide_after_fields(&mut self, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let guide = match &self.fields {
            Some(fields) if !fields.is_done() => {
                let (at, of) = fields.progress();
                Guide::Field(at, of)
            }
            _ => self.completion.guide(editor.text(), editor.cursor()),
        };
        if guide != self.guide {
            self.guide = guide;
            cx.notify();
        }
    }

    fn select_field(&mut self, range: std::ops::Range<usize>, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| editor.set_selected_range(range, cx));
    }

    /// Goes to the next field of the template, or the one before. `false` if there is none.
    fn step_field(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let Some(fields) = &mut self.fields else { return false };
        let Some(range) = fields.step(forward) else { return true };
        if fields.is_done() {
            self.fields = None;
        }
        self.guide_after_fields(cx);
        self.select_field(range, cx);
        cx.notify();
        true
    }

    /// Writes a template at the cursor and goes to its first field.
    pub fn insert_template(&mut self, body: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (text, ranges) = super::parse_template(body);
        self.editor.update(cx, |editor, cx| {
            editor.replace(text.clone(), window, cx);
            editor.focus(window, cx);
        });
        self.dirty = true;
        let editor = self.editor.read(cx);
        self.seen = (editor.text().len(), editor.cursor());
        let start = editor.cursor() - text.len();
        self.fields = (!ranges.is_empty()).then(|| Fields::new(ranges, start));
        self.guide_after_fields(cx);
        if let Some(range) = self.fields.as_ref().map(Fields::current) {
            self.select_field(range, cx);
        }
        cx.notify();
    }
}

/// What the keys mean while the list is open, beyond what the editor does with them.
pub fn with_keys<E: InteractiveElement>(element: E, query: &Entity<QueryTabState>) -> E {
    fn touch(query: &Entity<QueryTabState>, cx: &gpui_kit::App) {
        let completion = &query.read(cx).completion;
        completion.waiting.take();
        completion.unasked.set(false);
    }
    let (tab, up, down, escape, delete) = (query.clone(), query.clone(), query.clone(), query.clone(), query.clone());
    let (back, line) = (query.clone(), query.clone());
    element
        .capture_action(move |_: &IndentInline, window, cx| {
            let editor = tab.read(cx).editor.clone();
            if editor.read(cx).completion_menu_state().open {
                let enter = Enter { secondary: false, shift: false };
                editor.update(cx, |editor, cx| editor.route_overlay_action(Box::new(enter), window, cx));
                cx.stop_propagation();
            } else if tab.update(cx, |tab, cx| tab.step_field(true, cx)) {
                cx.stop_propagation();
            }
        })
        .capture_action(move |_: &OutdentInline, _, cx| {
            if back.update(cx, |tab, cx| tab.step_field(false, cx)) {
                cx.stop_propagation();
            }
        })
        .capture_action(move |enter: &Enter, _, cx| {
            // A list that nobody asked for does not take a new line away from the user.
            let tab = line.read(cx);
            if !enter.secondary && tab.completion.unasked.take() {
                tab.editor.clone().update(cx, |editor, cx| editor.dismiss_completion_overlay(cx));
            }
        })
        .capture_action(move |_: &MoveUp, _, cx| touch(&up, cx))
        .capture_action(move |_: &MoveDown, _, cx| touch(&down, cx))
        .capture_action(move |_: &Escape, _, cx| {
            touch(&escape, cx);
            escape.update(cx, |tab, cx| {
                if !tab.editor.read(cx).completion_menu_state().open && tab.fields.take().is_some() {
                    tab.guide_after_fields(cx);
                }
            });
        })
        .capture_action(move |_: &Backspace, _, cx| {
            let tab = delete.read(cx);
            tab.completion.deleting.set(tab.editor.read(cx).completion_menu_state().open);
        })
}
