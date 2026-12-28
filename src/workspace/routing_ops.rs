use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use dbx_core::db::{QueryResult, TableInfo};
use dbx_core::query::ExecuteMultiResult;
use dbx_core::scheduled_backup::BackupSchedule;
use dbx_types::models::connection::{ConnectionConfig, DatabaseType};
use gpui_kit::{App, Context, Entity, PathPromptOptions, WeakEntity, Window, prelude::*};
use prism_ui::prelude::*;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::app::{
    Account, AccountChange, AdminTab, AppServices, Cell, ImportPlan, SessionAction, account_sql, accounts_have_hosts,
    backup_sqlite_connection, backups_blocked, collect_driver_runtimes, column_privileges_sql, column_table,
    delete_backup_schedule, execute_multi_sql, export_table_csv, failed_statement, full_backup_config, granted_cells,
    grants_sql, import_sql_file, is_access_refused, limited_column_privileges_sql, limited_grants_sql,
    limited_list_sql, list_column_privileges_sql, list_sql, list_tables, load_backup_snapshot, load_transfer_columns,
    local_time_zone, login_needs_grant, plan_import, read_column_privileges, restore_sqlite_connection, run_backup_now,
    run_database_transfer, run_import, save_backup_schedule, session_result, session_sql, stop_runtime,
};
use crate::components::toast;
use crate::components::{DialogField, ToolbarCategory, confirm_destructive_sql, field_dialog};
use crate::features::administration::{
    AccountCommand, AdministrationCallbacks, AdministrationState, ColumnGrants, render_administration_view,
};
use crate::features::backup::{BackupCallbacks, BackupWorkbenchState, render_backup_view};
use crate::features::explorer::{DraggedTables, DropPlace, ExplorerFamily};
use crate::features::monitoring::{MonitoringCallbacks, MonitoringState, render_monitoring_view};
use crate::features::objects::ObjectDetailItem;
use crate::features::transfer::{TransferCallbacks, TransferWorkbenchState, render_transfer_view};
use crate::persistence::Snippet;
use crate::platform::background_backup;
use crate::tasks::{DbRuntime, TaskKind, TaskStatus};

use super::{DocumentTab, ThopteraWorkspace, WorkspaceSurface, succeeded};

