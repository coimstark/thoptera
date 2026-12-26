use std::collections::BTreeSet;

use dbx_core::db::QueryResult;
use dbx_types::models::connection::DatabaseType;
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::{AnyElement, App, Context, Entity, Subscription, Window, div, prelude::FluentBuilder as _, px};
use prism_ui::prelude::*;

use crate::app::{
    Account, AdminTab, Cell, ColumnPrivilege, SessionAction, can_grant_privileges, can_manage_accounts,
    column_privilege_names, columns_have_grant_option, granted_cells, has_default_roles, list_sql, session_sql,
};
use crate::components::ProviderIcon;
use crate::features::data_grid::GridTableDelegate;
use crate::theme::NavicatPalette;

/// The privileges of one account on the columns of one table, and how the user wants them.
pub struct ColumnGrants {
    pub account: Account,
    pub schema: String,
    pub table: String,
    pub rows: Vec<ColumnPrivilege>,
    pub wanted: BTreeSet<Cell>,
    /// New privileges can be passed on.
    pub grant_option: bool,
}

impl ColumnGrants {
    pub fn new(account: Account, (schema, table): (String, String), rows: Vec<ColumnPrivilege>) -> Self {
        let wanted = granted_cells(&rows);
        Self { account, schema, table, rows, wanted, grant_option: false }
    }

    pub fn is_changed(&self) -> bool {
        self.wanted != granted_cells(&self.rows)
    }
}

pub struct AdministrationState {
    pub connection_id: String,
    pub db_type: DatabaseType,
    pub database: String,
    pub read_only: bool,
    pub active_tab: AdminTab,
    pub loading: bool,
    pub table_state: Option<Entity<TableState<GridTableDelegate>>>,
    pub selected_row: Option<Vec<serde_json::Value>>,
    _selection: Option<Subscription>,
    /// The account whose privileges are shown instead of the account list.
    pub grants_of: Option<Account>,
    /// The columns whose privileges are shown instead of a list.
    pub columns: Option<ColumnGrants>,
    /// The server refused the full list, and what is shown is only a part of it.
    pub limited: bool,
    pub error: Option<String>,
}

impl AdministrationState {
    pub fn new(connection_id: String, db_type: DatabaseType, database: String, read_only: bool) -> Self {
        Self {
            connection_id,
            db_type,
            database,
            read_only,
            active_tab: AdminTab::Sessions,
            loading: false,
            table_state: None,
            selected_row: None,
            _selection: None,
            grants_of: None,
            columns: None,
            limited: false,
            error: None,
        }
    }

    pub fn set_result(&mut self, res: QueryResult, limited: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = false;
        self.error = None;
        self.limited = limited;
        self.columns = None;
        self.selected_row = None;
        let delegate = GridTableDelegate::from_result(&res).with_client_sort(true);
        let table = cx.new(|cx| TableState::new(delegate, window, cx).col_resizable(true).sortable(true));
        self._selection = Some(cx.subscribe(&table, |this, table, event, cx| {
            if let TableEvent::SelectRow(row) | TableEvent::SelectCell(row, _) = event {
                // The values, not the position: sorting moves rows, and the actions below
                // must never hit another session or account.
                this.selected_row = table.read(cx).delegate().rows.get(*row).cloned();
                cx.notify();
            }
        }));
        self.table_state = Some(table);
        cx.notify();
    }

    pub fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.loading = false;
        self.error = Some(error);
        cx.notify();
    }

    pub fn selected_account(&self) -> Option<Account> {
        let shown = self.columns.as_ref().map(|columns| columns.account.clone()).or_else(|| self.grants_of.clone());
        shown.or_else(|| Account::from_row(self.db_type, self.selected_row.as_deref()?))
    }
}

/// What the user can do to an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountCommand {
    New,
    NewRole,
    Password,
    Grants,
    Grant,
    Revoke,
    /// Privileges on single columns.
    Columns,
    Join,
    Leave,
    DefaultRole,
    Drop,
}

pub struct AdministrationCallbacks {
    pub on_load_tab: crate::features::UiFn1<AdminTab>,
    pub on_session: crate::features::UiFn1<SessionAction>,
    pub on_account: crate::features::UiFn1<AccountCommand>,
    pub on_apply_columns: crate::features::UiFn,
}

