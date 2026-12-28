//! Reads what the suggestions need, without holding up the typing.

use gpui_kit::component::input::{Backspace, Enter, Escape, IndentInline, MoveDown, MoveUp};
use gpui_kit::{Context, Entity, Focusable as _, InteractiveElement, WeakEntity, Window};
use tokio_util::sync::CancellationToken;

use super::Need;
use crate::app::{AppServices, list_completion_columns, list_completion_names, list_places};
use crate::features::query::QueryTabState;
use crate::tasks::DbRuntime;

enum Found {
    Schemas(Vec<String>, String),
    Objects(Vec<(String, String)>),
    Columns(Vec<(String, String)>),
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
        let Some(connection) = self.connection_id.clone() else { return };
        if !self.completion_catalog.borrow_mut().asked.insert(need.clone()) {
            return;
        }
        let (epoch, wanted, db_type, database) =
            (self.completion_epoch, need.clone(), self.db_type, self.database.clone());
        let schema = self.schema.clone();
        let reading = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| async move {
            Ok::<_, String>(match need {
                Need::Schemas => {
                    let places = list_places(&state, &connection, db_type, &database, &schema).await?;
                    Found::Schemas(places.schemas, places.schema)
                }
                Need::Objects { schema } => {
                    Found::Objects(list_completion_names(state, connection, db_type, database, schema).await?)
                }
                Need::Columns { schema, table } => {
                    Found::Columns(list_completion_columns(state, connection, db_type, database, schema, table).await?)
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
            (_, Ok(Found::Schemas(schemas, home))) => {
                let mut catalog = self.completion_catalog.borrow_mut();
                (catalog.known, catalog.schemas, catalog.home) = (true, schemas, home.clone());
                next = Some(Need::Objects { schema: home });
            }
            (Need::Objects { schema }, Ok(Found::Objects(objects))) => {
                self.completion_catalog.borrow_mut().objects.insert(schema, objects);
            }
            (Need::Columns { schema, table }, Ok(Found::Columns(columns))) => {
                self.completion_catalog.borrow_mut().columns.insert((schema, table), columns);
            }
            (need, Err(error)) => {
                let what = match need {
                    Need::Schemas => "the schemas".to_string(),
                    Need::Objects { schema } => format!("the names in {schema}"),
                    Need::Columns { table, .. } => format!("the columns of {table}"),
                };
                self.log_warning(format!("Suggestions lack {what}: {error}"), cx);
            }
            _ => {}
        }
        if let Some(need) = next {
            self.read_for_completion(need, window, cx);
        }
        self.present_completion(window, cx);
        // The builder's list of tables shows which are views.
        cx.notify();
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

/// What the keys mean while the list is open, beyond what the editor does with them.
pub fn with_keys<E: InteractiveElement>(element: E, query: &Entity<QueryTabState>) -> E {
    fn touch(query: &Entity<QueryTabState>, cx: &gpui_kit::App) {
        query.read(cx).completion.waiting.take();
    }
    let (tab, up, down, escape, delete) = (query.clone(), query.clone(), query.clone(), query.clone(), query.clone());
    element
        .capture_action(move |_: &IndentInline, window, cx| {
            let editor = tab.read(cx).editor.clone();
            if editor.read(cx).completion_menu_state().open {
                let enter = Enter { secondary: false, shift: false };
                editor.update(cx, |editor, cx| editor.route_overlay_action(Box::new(enter), window, cx));
                cx.stop_propagation();
            }
        })
        .capture_action(move |_: &MoveUp, _, cx| touch(&up, cx))
        .capture_action(move |_: &MoveDown, _, cx| touch(&down, cx))
        .capture_action(move |_: &Escape, _, cx| touch(&escape, cx))
        .capture_action(move |_: &Backspace, _, cx| {
            let tab = delete.read(cx);
            tab.completion.deleting.set(tab.editor.read(cx).completion_menu_state().open);
        })
}
