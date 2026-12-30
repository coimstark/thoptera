//! Queries that are kept under a name: saved, opened, renamed and deleted.

use dbx_core::saved_sql::SavedSqlFile;
use gpui_kit::{App, Context, Entity, Window};
use prism_ui::prelude::*;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::app::{AppServices, clear_query_history, delete_saved_sql, load_saved_sql, save_saved_sql};
use crate::components::{DialogField, confirm_destructive_sql, field_dialog, toast};
use crate::features::explorer::ExplorerQueryEntry;
use crate::features::objects::{ObjectDetailItem, ObjectKey};
use crate::features::query::QueryTabState;
use crate::tasks::DbRuntime;

use super::{DocumentTab, ThopteraWorkspace, WorkspaceSurface, in_own_window, succeeded};

/// The name without the spaces around it, unless another query of the connection has it.
fn free_name(name: &str, taken: &[String]) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a name.".into());
    }
    if taken.iter().any(|other| other.eq_ignore_ascii_case(name)) {
        return Err(format!("There is already a query named {name}."));
    }
    Ok(name.to_string())
}

/// The first "Query 1.sql", "Query 2.sql", … that is not in `taken`.
fn first_free_title(taken: &[String]) -> String {
    (1..).map(|n| format!("Query {n}.sql")).find(|title| !taken.contains(title)).unwrap_or_default()
}

impl ThopteraWorkspace {
    fn query_tabs(&self) -> impl Iterator<Item = (usize, &Entity<QueryTabState>)> {
        self.tabs.iter().enumerate().filter_map(|(ix, tab)| match tab {
            DocumentTab::Query(query) => Some((ix, query)),
            _ => None,
        })
    }

    /// A title that neither an open query nor a saved one of the connection has.
    pub(super) fn new_query_title(&self, conn_id: &str, cx: &App) -> String {
        let open = self.query_tabs().map(|(_, query)| query.read(cx).title.clone());
        let saved = self.explorers_by_conn.get(conn_id).into_iter().flat_map(|exp| &exp.read(cx).saved_queries);
        first_free_title(&open.chain(saved.map(|query| query.title.clone())).collect::<Vec<_>>())
    }

    /// The saved query an entry of the Objects list stands for. What was run before is listed there too.
    pub(super) fn saved_query(&self, item: &ObjectDetailItem, cx: &App) -> Option<ExplorerQueryEntry> {
        let conn = self.active_document_connection_id(cx)?;
        let saved = &self.explorers_by_conn.get(&conn)?.read(cx).saved_queries;
        saved.iter().find(|query| query.title == item.name && query.sql == item.detail_sql_or_meta).cloned()
    }

    /// Opens a saved query under its name, or goes to the tab that has it.
    pub(super) fn open_saved_query(&mut self, saved: ExplorerQueryEntry, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.query_tabs().find(|(_, query)| query.read(cx).saved_id.as_ref() == Some(&saved.id));
        if let Some((ix, _)) = open {
            self.active_tab = ix;
            self.active_surface = WorkspaceSurface::Workspace;
            self.objects_tab_active = false;
            self.focus_document(window, cx);
            cx.notify();
            return;
        }
        if let Some(query) = self.open_new_query_tab(Some(saved.sql), window, cx) {
            let parameters = self.query_parameters.get(&saved.id).cloned();
            query.update(cx, |query, cx| {
                if let Some(kept) = parameters {
                    query.parameters.update(cx, |form, cx| form.restore(kept, window, cx));
                }
                query.title = saved.title;
                query.saved_id = Some(saved.id);
            });
        }
    }