pub fn render_administration_view(
    adm: &Entity<AdministrationState>,
    callbacks: AdministrationCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let st = adm.read(cx);
    let cur_tab = st.active_tab;
    let is_embedded = matches!(st.db_type, DatabaseType::Sqlite | DatabaseType::DuckDb);
    let label = |tab: AdminTab| match (tab, is_embedded) {
        (AdminTab::Sessions, true) => "Databases",
        (AdminTab::Users, true) => "Schema Objects",
        (AdminTab::Variables, true) => "Options",
        (AdminTab::Sessions, false) => "Sessions",
        (AdminTab::Users, false) => "Users & Roles",
        (AdminTab::Variables, false) => "Variables & Config",
        (AdminTab::Locks, _) => "Locks",
    };
    // An engine without a view of its locks has no such tab.
    let tabs: Vec<AdminTab> = AdminTab::ALL
        .into_iter()
        .filter(|tab| *tab != AdminTab::Locks || list_sql(st.db_type, *tab).is_some())
        .collect();

    let mut actions = div().flex().flex_wrap().items_center().gap(px(6.0));
    if matches!(cur_tab, AdminTab::Sessions | AdminTab::Locks) {
        let end = if cur_tab == AdminTab::Locks { "End Blocking Session…" } else { "End Session…" };
        let row = st.selected_row.clone().unwrap_or_default();
        for (id, label, action) in
            [("adm-cancel", "Cancel Query", SessionAction::CancelQuery), ("adm-end", end, SessionAction::Terminate)]
        {
            // Shown only where the engine has the statement.
            let sample = [serde_json::json!(1), serde_json::json!(1)];
            if session_sql(st.db_type, action, &sample).is_none() {
                continue;
            }
            let usable = !st.read_only && session_sql(st.db_type, action, &row).is_some();
            let on_session = callbacks.on_session.clone();
            actions = actions.child(
                Button::new(id, label)
                    .outline()
                    .small()
                    .disabled(!usable)
                    .on_click(move |_, window, cx| on_session(action, window, cx)),
            );
        }
    }
    if cur_tab == AdminTab::Users && can_manage_accounts(st.db_type) {
        let account = st.selected_account();
        let selected = account.is_some();
        let is_role = account.is_some_and(|account| account.is_role);
        let detail = st.grants_of.is_some();
        for (id, label, command) in [
            ("adm-new", "New User…", AccountCommand::New),
            ("adm-new-role", "New Role…", AccountCommand::NewRole),
            ("adm-pass", "Set Password…", AccountCommand::Password),
            ("adm-grants", "Privileges", AccountCommand::Grants),
            ("adm-grant", "Grant…", AccountCommand::Grant),
            ("adm-revoke", "Revoke…", AccountCommand::Revoke),
            ("adm-columns", "Column Privileges…", AccountCommand::Columns),
            ("adm-join", "Add to Role…", AccountCommand::Join),
            ("adm-leave", "Remove from Role…", AccountCommand::Leave),
            ("adm-default-role", "Default Role…", AccountCommand::DefaultRole),
            ("adm-drop", "Delete…", AccountCommand::Drop),
        ] {
            let known = match command {
                AccountCommand::Grant | AccountCommand::Revoke => can_grant_privileges(st.db_type),
                AccountCommand::Columns => !column_privilege_names(st.db_type).is_empty(),
                AccountCommand::DefaultRole => has_default_roles(st.db_type),
                _ => true,
            };
            if !known {
                continue;
            }
            let usable = match command {
                AccountCommand::New | AccountCommand::NewRole => !st.read_only,
                AccountCommand::Password | AccountCommand::DefaultRole if is_role => false,
                AccountCommand::Grants => selected && !detail,
                AccountCommand::Columns => selected,
                _ => selected && !st.read_only,
            };
            let on_account = callbacks.on_account.clone();
            actions = actions.child(
                Button::new(id, label)
                    .outline()
                    .small()
                    .disabled(!usable)
                    .on_click(move |_, window, cx| on_account(command, window, cx)),
            );
        }
    }

    let header = div()
        .min_h(px(34.0))
        .flex()
        .flex_wrap()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(4.0))
        .px(px(10.0))
        .py(px(4.0))
        .bg(pal.toolbar_bg.hsla())
        .border_b_1()
        .border_color(pal.separator.hsla())
        .child(
            div().flex().items_center().gap(px(8.0)).child(ProviderIcon::new(st.db_type).size(15.0)).child(
                tabs.iter()
                    .fold(Tabs::new("admin-tabs"), |strip, tab| strip.tab(label(*tab)))
                    .selected(tabs.iter().position(|tab| *tab == cur_tab).unwrap_or(0))
                    .on_select({
                        let on_load = callbacks.on_load_tab.clone();
                        move |ix, window, cx| on_load(tabs[ix], window, cx)
                    }),
            ),
        )
        .child(
            actions.child(
                Button::new("adm-refresh-btn", "Refresh")
                    .primary()
                    .small()
                    .loading(st.loading)
                    .icon(IconName::RefreshCw)
                    .on_click({
                        let on_load = callbacks.on_load_tab.clone();
                        move |_, window, cx| on_load(cur_tab, window, cx)
                    }),
            ),
        );

    let body: AnyElement = match &st.table_state {
        _ if st.columns.is_some() => render_column_grants(adm, callbacks.on_apply_columns.clone(), cx),
        Some(table) if cur_tab == AdminTab::Locks && table.read(cx).delegate().rows.is_empty() => div()
            .flex_1()
            .child(EmptyState::new(IconName::Check, "No Blocked Sessions").message("No session waits for a lock."))
            .into_any_element(),
        Some(table) => div()
            .flex_1()
            .min_h_0()
            .p(px(6.0))
            .child(DataTable::new(table).stripe(true).bordered(true))
            .into_any_element(),
        None => div().flex_1().child(EmptyState::new(IconName::Shield, "Nothing to show")).into_any_element(),
    };

    div()
        .id("administration-root")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(header)
        .when_some(st.error.clone(), |d, err| d.child(div().p(px(6.0)).child(Banner::new(Status::Danger, err))))
        .when(st.limited && (st.table_state.is_some() || st.columns.is_some()), |d| {
            let text =
                "This list is incomplete. The server shows all accounts and privileges only to an administrator.";
            d.child(div().p(px(6.0)).child(Banner::new(Status::Warning, text)))
        })
        .when_some(st.grants_of.as_ref().filter(|_| st.columns.is_none()), |d, account| {
            let text = format!("Privileges granted directly to {}. Refresh returns to the list.", account.label());
            d.child(div().px(px(10.0)).py(px(6.0)).child(Text::caption(text)))
        })
        .child(body)
        .into_any_element()
}