impl ThopteraWorkspace {
    /// Keeps the selected part of the current query, or all of it, under a name.
    pub(super) fn add_snippet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(DocumentTab::Query(query)) = self.tabs.get(self.active_tab) else { return };
        let editor = query.read(cx).editor.read(cx);
        let selected = editor.selected_text().to_string();
        let sql = if selected.trim().is_empty() { editor.value().to_string() } else { selected };
        if sql.trim().is_empty() {
            toast(window, cx, Status::Info, "Nothing to save", Some("Write or select some SQL first.".into()));
            return;
        }
        let this = cx.entity().downgrade();
        let message = sql.chars().take(400).collect::<String>();
        let field = DialogField::new("Name", String::new());
        field_dialog(window, cx, "Save Snippet", message, vec![field], "Save", move |values, _, cx| {
            let name = values[0].trim().to_string();
            if name.is_empty() {
                return Err("Enter a name.".into());
            }
            let sql = sql.clone();
            this.update(cx, |ws, cx| {
                if ws.snippets.iter().any(|s| s.name.eq_ignore_ascii_case(&name)) {
                    return Err(format!("There is already a snippet named {name}."));
                }
                ws.snippets.push(Snippet { name, sql });
                cx.notify();
                Ok(())
            })
            .unwrap_or_else(|_| Err("The workspace was closed.".into()))
        });
    }

    /// Asks for a name and copies a table inside its schema.
    pub(super) fn duplicate_table(
        &mut self,
        item: ObjectDetailItem,
        database: String,
        with_data: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg) = self.writable_connection(window, cx) else { return };
        let message = format!(
            "Connection: {}\n\n{}",
            cfg.name,
            if crate::features::objects::copies_indexes(cfg.db_type) {
                "Foreign keys and triggers are not copied."
            } else {
                "Only the columns are copied. Indexes, defaults, foreign keys and triggers are not."
            }
        );
        let this = cx.entity().downgrade();
        let field = DialogField::new("Name", format!("{}_copy", item.name));
        field_dialog(window, cx, "Duplicate Table", message, vec![field], "Duplicate", move |values, window, cx| {
            let target = values[0].trim().to_string();
            if target.is_empty() || target == item.name {
                return Err("Enter a new name.".into());
            }
            let state = cx.global::<AppServices>().app_state()?;
            let schema = crate::features::objects::object_schema(cfg.db_type, &item);
            let (cid, db, source) = (cfg.id.clone(), database.clone(), item.name.clone());
            let copy =
                crate::app::duplicate_table(state, cfg.clone(), db.clone(), schema, source, target.clone(), with_data);
            let task = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| copy);
            let this = this.clone();
            window
                .spawn(cx, async move |cx| {
                    let copied = succeeded(task.await, "The table was not duplicated", cx).is_some();
                    let _ = cx.update(|window, cx| {
                        if copied {
                            toast(window, cx, Status::Success, format!("Created {target}"), None);
                        }
                        // Also after a failure: the new table may exist without its rows.
                        let _ = this.update(cx, |ws, cx| ws.fetch_schemas_for_connection(cid, db, window, cx));
                    });
                })
                .detach();
            Ok(())
        });
    }

    /// Opens an object of the current category in the tab made for it.
    pub fn open_object(&mut self, it: ObjectDetailItem, database: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.object_category {
            ToolbarCategory::Query => match self.saved_query(&it, cx) {
                Some(saved) => self.open_saved_query(saved, window, cx),
                None => drop(self.open_new_query_tab(Some(it.detail_sql_or_meta), window, cx)),
            },
            ToolbarCategory::Backup => self.open_backup_tab(window, cx),
            ToolbarCategory::User => self.open_admin_tab(AdminTab::Users, window, cx),
            ToolbarCategory::Function => {
                let sql = if it.detail_sql_or_meta.is_empty() {
                    format!("-- Function: {}", it.name)
                } else {
                    it.detail_sql_or_meta
                };
                self.open_new_query_tab(Some(sql), window, cx);
            }
            _ => {
                let family = self
                    .active_document_connection(cx)
                    .map(|c| ExplorerFamily::for_db_type(c.db_type))
                    .unwrap_or(ExplorerFamily::Relational);
                if family == ExplorerFamily::Relational {
                    self.open_table_tab(database.to_string(), it.schema, it.name, window, cx);
                } else if let Some(cfg) = self.active_document_connection(cx).cloned() {
                    self.open_default_tab_for_connection(&cfg, database, window, cx);
                }
            }
        }
    }

    pub fn active_is_connected(&self, cx: &App) -> bool {
        self.active_document_connection_id(cx).is_some_and(|id| self.connected_ids.contains(&id))
    }

    /// Accounts or backups of the active connection, in the tab that already shows them if there is one.
    pub fn show_tool_tab(&mut self, category: ToolbarCategory, window: &mut Window, cx: &mut Context<Self>) {
        let connection = self.active_document_connection_id(cx);
        let database = self.active_document_database(cx).unwrap_or_default();
        let users = category == ToolbarCategory::User;
        let open = self.tabs.iter().position(|tab| match tab {
            DocumentTab::Administration(adm) => users && Some(&adm.read(cx).connection_id) == connection.as_ref(),
            DocumentTab::Backup(backup) => {
                let backup = backup.read(cx);
                !users && backup.connection_id == connection && backup.database == database
            }
            _ => false,
        });
        let Some(open) = open else {
            return if users {
                self.open_admin_tab(AdminTab::Users, window, cx);
            } else {
                self.open_backup_tab(window, cx);
            };
        };
        self.active_tab = open;
        self.objects_tab_active = false;
        if let DocumentTab::Administration(adm) = self.tabs[open].clone()
            && adm.read(cx).active_tab != AdminTab::Users
        {
            self.load_admin_tab(&adm, AdminTab::Users, window, cx);
        }
        cx.notify();
    }

    pub fn open_admin_tab(&mut self, tab: AdminTab, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cfg) = self.active_document_connection(cx).cloned() else {
            return;
        };
        let db = self.active_document_database(cx).unwrap_or_else(|| "main".into());
        let adm = cx.new(|_| AdministrationState::new(cfg.id.clone(), cfg.db_type, db, cfg.read_only));
        self.load_admin_tab(&adm, tab, window, cx);
        self.tabs.push(DocumentTab::Administration(adm));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        cx.notify();
    }

    /// Lists sessions, accounts or settings, in the way the engine offers it.
    pub fn load_admin_tab(
        &self,
        adm: &Entity<AdministrationState>,
        tab: AdminTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sql = list_sql(adm.read(cx).db_type, tab);
        adm.update(cx, |s, cx| {
            s.active_tab = tab;
            s.grants_of = None;
            s.columns = None;
            s.table_state = None;
            s.selected_row = None;
            cx.notify();
        });
        let limited = limited_list_sql(adm.read(cx).db_type, tab).map(str::to_string);
        match sql {
            Some(sql) => self.show_admin_query(adm, sql.to_string(), limited, window, cx),
            None => adm.update(cx, |s, cx| s.fail("Thoptera has no such view for this database yet.".into(), cx)),
        }
    }

    /// `limited` is asked if the server refuses `sql`, and marked as incomplete.
    fn show_admin_query(
        &self,
        adm: &Entity<AdministrationState>,
        sql: String,
        limited: Option<String>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let (cid, db) = adm.update(cx, |s, cx| {
            s.loading = true;
            cx.notify();
            (s.connection_id.clone(), s.database.clone())
        });
        let fut = cx.global::<DbRuntime>().run(CancellationToken::new(), move |cancel| async move {
            let ask = |sql| execute_multi_sql(state.clone(), cid.clone(), db.clone(), None, sql, None, cancel.clone());
            match (ask(sql).await.and_then(single_result), limited) {
                (Err(error), Some(sql)) if is_access_refused(&error) => {
                    Ok((ask(sql).await.and_then(single_result)?, true))
                }
                (result, _) => Ok((result?, false)),
            }
        });
        let adm = adm.clone();
        window
            .spawn(cx, async move |cx| {
                let res = fut.await;
                let _ = cx.update(|window, cx| {
                    adm.update(cx, |s, cx| match res {
                        Ok((result, limited)) => s.set_result(result, limited, window, cx),
                        Err(error) => s.fail(error, cx),
                    });
                });
            })
            .detach();
    }

    /// Runs an administrative statement and reloads the tab. `secret` never reaches the
    /// screen: servers may quote the statement in their error message.
    fn run_admin_statement(
        this: WeakEntity<Self>,
        adm: Entity<AdministrationState>,
        sql: String,
        secret: Option<String>,
        done: String,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let (cid, db, tab) = {
            let s = adm.read(cx);
            (s.connection_id.clone(), s.database.clone(), s.active_tab)
        };
        let fut = cx
            .global::<DbRuntime>()
            .run(CancellationToken::new(), move |cancel| execute_multi_sql(state, cid, db, None, sql, None, cancel));
        window
            .spawn(cx, async move |cx| {
                let res = fut.await.and_then(single_result).and_then(|result| session_result(&result.rows));
                let _ = cx.update(|window, cx| match res {
                    Ok(()) => {
                        toast(window, cx, Status::Success, done, None);
                        let _ = this.update(cx, |ws, cx| ws.load_admin_tab(&adm, tab, window, cx));
                    }
                    Err(error) => {
                        let error = match &secret {
                            Some(secret) => error.replace(secret.as_str(), "••••"),
                            None => error,
                        };
                        toast(window, cx, Status::Danger, "The server refused the change", Some(error.into()));
                    }
                });
            })
            .detach();
    }

    /// Shows the privileges of `account` on the columns of a table. After a change, `expected` is what
    /// should have come of it.
    fn show_column_privileges(
        adm: Entity<AdministrationState>,
        account: Account,
        table: (String, String),
        expected: Option<BTreeSet<Cell>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let (cid, db, db_type) = adm.update(cx, |s, cx| {
            s.loading = true;
            cx.notify();
            (s.connection_id.clone(), s.database.clone(), s.db_type)
        });
        let Some(sql) = list_column_privileges_sql(db_type, &account, &table.0, &table.1) else { return };
        let limited = limited_column_privileges_sql(db_type, &account, &table.0, &table.1);
        let fut = cx.global::<DbRuntime>().run(CancellationToken::new(), move |cancel| async move {
            let ask = |sql| {
                let limit = Some(100_000);
                execute_multi_sql(state.clone(), cid.clone(), db.clone(), None, sql, limit, cancel.clone())
            };
            let (result, limited) = match (ask(sql).await.and_then(single_result), limited) {
                (Err(error), Some(sql)) if is_access_refused(&error) => (ask(sql).await.and_then(single_result), true),
                (result, _) => (result, false),
            };
            Ok::<_, String>((read_column_privileges(&result?.rows)?, limited))
        });
        window
            .spawn(cx, async move |cx| {
                let res = fut.await;
                let _ = cx.update(|_, cx| {
                    adm.update(cx, |s, cx| match res {
                        Ok((rows, limited)) => {
                            let now = granted_cells(&rows);
                            let missed = expected.and_then(|wanted| {
                                let cells = now.symmetric_difference(&wanted);
                                let cells: Vec<_> = cells.map(|(column, name)| format!("{name} on {column}")).collect();
                                (!cells.is_empty()).then(|| {
                                    format!(
                                        "Not everything is as you wanted it: {}. Only the account that granted a \
                                         privilege can take it back.",
                                        cells.join(", ")
                                    )
                                })
                            });
                            (s.loading, s.limited, s.error) = (false, limited, missed);
                            s.columns = Some(ColumnGrants::new(account, table, rows));
                            cx.notify();
                        }
                        Err(error) => s.fail(error, cx),
                    });
                });
            })
            .detach();
    }

    fn apply_column_privileges(adm: Entity<AdministrationState>, window: &mut Window, cx: &mut App) {
        let st = adm.read(cx);
        let Some(columns) = &st.columns else { return };
        let (account, wanted) = (columns.account.clone(), columns.wanted.clone());
        let table = (columns.schema.clone(), columns.table.clone());
        let statements = column_privileges_sql(
            st.db_type,
            &account,
            (&table.0, &table.1),
            &columns.rows,
            &wanted,
            columns.grant_option,
            st.limited,
        );
        let statements = match statements {
            Ok(statements) => statements,
            Err(error) => return adm.update(cx, |s, cx| s.fail(error, cx)),
        };
        let summary = format!("{};", statements.join(";\n"));
        confirm_destructive_sql(window, cx, "Change Column Privileges", summary, "Apply", move |window, cx| {
            let Ok(state) = cx.global::<AppServices>().app_state() else { return };
            let (cid, db) = adm.update(cx, |s, cx| {
                s.loading = true;
                cx.notify();
                (s.connection_id.clone(), s.database.clone())
            });
            let statements = statements.clone();
            let fut = cx.global::<DbRuntime>().run(CancellationToken::new(), move |cancel| async move {
                let count = statements.len();
                for (ix, sql) in statements.into_iter().enumerate() {
                    let ran =
                        execute_multi_sql(state.clone(), cid.clone(), db.clone(), None, sql, None, cancel.clone());
                    if let Err(error) = ran.await.and_then(single_result) {
                        let before =
                            if ix > 0 { format!("The first {ix} of {count} were run. ") } else { String::new() };
                        return Err(format!("{before}{error}"));
                    }
                }
                Ok(())
            });
            let (adm, account, table, wanted) = (adm.clone(), account.clone(), table.clone(), wanted.clone());
            window
                .spawn(cx, async move |cx| {
                    let res = fut.await;
                    let _ = cx.update(|window, cx| {
                        let expected = match res {
                            Ok(()) => {
                                toast(window, cx, Status::Success, "Changed the column privileges", None);
                                Some(wanted)
                            }
                            Err(error) => {
                                toast(window, cx, Status::Danger, "The server refused the change", Some(error.into()));
                                None
                            }
                        };
                        // Whatever happened: what is shown is what the server has.
                        Self::show_column_privileges(adm, account, table, expected, window, cx);
                    });
                })
                .detach();
        });
    }

    fn run_session_action(
        this: WeakEntity<Self>,
        adm: Entity<AdministrationState>,
        action: SessionAction,
        window: &mut Window,
        cx: &mut App,
    ) {
        let st = adm.read(cx);
        let Some(row) = st.selected_row.clone() else { return };
        let Some(sql) = session_sql(st.db_type, action, &row) else { return };
        let id = row.first().map(|id| id.to_string().trim_matches('"').to_string()).unwrap_or_default();
        match action {
            SessionAction::CancelQuery => {
                Self::run_admin_statement(
                    this,
                    adm,
                    sql,
                    None,
                    format!("Asked session {id} to stop its query"),
                    window,
                    cx,
                );
            }
            SessionAction::Terminate => {
                let summary = format!("Disconnect session {id}? The server rolls back its open transaction.");
                confirm_destructive_sql(window, cx, "End Session", summary, "End Session", move |window, cx| {
                    let done = format!("Asked the server to end session {id}");
                    Self::run_admin_statement(this.clone(), adm.clone(), sql.clone(), None, done, window, cx);
                });
            }
        }
    }

    fn run_account_command(
        this: WeakEntity<Self>,
        adm: Entity<AdministrationState>,
        command: AccountCommand,
        window: &mut Window,
        cx: &mut App,
    ) {
        let st = adm.read(cx);
        let db_type = st.db_type;
        let has_host = accounts_have_hosts(db_type);
        let oracle = db_type == DatabaseType::Oracle;
        let scope = match db_type {
            DatabaseType::Oracle => String::new(),
            _ if has_host => st.database.clone(),
            _ => "public".to_string(),
        };
        let account = st.selected_account();
        let target = adm.clone();
        // Builds the statement first, so that a mistake keeps the dialog open.
        let apply = move |account: &Account, change: AccountChange, done: String, window: &mut Window, cx: &mut App| {
            let sql = account_sql(db_type, account, &change)?;
            let secret = match change {
                AccountChange::Create { password } | AccountChange::SetPassword { password } => Some(password),
                _ => None,
            };
            Self::run_admin_statement(this.clone(), adm.clone(), sql, secret, done, window, cx);
            Ok::<_, String>(())
        };
        if command == AccountCommand::New {
            let mut fields = vec![DialogField::new("Name", ""), DialogField::new("Password", "").masked()];
            if has_host {
                fields.push(DialogField::new("Host", "%"));
            }
            let message = if login_needs_grant(db_type) {
                "The new account cannot log in until you grant it CREATE SESSION."
            } else {
                "The new account can log in, and has no privileges until you grant them."
            };
            field_dialog(window, cx, "New User", message, fields, "Create", move |values, window, cx| {
                let value = |ix: usize| values.get(ix).cloned().unwrap_or_default();
                let account = Account { name: value(0).trim().to_string(), host: value(2), is_role: false };
                let done = format!("Created {}", account.label());
                apply(&account, AccountChange::Create { password: value(1) }, done, window, cx)
            });
            return;
        }
        if command == AccountCommand::NewRole {
            let message = "Accounts that are added to the role get its privileges. It cannot log in itself.";
            let fields = vec![DialogField::new("Name", "")];
            field_dialog(window, cx, "New Role", message, fields, "Create", move |values, window, cx| {
                let name = values.into_iter().next().unwrap_or_default().trim().to_string();
                let role = Account { name, is_role: true, ..Account::default() };
                let done = format!("Created {}", role.label());
                apply(&role, AccountChange::CreateRole, done, window, cx)
            });
            return;
        }
        let Some(account) = account else { return };
        let label = account.label();
        match command {
            AccountCommand::New | AccountCommand::NewRole | AccountCommand::Grants => {}
            AccountCommand::DefaultRole => {
                let message = format!(
                    "The role becomes active when {label} logs in. MySQL then activates every role that was granted."
                );
                let fields = vec![DialogField::new("Role", "")];
                field_dialog(window, cx, "Default Role", message, fields, "Set", move |values, window, cx| {
                    let role = values.into_iter().next().unwrap_or_default().trim().to_string();
                    let done = format!("Changed the default role of {}", account.label());
                    apply(&account, AccountChange::DefaultRole { role }, done, window, cx)
                });
            }
            AccountCommand::Password => {
                let field = DialogField::new("Password", "").masked();
                let message = format!("Set a new password for {label}.");
                field_dialog(window, cx, "Set Password", message, vec![field], "Set", move |values, window, cx| {
                    let password = values.into_iter().next().unwrap_or_default();
                    let done = format!("Changed the password of {}", account.label());
                    apply(&account, AccountChange::SetPassword { password }, done, window, cx)
                });
            }
            AccountCommand::Drop => {
                let summary = format!("Delete {label} from the server? This cannot be undone.");
                confirm_destructive_sql(window, cx, "Delete User", summary, "Delete", move |window, cx| {
                    let done = format!("Deleted {}", account.label());
                    let _ = apply(&account, AccountChange::Drop, done, window, cx);
                });
            }
            AccountCommand::Join | AccountCommand::Leave => {
                let join = command == AccountCommand::Join;
                let (title, ok) = if join { ("Add to Role", "Add") } else { ("Remove from Role", "Remove") };
                let fields = vec![DialogField::new("Role", "")];
                field_dialog(window, cx, title, format!("Account: {label}"), fields, ok, move |values, window, cx| {
                    let role = values.into_iter().next().unwrap_or_default().trim().to_string();
                    let verb = if join { "is now a member of" } else { "is no longer a member of" };
                    let done = format!("{} {verb} {role}", account.label());
                    let change = if join { AccountChange::Join { role } } else { AccountChange::Leave { role } };
                    apply(&account, change, done, window, cx)
                });
            }
            AccountCommand::Columns => {
                let fields = vec![
                    DialogField::new(if has_host { "Database" } else { "Schema" }, scope),
                    DialogField::new("Table", ""),
                ];
                let message = format!("Account: {label}");
                field_dialog(window, cx, "Column Privileges", message, fields, "Show", move |values, window, cx| {
                    let [schema, table] = <[String; 2]>::try_from(values).unwrap_or_default();
                    let table = column_table(db_type, &schema, &table)?;
                    Self::show_column_privileges(target.clone(), account.clone(), table, None, window, cx);
                    Ok(())
                });
            }
            AccountCommand::Grant | AccountCommand::Revoke => {
                let grant = command == AccountCommand::Grant;
                let (title, ok) = if grant { ("Grant Privileges", "Grant") } else { ("Revoke Privileges", "Revoke") };
                let (names, whole_scope, object, all) = if oracle {
                    ("CREATE SESSION", "Empty for system privileges", "Object", "Table, view, procedure…")
                } else {
                    ("SELECT", "", "Table", "All tables")
                };
                let fields = vec![
                    DialogField::new("Privileges", names).placeholder("SELECT, INSERT, UPDATE"),
                    DialogField::new(if has_host { "Database" } else { "Schema" }, scope).placeholder(whole_scope),
                    DialogField::new(object, "").placeholder(all),
                ];
                field_dialog(window, cx, title, format!("Account: {label}"), fields, ok, move |values, window, cx| {
                    let [privileges, database, table] = <[String; 3]>::try_from(values).unwrap_or_default();
                    let change = if grant {
                        AccountChange::Grant { privileges, database, table }
                    } else {
                        AccountChange::Revoke { privileges, database, table }
                    };
                    let verb = if grant { "Granted privileges to" } else { "Revoked privileges from" };
                    apply(&account, change, format!("{verb} {}", account.label()), window, cx)
                });
            }
        }
    }

    pub fn render_admin_tab(
        &self,
        adm: &Entity<AdministrationState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let this = cx.entity().downgrade();
        let cb = AdministrationCallbacks {
            on_load_tab: Rc::new({
                let (this, adm) = (this.clone(), adm.clone());
                move |tab, window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.load_admin_tab(&adm, tab, window, cx));
                }
            }),
            on_session: Rc::new({
                let (this, adm) = (this.clone(), adm.clone());
                move |action, window, cx| Self::run_session_action(this.clone(), adm.clone(), action, window, cx)
            }),
            on_apply_columns: Rc::new({
                let adm = adm.clone();
                move |window, cx| Self::apply_column_privileges(adm.clone(), window, cx)
            }),
            on_account: Rc::new({
                let adm = adm.clone();
                move |command, window, cx| {
                    if command != AccountCommand::Grants {
                        return Self::run_account_command(this.clone(), adm.clone(), command, window, cx);
                    }
                    let st = adm.read(cx);
                    let Some(account) = st.selected_account() else { return };
                    let Some(sql) = grants_sql(st.db_type, &account) else { return };
                    let limited = limited_grants_sql(st.db_type, &account);
                    adm.update(cx, |s, _| s.grants_of = Some(account));
                    let _ = this.update(cx, |ws, cx| ws.show_admin_query(&adm, sql, limited, window, cx));
                }
            }),
        };
        render_administration_view(adm, cb, window, cx)
    }

    pub fn open_monitoring_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.tabs.iter().position(|t| matches!(t, DocumentTab::Monitoring(_))) {
            self.active_tab = ix;
            self.active_surface = WorkspaceSurface::Workspace;
            self.objects_tab_active = false;
            if let Some(DocumentTab::Monitoring(m)) = self.tabs.get(ix).cloned() {
                self.refresh_monitoring(&m, window, cx);
            }
            cx.notify();
            return;
        }
        let mon = cx.new(|_| MonitoringState::default());
        self.refresh_monitoring(&mon, window, cx);
        self.tabs.push(DocumentTab::Monitoring(mon));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        cx.notify();
    }

    pub fn refresh_monitoring(&self, mon: &Entity<MonitoringState>, window: &mut Window, cx: &mut Context<Self>) {
        let active_conns = self.connected_ids.len();
        let running = self.tracker.running_count();
        mon.update(cx, |m, cx| {
            m.active_connections = active_conns;
            m.running_tasks = running;
            cx.notify();
        });
        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
        let rt = cx.global::<DbRuntime>();
        let fut =
            rt.run(
                CancellationToken::new(),
                move |_| async move { Ok::<_, String>(collect_driver_runtimes(state).await) },
            );
        let mon_c = mon.clone();
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(summary) = fut.await {
                mon_c.update(cx, |m, cx| {
                    m.summary = summary;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn render_monitoring_tab(
        &self,
        mon: &Entity<MonitoringState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let this = cx.entity().downgrade();
        let mon_r = mon.clone();
        let mon_s = mon.clone();
        let cb = MonitoringCallbacks {
            on_refresh: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.refresh_monitoring(&mon_r, window, cx));
                }
            }),
            on_stop_runtime: Rc::new(move |id, window, cx| {
                let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                let rt = cx.global::<DbRuntime>();
                let fut = rt.run(CancellationToken::new(), move |_| stop_runtime(state, id));
                let this_c = this.clone();
                let mon_u = mon_s.clone();
                window
                    .spawn(cx, async move |cx| {
                        if fut.await.is_ok() {
                            let _ = cx.update(|window, cx| {
                                let _ = this_c.update(cx, |ws, cx| ws.refresh_monitoring(&mon_u, window, cx));
                            });
                        }
                    })
                    .detach();
            }),
        };
        render_monitoring_view(mon, cb, window, cx)
    }

    pub fn open_transfer_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let database = self.active_document_database(cx);
        let active = self.active_document_connection_id(cx);
        let tr = cx.new(|cx| TransferWorkbenchState::new(&self.connections, active.as_deref(), database, window, cx));
        self.show_transfer_tab(tr, cx);
    }

    /// Fills in a transfer for tables dropped on another place. The user starts it.
    pub fn open_transfer_of(
        &mut self,
        dragged: &DraggedTables,
        place: &DropPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tr = cx.new(|cx| {
            let mut tr = TransferWorkbenchState::new(&self.connections, Some(&dragged.connection_id), None, window, cx);
            tr.fill_dropped(dragged, place, window, cx);
            tr
        });
        self.show_transfer_tab(tr, cx);
    }

    fn show_transfer_tab(&mut self, tr: Entity<TransferWorkbenchState>, cx: &mut Context<Self>) {
        self.tabs.push(DocumentTab::Transfer(tr));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        cx.notify();
    }

    pub fn render_transfer_tab(
        &self,
        tr: &Entity<TransferWorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let this = cx.entity().downgrade();
        let tr_t = tr.clone();
        let tr_e = tr.clone();
        let tr_i = tr.clone();
        let tr_s = tr.clone();
        let tr_r = tr.clone();
        let tr_l = tr.clone();
        let tr_m = tr.clone();
        let cb = TransferCallbacks {
            on_start_transfer: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let st = tr_t.read(cx);
                    let (Some(source), Some(target)) = (st.endpoint(false, cx), st.endpoint(true, cx)) else { return };
                    let (tables, replace) = (st.tables(cx), st.replace_existing);
                    let columns = st.column_mapping(cx);
                    let Some(target_cfg) = connection_in(&this, &target.connection_id, cx) else { return };
                    let run = {
                        let (target, tables, tr) = (target.clone(), tables.clone(), tr_t.clone());
                        move |window: &mut Window, cx: &mut App| {
                            let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                            let (source, target, tables) = (source.clone(), target.clone(), tables.clone());
                            let columns = columns.clone();
                            tr.update(cx, |x, cx| {
                                x.running = true;
                                (x.error, x.status_text) = (None, None);
                                cx.notify();
                            });
                            let fut = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| async move {
                                let done =
                                    run_database_transfer(state, source, target, tables, replace, columns).await?;
                                let (rows, tables) = (done.rows_transferred, done.total_tables);
                                let plural = |count: bool| if count { "s" } else { "" };
                                Ok(format!(
                                    "Copied {rows} row{} in {tables} table{}.",
                                    plural(rows != 1),
                                    plural(tables != 1)
                                ))
                            });
                            let tr = tr.clone();
                            window
                                .spawn(cx, async move |cx| {
                                    let res = fut.await;
                                    let _ = cx.update(|_, cx| tr.update(cx, |x, cx| x.report(res, cx)));
                                })
                                .detach();
                        }
                    };
                    if !replace && !target_cfg.is_production {
                        run(window, cx);
                        return;
                    }
                    let place = [&target_cfg.name, &target.database, &target.schema]
                        .into_iter()
                        .filter(|part| !part.is_empty())
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(" / ");
                    let effect = if replace {
                        "Existing rows in these tables will be deleted before the copy, and this cannot be undone"
                    } else {
                        "Rows will be added to these tables on a production connection"
                    };
                    confirm_destructive_sql(
                        window,
                        cx,
                        if replace { "Replace table contents?" } else { "Write to production?" },
                        format!("{effect}.\n\nTarget: {place}\nTables: {}", tables.join(", ")),
                        if replace { "Delete Rows and Copy" } else { "Copy to Production" },
                        run,
                    );
                }
            }),
            on_map_columns: Rc::new(move |window, cx| {
                let st = tr_m.read(cx);
                let Some(source) = st.endpoint(false, cx) else { return };
                let (target, tables) = (st.endpoint(true, cx), st.tables(cx));
                let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                let asked = (Some(source.clone()), target.clone());
                let fut = cx
                    .global::<DbRuntime>()
                    .run(CancellationToken::new(), move |_| load_transfer_columns(state, source, target, tables));
                let tr = tr_m.clone();
                window
                    .spawn(cx, async move |cx| {
                        let res = fut.await;
                        let _ = cx.update(|window, cx| {
                            // The user may have chosen another place in the meantime.
                            if (tr.read(cx).endpoint(false, cx), tr.read(cx).endpoint(true, cx)) != asked {
                                return;
                            }
                            tr.update(cx, |x, cx| match res {
                                Ok(columns) => x.map_columns(columns, window, cx),
                                Err(error) => x.report(Err(error), cx),
                            });
                        });
                    })
                    .detach();
            }),
            on_load_tables: Rc::new(move |window, cx| {
                let Some(source) = tr_l.read(cx).endpoint(false, cx) else { return };
                let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                let asked = Some(source.clone());
                let fut = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| {
                    list_tables(state, source.connection_id, source.database, source.schema)
                });
                let tr = tr_l.clone();
                window
                    .spawn(cx, async move |cx| {
                        let res = fut.await;
                        let _ = cx.update(|_, cx| {
                            if tr.read(cx).endpoint(false, cx) != asked {
                                return;
                            }
                            tr.update(cx, |x, cx| match res {
                                Ok(tables) => {
                                    let is_view = |t: &TableInfo| t.table_type.to_uppercase().contains("VIEW");
                                    let names = tables.into_iter().filter(|t| !is_view(t)).map(|t| t.name).collect();
                                    x.available = Some(names);
                                    cx.notify();
                                }
                                Err(error) => x.report(Err(error), cx),
                            });
                        });
                    })
                    .detach();
            }),
            on_export_csv: Rc::new(move |window, cx| {
                let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                let st = tr_e.read(cx);
                let (Some(source), Some(table)) = (st.endpoint(false, cx), st.tables(cx).into_iter().next()) else {
                    return;
                };
                let rx = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some("Select export destination directory".into()),
                });
                let handle = cx.global::<DbRuntime>().handle();
                let tr = tr_e.clone();
                window
                    .spawn(cx, async move |cx| {
                        let Ok(Ok(Some(paths))) = rx.await else { return };
                        let Some(dir) = paths.into_iter().next() else { return };
                        let file = unused_path(&dir, &table, "csv");
                        let schema = Some(source.schema).filter(|s| !s.is_empty());
                        let task =
                            export_table_csv(state, source.connection_id, source.database, schema, table, file.clone());
                        let res = flatten_task(handle.spawn(task).await)
                            .map(|rows| format!("Exported {rows} rows to {}", file.display()));
                        let _ = cx.update(|_, cx| tr.update(cx, |x, cx| x.report(res, cx)));
                    })
                    .detach();
            }),
            on_import_file: Rc::new(move |window, cx| {
                let st = tr_i.read(cx);
                let (Some(target), Some(table)) = (st.endpoint(true, cx), st.tables(cx).into_iter().next()) else {
                    return;
                };
                let rx = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("Select CSV / JSON / TSV / Excel file to import".into()),
                });
                let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                let handle = cx.global::<DbRuntime>().handle();
                let tr = tr_i.clone();
                window
                    .spawn(cx, async move |cx| {
                        let Ok(Ok(Some(paths))) = rx.await else { return };
                        let Some(path) = paths.into_iter().next() else { return };
                        let plan = flatten_task(handle.spawn(plan_import(state, target, table, path)).await);
                        let _ = cx.update(|window, cx| {
                            tr.update(cx, |x, cx| match plan {
                                Ok(plan) => x.review_import(plan, window, cx),
                                Err(error) => x.report(Err(error), cx),
                            });
                        });
                    })
                    .detach();
            }),
            on_run_import: Rc::new({
                let this = this.clone();
                move |plan: ImportPlan, window, cx| {
                    let Some(cfg) = connection_in(&this, &plan.target.connection_id, cx) else { return };
                    if cfg.read_only {
                        toast(
                            window,
                            cx,
                            Status::Warning,
                            "Nothing was imported",
                            Some("The target is read-only.".into()),
                        );
                        return;
                    }
                    let (table, tr) = (plan.table.clone(), tr_r.clone());
                    let run = move |window: &mut Window, cx: &mut App| {
                        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                        let plan = plan.clone();
                        tr.update(cx, |x, cx| {
                            x.running = true;
                            cx.notify();
                        });
                        let fut = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| async move {
                            run_import(state, plan).await.map(|sum| format!("Imported {} rows.", sum.rows_imported))
                        });
                        let tr = tr.clone();
                        window
                            .spawn(cx, async move |cx| {
                                let res = fut.await;
                                let _ = cx.update(|_, cx| {
                                    tr.update(cx, |x, cx| {
                                        if res.is_ok() {
                                            x.import_review = None;
                                        }
                                        x.report(res, cx);
                                    })
                                });
                            })
                            .detach();
                    };
                    if cfg.is_production {
                        let summary = format!("Rows will be added to {table} on {} (production).", cfg.name);
                        confirm_destructive_sql(window, cx, "Write to production?", summary, "Import", run);
                    } else {
                        run(window, cx);
                    }
                }
            }),
            on_import_sql: Rc::new(move |window, cx| {
                let Some(target) = tr_s.read(cx).endpoint(true, cx) else { return };
                let Some(cfg) = connection_in(&this, &target.connection_id, cx) else { return };
                let tr = tr_s.clone();
                let title = "Execute this SQL file?".to_string();
                let this = this.clone();
                pick_file_for_write(&cfg, "Select .sql file to execute", title, window, cx, move |path, window, cx| {
                    let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                    let target = target.clone();
                    let Ok((task, cancel)) = this.update(cx, |ws, _| {
                        ws.start_backup_task(format!("Execute {}", path.display()), &target.connection_id)
                    }) else {
                        return;
                    };
                    let this = this.clone();
                    let fut = cx.global::<DbRuntime>().run(cancel, move |cancel| async move {
                        let schema = Some(target.schema).filter(|s| !s.is_empty());
                        import_sql_file(state, target.connection_id, target.database, schema, path, cancel).await
                    });
                    let tr = tr.clone();
                    window
                        .spawn(cx, async move |cx| {
                            let res = fut.await;
                            let _ = cx.update(|window, cx| {
                                let shown = res.clone();
                                let _ = this.update(cx, |ws, cx| {
                                    ws.finish_backup_task(&task, "SQL file", shown, window, cx);
                                });
                                tr.update(cx, |x, cx| x.report(res, cx));
                            });
                        })
                        .detach();
                });
            }),
        };
        render_transfer_view(tr, cb, window, cx)
    }

    pub fn open_backup_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let default_dest = cx.global::<AppServices>().data_dir.join("backups").to_string_lossy().to_string();
        let cid = self.active_document_connection_id(cx);
        let cfg = self.active_document_connection(cx).cloned();
        let database = self.active_document_database(cx).unwrap_or_default();
        let bk = cx.new(|cx| {
            let state = BackupWorkbenchState::new(cid, default_dest, window, cx);
            match &cfg {
                Some(cfg) => state.for_database(cfg, database),
                None => state,
            }
        });
        self.refresh_backup_tab(&bk, window, cx);
        self.tabs.push(DocumentTab::Backup(bk));
        self.active_tab = self.tabs.len() - 1;
        self.active_surface = WorkspaceSurface::Workspace;
        self.objects_tab_active = false;
        cx.notify();
    }

    /// Lists a long operation among the running tasks, where it can be cancelled.
    fn start_backup_task(&mut self, title: String, connection_id: &str) -> (String, CancellationToken) {
        let id = Uuid::new_v4().to_string();
        let cancel = self.tracker.start(&id, title, TaskKind::Backup, Some(connection_id.to_string()));
        (id, cancel)
    }

    fn finish_backup_task(
        &mut self,
        id: &str,
        what: &str,
        result: Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (status, tone, title, detail) = match result {
            Ok(detail) => (TaskStatus::Completed, Status::Success, format!("{what} completed"), detail),
            Err(detail) => (TaskStatus::Failed, Status::Danger, format!("{what} did not finish"), detail),
        };
        self.tracker.finish(id, status, Some(detail.clone()));
        toast(window, cx, tone, title, Some(detail).filter(|d| !d.is_empty()).map(Into::into));
        cx.notify();
    }

    pub fn refresh_backup_tab(&self, bk: &Entity<BackupWorkbenchState>, window: &mut Window, cx: &mut Context<Self>) {
        let data_dir = cx.global::<AppServices>().data_dir.clone();
        let rt = cx.global::<DbRuntime>();
        let state = cx.global::<AppServices>().app_state().ok();
        let fut = rt.run(CancellationToken::new(), move |_| async move {
            let blocked = match &state {
                Some(state) => backups_blocked(&state.storage).await,
                None => None,
            };
            Ok::<_, String>((load_backup_snapshot(data_dir).await?, blocked))
        });
        let background = background_backup::is_enabled(&cx.global::<AppServices>().data_dir);
        bk.update(cx, |s, _| s.background = background);
        let bk_c = bk.clone();
        cx.spawn_in(window, async move |_, cx| {
            let res = fut.await;
            bk_c.update(cx, |s, cx| {
                match res {
                    Ok((snapshot, blocked)) => {
                        s.snapshot = Some(snapshot);
                        s.blocked = blocked;
                    }
                    Err(err) => s.error = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn render_backup_tab(
        &self,
        bk: &Entity<BackupWorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let this = cx.entity().downgrade();
        let bk_ref = bk.clone();
        let bk_now = bk.clone();
        let bk_res = bk.clone();
        let bk_save = bk.clone();
        let bk_del = bk.clone();
        let bk_bg = bk.clone();
        let cb = BackupCallbacks {
            on_refresh: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let _ = this.update(cx, |ws, cx| ws.refresh_backup_tab(&bk_ref, window, cx));
                }
            }),
            on_backup_now: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                    let (id, database) = (bk_now.read(cx).connection_id.clone(), bk_now.read(cx).database.clone());
                    let Some(cfg) = connection_in(&this, &id.unwrap_or_default(), cx) else { return };
                    let title = format!("Back up {}", cfg.name);
                    let Ok((task, cancel)) = this.update(cx, |ws, _| ws.start_backup_task(title, &cfg.id)) else {
                        return;
                    };
                    let dest_dir = bk_now.read(cx).dest_dir_input.read(cx).value().trim().to_string();
                    let data_dir = cx.global::<AppServices>().data_dir.clone();
                    let fut = cx.global::<DbRuntime>().run(cancel, move |cancel| async move {
                        if cfg.db_type != DatabaseType::Sqlite {
                            let config = full_backup_config(cfg.id, database, dest_dir);
                            return run_backup_now(state, data_dir, config, cancel).await;
                        }
                        std::fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
                        let dest = unused_path(Path::new(&dest_dir), &cfg.name, "sqlite.bak");
                        let source = if cfg.host.is_empty() { cfg.database.unwrap_or_default() } else { cfg.host };
                        let dest = dest.to_string_lossy().to_string();
                        backup_sqlite_connection(state, cfg.id, source, dest.clone()).await.map(|()| vec![dest])
                    });
                    toast(window, cx, Status::Info, "Backup started", None);
                    let bk = bk_now.clone();
                    let this = this.clone();
                    window
                        .spawn(cx, async move |cx| {
                            let res = fut.await;
                            let _ = cx.update(|window, cx| {
                                let _ = this.update(cx, |ws, cx| {
                                    ws.finish_backup_task(&task, "Backup", res.map(|f| f.join("\n")), window, cx);
                                    ws.refresh_backup_tab(&bk, window, cx);
                                });
                            });
                        })
                        .detach();
                }
            }),
            on_restore_now: Rc::new({
                let this = this.clone();
                move |window, cx| {
                    let Ok(_) = cx.global::<AppServices>().app_state() else { return };
                    let Some(cid) = bk_res.read(cx).connection_id.clone() else { return };
                    let database = bk_res.read(cx).database.clone();
                    let Some(cfg) = connection_in(&this, &cid, cx) else { return };
                    let is_file = cfg.db_type == DatabaseType::Sqlite;
                    let (title, prompt) = if is_file {
                        (format!("Replace {} with this backup?", cfg.name), "Select SQLite backup file to restore")
                    } else if database.is_empty() {
                        let detail = "Select the database in the tree first, then open Backup again.";
                        toast(window, cx, Status::Warning, "No database to restore into", Some(detail.into()));
                        return;
                    } else {
                        // The file is run as it is: tables that exist are an error, not replaced.
                        (format!("Run this backup in the database {database}?"), "Select SQL backup file to restore")
                    };
                    let (name, this) = (cfg.name.clone(), this.clone());
                    pick_file_for_write(&cfg, prompt, title, window, cx, move |path, window, cx| {
                        let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                        let (cid, database, this) = (cid.clone(), database.clone(), this.clone());
                        let started = this.update(cx, |ws, _| ws.start_backup_task(format!("Restore {name}"), &cid));
                        let Ok((task, cancel)) = started else { return };
                        let (restored_id, restored_db) = (cid.clone(), database.clone());
                        let fut = cx.global::<DbRuntime>().run(cancel, move |cancel| async move {
                            if is_file {
                                let path = path.to_string_lossy().to_string();
                                return restore_sqlite_connection(state, cid, path).await.map(|()| String::new());
                            }
                            import_sql_file(state, cid, database, None, path, cancel).await
                        });
                        window
                            .spawn(cx, async move |cx| {
                                let res = fut.await;
                                let _ = cx.update(|window, cx| {
                                    this.update(cx, |ws, cx| {
                                        ws.finish_backup_task(&task, "Restore", res, window, cx);
                                        if let Some(cfg) = ws.connections.iter().find(|c| c.id == restored_id).cloned()
                                        {
                                            let db = if restored_db.is_empty() { "main".into() } else { restored_db };
                                            ws.fetch_schemas_for_connection(cfg.id, db, window, cx);
                                        }
                                    })
                                });
                            })
                            .detach();
                    });
                }
            }),
            on_save_schedule: Rc::new({
                let this = this.clone();
                move |name, dest_dir, window, cx| {
                    let data_dir = cx.global::<AppServices>().data_dir.clone();
                    let cid = bk_save.read(cx).connection_id.clone().unwrap_or_default();
                    let Ok(state) = cx.global::<AppServices>().app_state() else { return };
                    let database = bk_save.read(cx).database.clone();
                    let now = chrono::Utc::now().to_rfc3339();
                    let mut schedule = BackupSchedule {
                        id: Uuid::new_v4().to_string(),
                        name,
                        enabled: true,
                        config: full_backup_config(cid, database, dest_dir.trim().to_string()),
                        frequency: "daily".into(),
                        interval_hours: 24,
                        time_of_day: "02:00".into(),
                        weekday: 1,
                        retention_count: 7,
                        run_directory_pattern: None,
                        time_zone: local_time_zone(),
                        created_at: now.clone(),
                        updated_at: now,
                        next_run_at: String::new(),
                        last_run_at: None,
                        last_run_status: None,
                    };
                    if let Err(error) = bk_save.read(cx).apply_timing(&mut schedule, cx) {
                        toast(window, cx, Status::Warning, "Schedule not saved", Some(error.into()));
                        return;
                    }
                    let rt = cx.global::<DbRuntime>();
                    let fut =
                        rt.run(CancellationToken::new(), move |_| save_backup_schedule(state, data_dir, schedule));
                    let this_c = this.clone();
                    let bk_u = bk_save.clone();
                    window
                        .spawn(cx, async move |cx| {
                            let res = fut.await;
                            let _ = cx.update(|window, cx| {
                                match res {
                                    Ok(()) => toast(window, cx, Status::Success, "Schedule saved", None),
                                    Err(error) => {
                                        toast(window, cx, Status::Danger, "Schedule not saved", Some(error.into()));
                                    }
                                }
                                let _ = this_c.update(cx, |ws, cx| ws.refresh_backup_tab(&bk_u, window, cx));
                            });
                        })
                        .detach();
                }
            }),
            on_set_background: Rc::new({
                let bk = bk_bg;
                move |enabled, window, cx| {
                    let data_dir = cx.global::<AppServices>().data_dir.clone();
                    let fut = cx.global::<DbRuntime>().run(CancellationToken::new(), move |_| async move {
                        let change = move || background_backup::set_enabled(&data_dir, enabled);
                        flatten_task(tokio::task::spawn_blocking(change).await)
                    });
                    let bk = bk.clone();
                    window
                        .spawn(cx, async move |cx| {
                            let res = fut.await;
                            let _ = cx.update(|window, cx| {
                                if let Err(error) = &res {
                                    let title = "Background backups were not changed";
                                    toast(window, cx, Status::Danger, title, Some(error.clone().into()));
                                }
                                let data_dir = cx.global::<AppServices>().data_dir.clone();
                                bk.update(cx, |s, cx| {
                                    s.background = background_backup::is_enabled(&data_dir);
                                    cx.notify();
                                });
                            });
                        })
                        .detach();
                }
            }),
            on_delete_schedule: Rc::new(move |id, window, cx| {
                let data_dir = cx.global::<AppServices>().data_dir.clone();
                let rt = cx.global::<DbRuntime>();
                let fut = rt.run(CancellationToken::new(), move |_| delete_backup_schedule(data_dir, id));
                let this_c = this.clone();
                let bk_u = bk_del.clone();
                window
                    .spawn(cx, async move |cx| {
                        let res = fut.await;
                        let _ = cx.update(|window, cx| {
                            if let Err(error) = res {
                                toast(window, cx, Status::Danger, "The schedule was not deleted", Some(error.into()));
                            }
                            let _ = this_c.update(cx, |ws, cx| ws.refresh_backup_tab(&bk_u, window, cx));
                        });
                    })
                    .detach();
            }),
        };
        render_backup_view(bk, cb, window, cx)
    }
}