    /// Saves the text of a query. The first time it asks for a name.
    pub(super) fn save_query(&self, query: Entity<QueryTabState>, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let fut = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| load_saved_sql(state));
        cx.spawn_in(window, async move |this, cx| {
            let Some(library) = succeeded(fut.await, "The query was not saved", cx) else { return };
            let _ = in_own_window(&this, cx, |ws, window, cx| {
                let open = gpui_kit::component::WindowExt::has_active_dialog(window, cx);
                let tab = query.read(cx);
                let conn_id = tab.connection_id.clone().unwrap_or_default();
                if let Some(file) = library.files.iter().find(|file| Some(&file.id) == tab.saved_id.as_ref()) {
                    ws.write_query(query, file.clone(), window, cx);
                    return;
                }
                if open {
                    return;
                }
                let now = chrono::Utc::now().to_rfc3339();
                let new = SavedSqlFile {
                    is_default_query: false,
                    id: Uuid::new_v4().to_string(),
                    connection_id: conn_id.clone(),
                    folder_id: None,
                    name: tab.title.clone(),
                    database: String::new(),
                    catalog: None,
                    schema: None,
                    sql: String::new(),
                    sql_loaded: true,
                    order_index: 0,
                    open_count: 1,
                    opened_at: Some(now.clone()),
                    created_at: now.clone(),
                    updated_at: now,
                };
                let taken: Vec<String> =
                    library.files.into_iter().filter(|f| f.connection_id == conn_id).map(|f| f.name).collect();
                let field = DialogField::new("Name", new.name.clone());
                let this = cx.entity().downgrade();
                field_dialog(window, cx, "Save Query", "", vec![field], "Save", move |values, window, cx| {
                    let file = SavedSqlFile { name: free_name(&values[0], &taken)?, ..new.clone() };
                    let _ = this.update(cx, |ws, cx| ws.write_query(query.clone(), file, window, cx));
                    Ok(())
                });
            });
        })
        .detach();
    }

    /// Writes what the tab holds now into `file`.
    fn write_query(
        &self,
        query: Entity<QueryTabState>,
        file: SavedSqlFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let tab = query.read(cx);
        let file = SavedSqlFile {
            database: tab.database.clone(),
            schema: (!tab.schema.is_empty()).then(|| tab.schema.clone()),
            sql: tab.editor.read(cx).value().to_string(),
            sql_loaded: true,
            updated_at: chrono::Utc::now().to_rfc3339(),
            ..file
        };
        let written = file.clone();
        let fut = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| save_saved_sql(state, file));
        cx.spawn_in(window, async move |this, cx| {
            if succeeded(fut.await, "The query was not saved", cx).is_some() {
                let _ = in_own_window(&this, cx, |ws, window, cx| {
                    toast(window, cx, Status::Success, format!("Saved {}", written.name), None);
                    ws.refresh_explorer_library(&written.connection_id, window, cx);
                    query.update(cx, |query, cx| {
                        query.title = written.name;
                        query.saved_id = Some(written.id);
                        query.kept_sql = written.sql;
                        cx.notify();
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn rename_saved_query(&self, saved: ExplorerQueryEntry, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conn_id) = self.active_document_connection_id(cx) else { return };
        let Some(explorer) = self.explorers_by_conn.get(&conn_id) else { return };
        let others = explorer.read(cx).saved_queries.iter().filter(|other| other.id != saved.id);
        let taken: Vec<String> = others.map(|other| other.title.clone()).collect();
        let field = DialogField::new("Name", saved.title.clone());
        let this = cx.entity().downgrade();
        field_dialog(window, cx, "Rename", "", vec![field], "Rename", move |values, window, cx| {
            let name = free_name(&values[0], &taken)?;
            let state = cx.global::<AppServices>().app_state()?;
            let (id, conn_id, this) = (saved.id.clone(), conn_id.clone(), this.clone());
            let (renamed, file_id) = (name.clone(), id.clone());
            let fut = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| async move {
                let library = load_saved_sql(state.clone()).await?;
                let file = library.files.into_iter().find(|file| file.id == file_id);
                let file = file.ok_or("The query was deleted meanwhile.")?;
                save_saved_sql(state, SavedSqlFile { name, ..file }).await
            });
            window
                .spawn(cx, async move |cx| {
                    if succeeded(fut.await, "The query was not renamed", cx).is_some() {
                        let _ = cx.update(|window, cx| {
                            this.update(cx, |ws, cx| {
                                ws.selected_objects = ws
                                    .selected_objects
                                    .iter()
                                    .map(|key| ObjectKey { name: renamed.clone(), ..key.clone() })
                                    .collect();
                                for (_, query) in ws.query_tabs() {
                                    query.update(cx, |query, _| {
                                        if query.saved_id.as_ref() == Some(&id) {
                                            query.title = renamed.clone();
                                        }
                                    });
                                }
                                ws.refresh_explorer_library(&conn_id, window, cx);
                                cx.notify();
                            })
                        });
                    }
                })
                .detach();
            Ok(())
        });
    }

    pub(super) fn delete_saved_queries(
        &self,
        saved: Vec<ExplorerQueryEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(conn_id) = self.active_document_connection_id(cx) else { return };
        let title = match saved.as_slice() {
            [one] => format!("Delete {}", one.title),
            many => format!("Delete {} queries", many.len()),
        };
        let names = saved.iter().map(|query| query.title.as_str()).collect::<Vec<_>>().join("\n");
        let ids: Vec<String> = saved.into_iter().map(|query| query.id).collect();
        let this = cx.entity().downgrade();
        let message = format!("{names}\n\nThis cannot be undone.");
        confirm_destructive_sql(window, cx, title, message, "Delete", move |window, cx| {
            let Ok(state) = cx.global::<AppServices>().app_state() else { return };
            let (deleted, conn_id, this) = (ids.clone(), conn_id.clone(), this.clone());
            let ids = ids.clone();
            let fut = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| async move {
                for id in ids {
                    delete_saved_sql(state.clone(), id).await?;
                }
                Ok::<_, String>(())
            });
            window
                .spawn(cx, async move |cx| {
                    let done = succeeded(fut.await, "The query was not deleted", cx).is_some();
                    let _ = cx.update(|window, cx| {
                        this.update(cx, |ws, cx| {
                            // The text of an open one is now kept nowhere else.
                            for (_, query) in ws.query_tabs().filter(|_| done) {
                                query.update(cx, |query, _| {
                                    if query.saved_id.as_ref().is_some_and(|id| deleted.contains(id)) {
                                        query.saved_id = None;
                                        query.kept_sql.clear();
                                    }
                                });
                            }
                            // Also after a failure: some of several may be gone.
                            ws.refresh_explorer_library(&conn_id, window, cx);
                        })
                    });
                })
                .detach();
        });
    }

    /// Asks, and then forgets the statements that were run in the editor.
    pub(super) fn clear_history(&self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let message = "The statements that were run on every connection are forgotten. This cannot be undone.";
        confirm_destructive_sql(window, cx, "Clear History", message, "Clear", move |window, cx| {
            let Ok(state) = cx.global::<AppServices>().app_state() else { return };
            let fut = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| clear_query_history(state));
            let this = this.clone();
            window
                .spawn(cx, async move |cx| {
                    if succeeded(fut.await, "The history was not cleared", cx).is_some() {
                        let _ = cx.update(|window, cx| {
                            this.update(cx, |ws, cx| {
                                for conn_id in ws.explorers_by_conn.keys() {
                                    ws.refresh_explorer_library(conn_id, window, cx);
                                }
                            })
                        });
                    }
                })
                .detach();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_and_names_are_not_used_twice() {
        let open = ["Query 2.sql", "Query 1.sql", "Query 4.sql"].map(String::from);
        assert_eq!(first_free_title(&open), "Query 3.sql");
        assert_eq!(first_free_title(&[]), "Query 1.sql");
        assert_eq!(free_name("  Fleet ", &open).as_deref(), Ok("Fleet"));
        assert!(free_name("query 1.SQL", &open).is_err());
        assert!(free_name("  ", &open).is_err());
    }
}