/// A line for each column and a box for each privilege.
fn render_column_grants(adm: &Entity<AdministrationState>, on_apply: crate::features::UiFn, cx: &App) -> AnyElement {
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), cx.prism().colors());
    let st = adm.read(cx);
    let Some(columns) = &st.columns else { return div().into_any_element() };
    let names = column_privilege_names(st.db_type);
    let cell = || div().w(px(148.0)).flex_shrink_0().flex().items_center().gap(px(6.0));
    let name = || div().w(px(180.0)).flex_shrink_0().px(px(10.0));
    let line = || {
        let line = div().flex().items_center().min_h(px(28.0)).border_b_1();
        line.border_color(pal.separator.hsla())
    };

    let head = line()
        .bg(pal.toolbar_bg.hsla())
        .child(name().child(Text::caption("Column").tone(Tone::Secondary)))
        .children(names.iter().map(|name| cell().child(Text::caption(*name).tone(Tone::Secondary))));
    // The rows of a column follow each other.
    let lines = columns.rows.chunk_by(|a, b| a.column == b.column).enumerate().map(|(ix, rows)| {
        let boxes = rows.iter().enumerate().map(|(at, row)| {
            let wanted = columns.wanted.contains(&(row.column.clone(), row.privilege.clone()));
            let (adm, key) = (adm.clone(), (row.column.clone(), row.privilege.clone()));
            let note = if row.granted && row.grantable {
                Some("can grant")
            } else if row.by_table {
                Some("whole table")
            } else if row.effective == Some(true) && !row.granted {
                Some("other way")
            } else {
                None
            };
            cell()
                .child(
                    Checkbox::new(("adm-column", ix * names.len() + at))
                        .checked(wanted)
                        .disabled(st.read_only || st.loading)
                        .accessibility_label(format!("{} on {}", row.privilege, row.column))
                        .on_change(move |on, _, cx| {
                            adm.update(cx, |st, cx| {
                                if let Some(columns) = &mut st.columns {
                                    if on {
                                        columns.wanted.insert(key.clone());
                                    } else {
                                        columns.wanted.remove(&key);
                                    }
                                    cx.notify();
                                }
                            });
                        }),
                )
                .children(note.map(|note| Text::caption(note).tone(Tone::Tertiary)))
        });
        line().child(name().child(Text::new(rows[0].column.clone()).truncate())).children(boxes)
    });

    let option = columns_have_grant_option(st.db_type, &columns.account).then(|| {
        let adm = adm.clone();
        Checkbox::new("adm-grant-option")
            .label("New ones with grant option")
            .checked(columns.grant_option)
            .disabled(st.read_only)
            .on_change(move |on, _, cx| {
                adm.update(cx, |st, cx| {
                    if let Some(columns) = &mut st.columns {
                        columns.grant_option = on;
                        cx.notify();
                    }
                });
            })
    });
    let title = format!("{} on {}.{}", columns.account.label(), columns.schema, columns.table);
    let hint = "\u{201c}Whole table\u{201d} means that the account reaches every column already, by a privilege on the \
                table or above it. Taking one column away does not change that.";
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(12.0))
                .px(px(10.0))
                .py(px(6.0))
                .child(Text::headline(title))
                .children(option)
                .child(
                    Button::new("adm-columns-apply", "Apply…")
                        .primary()
                        .small()
                        .loading(st.loading)
                        .disabled(st.read_only || !columns.is_changed())
                        .on_click(move |_, window, cx| on_apply(window, cx)),
                ),
        )
        .child(div().px(px(10.0)).pb(px(6.0)).child(Text::caption(hint).tone(Tone::Secondary)))
        .child(head)
        .child(div().id("adm-columns").flex_1().min_h_0().overflow_y_scroll().children(lines))
        .into_any_element()
}