fn connection_in(workspace: &WeakEntity<ThopteraWorkspace>, id: &str, cx: &App) -> Option<ConnectionConfig> {
    workspace.upgrade()?.read(cx).connections.iter().find(|c| c.id == id).cloned()
}

fn flatten_task<T>(res: Result<Result<T, String>, tokio::task::JoinError>) -> Result<T, String> {
    res.unwrap_or_else(|error| Err(error.to_string()))
}

/// A path in `dir` that does not exist yet, so an export never replaces a file.
fn unused_path(dir: &Path, stem: &str, extension: &str) -> PathBuf {
    let stem = stem.replace(['/', '\\', ':'], "_");
    let numbered = (2..).map(|n| dir.join(format!("{stem} {n}.{extension}")));
    std::iter::once(dir.join(format!("{stem}.{extension}")))
        .chain(numbered)
        .find(|path| !path.exists())
        .expect("an unused file name exists")
}

/// Lets the user pick a file, names what it will change, and runs `then` once confirmed.
fn pick_file_for_write(
    target: &ConnectionConfig,
    prompt: &'static str,
    title: String,
    window: &mut Window,
    cx: &mut App,
    then: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
) {
    if target.read_only {
        let detail = format!("{} is read-only.", target.name);
        toast(window, cx, Status::Warning, "Nothing was changed", Some(detail.into()));
        return;
    }
    let rx = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(prompt.into()),
    });
    let place = if target.is_production { format!("{} (production)", target.name) } else { target.name.clone() };
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = cx.update(|window, cx| {
                let summary = format!("File: {}\nConnection: {place}\n\nThis changes the database.", path.display());
                confirm_destructive_sql(window, cx, title, summary, "Continue", move |window, cx| {
                    then(path.clone(), window, cx)
                });
            });
        })
        .detach();
}

/// The result of a single statement; the statement's own error counts as one.
fn single_result(results: Vec<ExecuteMultiResult>) -> Result<QueryResult, String> {
    if let Some((_, error)) = failed_statement(&results) {
        return Err(error);
    }
    results.into_iter().next().map(|r| r.result).ok_or_else(|| "The server returned no result.".to_string())
}
