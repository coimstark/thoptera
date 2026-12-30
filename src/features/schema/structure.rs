use std::collections::HashSet;

use dbx_core::db::{ConstraintInfo, ForeignKeyInfo, IndexInfo};
use dbx_core::types::TableTrigger;
use dbx_sql::table_structure_sql::{
    CheckConstraintChange, EditableStructureColumn, EditableStructureForeignKey, EditableStructureIndex,
    TableStructureSqlOptions, TableStructureSqlPlan, TriggerChange, TriggerChangePlan,
    build_check_constraint_change_sql, build_table_structure_change_sql_plan, build_trigger_change,
    check_constraint_replacement_is_two_steps, supports_check_constraint_changes,
};
use dbx_types::models::connection::DatabaseType;
use gpui_kit::component::input::{EditorState, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{AnyElement, App, Context, Entity, Subscription, Window, div, prelude::FluentBuilder as _, px};
use prism_ui::prelude::*;
use uuid::Uuid;

use super::column_draft::column_draft;
use super::key_drafts::{
    CHECK_EDIT_IS_TWO_STEPS, CheckDraft, ForeignKeyDraft, IndexDraft, KEY_EDIT_IS_TWO_STEPS, LOST_BY_INDEX_EDIT,
    LOST_BY_KEY_EDIT, check_is_editable, foreign_key_groups, foreign_key_is_editable, index_is_editable, is_check,
    or_no_action,
};
use super::trigger_drafts::{TriggerDraft, TriggerForm, supports_new_triggers, supports_trigger_changes};
use crate::app::{StructureChanges, TableStructure};
use crate::components::{NavIcon, NavIconKind, disabled_dim};
use crate::theme::NavicatPalette;

pub struct EditableColRow {
    pub col: EditableStructureColumn,
    pub name_input: Entity<InputState>,
    pub type_input: Entity<InputState>,
    pub default_input: Entity<InputState>,
    pub _subs: Vec<Subscription>,
}

pub struct TableStructureState {
    pub connection_id: String,
    pub db_type: DatabaseType,
    pub database: String,
    pub schema: String,
    pub table: String,
    pub read_only: bool,
    pub is_production: bool,
    pub active_subtab: usize, // 0=Columns, 1=Indexes, 2=ForeignKeys, 3=Triggers, 4=Constraints, 5=DDL
    pub loading: bool,
    pub columns: Vec<EditableColRow>,
    pub indexes: Vec<IndexInfo>,
    pub foreign_keys: Vec<ForeignKeyInfo>,
    pub triggers: Vec<TableTrigger>,
    pub constraints: Vec<ConstraintInfo>,
    /// Indexes, foreign keys, checks and triggers that are being added or changed.
    pub new_indexes: Vec<IndexDraft>,
    pub new_foreign_keys: Vec<ForeignKeyDraft>,
    pub new_checks: Vec<CheckDraft>,
    pub new_triggers: Vec<TriggerDraft>,
    /// Names of existing ones that will be dropped.
    pub dropped_indexes: HashSet<String>,
    pub dropped_foreign_keys: HashSet<String>,
    pub dropped_checks: HashSet<String>,
    pub dropped_triggers: HashSet<String>,
    pub current_ddl: String,
    pub preview_editor: Entity<EditorState>,
    pub warnings: Vec<String>,
    /// Everything that runs, as the preview shows it.
    pub pending_statements: Vec<String>,
    pub changes: StructureChanges,
    /// The untouched table does not survive a round trip through the planner.
    pub not_editable: bool,
    /// What could not be read. Shown until the structure is loaded again.
    pub unread: Option<String>,
}

/// One line for the user about the parts that could not be read.
pub fn unread_parts(problems: &[String]) -> Option<String> {
    (!problems.is_empty()).then(|| format!("Not everything could be read. {}", problems.join("; ")))
}

impl TableStructureState {
    pub fn new(
        connection_id: String,
        db_type: DatabaseType,
        database: String,
        schema: String,
        table: String,
        read_only: bool,
        is_production: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let preview_editor = crate::theme::code_editor_no_fold("sql", "-- Loading table structure…\n", window, cx);
        Self {
            connection_id,
            db_type,
            database,
            schema,
            table,
            read_only,
            is_production,
            active_subtab: 0,
            loading: true,
            columns: Vec::new(),
            indexes: Vec::new(),
            foreign_keys: Vec::new(),
            triggers: Vec::new(),
            constraints: Vec::new(),
            new_indexes: Vec::new(),
            new_foreign_keys: Vec::new(),
            new_checks: Vec::new(),
            new_triggers: Vec::new(),
            dropped_indexes: HashSet::new(),
            dropped_foreign_keys: HashSet::new(),
            dropped_checks: HashSet::new(),
            dropped_triggers: HashSet::new(),
            current_ddl: String::new(),
            preview_editor,
            warnings: Vec::new(),
            pending_statements: Vec::new(),
            changes: StructureChanges::default(),
            not_editable: false,
            unread: None,
        }
    }

    pub fn load_metadata(&mut self, structure: TableStructure, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = false;
        self.unread = unread_parts(&structure.problems);
        // The DDL is only shown. Everything else belongs to the table that would be altered.
        let incomplete = structure.problems.iter().any(|p| !p.starts_with("DDL:"));
        self.indexes = structure.indexes;
        self.foreign_keys = structure.foreign_keys;
        self.triggers = structure.triggers;
        self.constraints = structure.constraints;
        self.current_ddl = structure.ddl;
        self.columns.clear();
        self.new_indexes.clear();
        self.new_foreign_keys.clear();
        self.new_checks.clear();
        self.new_triggers.clear();
        self.dropped_indexes.clear();
        self.dropped_foreign_keys.clear();
        self.dropped_checks.clear();
        self.dropped_triggers.clear();
        self.not_editable = false;

        for (ix, col) in structure.columns.into_iter().enumerate() {
            let editable = column_draft(ix, col, self.db_type);
            self.push_editable_row(editable, window, cx);
        }

        self.recompute_preview(window, cx);
        // Nothing has been edited yet, so any statement here would change the table
        // behind the user's back. Such a table is shown but cannot be altered.
        self.not_editable = incomplete || !self.pending_statements.is_empty();
        if self.not_editable {
            self.recompute_preview(window, cx);
        }
        cx.notify();
    }

    pub fn add_column(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.columns.len() + 1;
        let editable = EditableStructureColumn {
            id: Uuid::new_v4().to_string(),
            name: format!("new_col_{next}"),
            data_type: "TEXT".into(),
            is_nullable: true,
            default_value: String::new(),
            comment: String::new(),
            is_primary_key: false,
            extra: None,
            original: None,
            original_position: None,
            marked_for_drop: false,
            character_set: String::new(),
            collation: String::new(),
        };
        self.push_editable_row(editable, window, cx);
        self.recompute_preview(window, cx);
        cx.notify();
    }

    /// Engines that can move an existing column.
    fn can_reorder(&self) -> bool {
        matches!(self.db_type, DatabaseType::Mysql | DatabaseType::ClickHouse)
    }

    pub fn move_column(&mut self, ix: usize, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let other = if down { ix + 1 } else { ix.wrapping_sub(1) };
        if self.can_reorder() && ix < self.columns.len() && other < self.columns.len() {
            self.columns.swap(ix, other);
            self.recompute_preview(window, cx);
            cx.notify();
        }
    }

    pub fn add_index(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = IndexDraft::new(&self.table, self.new_indexes.len() + 1, window, cx);
        self.new_indexes.push(draft);
        self.recompute_preview(window, cx);
    }

    pub fn add_foreign_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = ForeignKeyDraft::new(&self.table, &self.schema, self.new_foreign_keys.len() + 1, window, cx);
        self.new_foreign_keys.push(draft);
        self.recompute_preview(window, cx);
    }

    /// Turns the row of an existing index into fields.
    pub fn edit_index(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.indexes.iter().find(|index| index.name == name).cloned() else { return };
        self.dropped_indexes.remove(name);
        self.new_indexes.push(IndexDraft::edit(&index, window, cx));
        self.recompute_preview(window, cx);
    }

    /// Turns the row of an existing foreign key into fields.
    pub fn edit_foreign_key(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = foreign_key_groups(&self.foreign_keys).into_iter().find(|key| key.name == name) else { return };
        self.dropped_foreign_keys.remove(name);
        self.new_foreign_keys.push(ForeignKeyDraft::edit(key, window, cx));
        self.recompute_preview(window, cx);
    }

    pub fn add_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = CheckDraft::new(&self.table, self.new_checks.len() + 1, window, cx);
        self.new_checks.push(draft);
        self.recompute_preview(window, cx);
    }

    /// Turns the row of an existing check into fields.
    pub fn edit_check(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(check) = self.constraints.iter().find(|check| is_check(check) && check.name == name).cloned() else {
            return;
        };
        self.dropped_checks.remove(name);
        self.new_checks.push(CheckDraft::edit(&check, window, cx));
        self.recompute_preview(window, cx);
    }

    pub fn add_trigger(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let number = self.triggers.len() + self.new_triggers.len() + 1;
        self.new_triggers.push(TriggerDraft::new(self.db_type, (&self.schema, &self.table), number, window, cx));
        self.recompute_preview(window, cx);
    }

    pub fn edit_trigger(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(trigger) = self.triggers.iter().find(|trigger| trigger.name == name).cloned() else { return };
        self.dropped_triggers.remove(name);
        self.new_triggers.push(TriggerDraft::edit(self.db_type, &trigger, window, cx));
        self.recompute_preview(window, cx);
    }

    /// Adds the triggers to `changes`; `problems` gets what the engine refuses. Returns what replaces a trigger.
    fn plan_triggers(&self, changes: &mut StructureChanges, problems: &mut Vec<String>, cx: &App) -> Vec<String> {
        let dropped = self.triggers.iter().filter(|t| self.dropped_triggers.contains(&t.name));
        let dropped = dropped.map(|t| TriggerChange { original: Some(t.clone()), target: None });
        let mut replacing = Vec::new();
        for change in dropped.chain(self.new_triggers.iter().map(|draft| draft.change(cx))) {
            let plan = match build_trigger_change(self.db_type, &self.schema, &self.table, &change) {
                Ok(plan) => plan,
                Err(problem) => {
                    problems.push(problem);
                    continue;
                }
            };
            match plan {
                TriggerChangePlan::Statements(sql) if sql.is_empty() => {}
                TriggerChangePlan::Statements(sql) => {
                    changes.statements.extend(sql);
                    changes.expected_triggers.extend(change.original);
                }
                TriggerChangePlan::MysqlReplacement(plan) => {
                    replacing.extend(plan.statements());
                    changes.replaced_triggers.push(change);
                }
            }
        }
        replacing
    }

    /// The statements for the checks; `problems` gets what cannot be planned.
    fn planned_checks(&self, problems: &mut Vec<String>, cx: &App) -> Vec<String> {
        let dropped = self.constraints.iter().filter(|c| is_check(c) && self.dropped_checks.contains(&c.name));
        let dropped = dropped.map(|c| CheckConstraintChange { original: Some(c.name.clone()), target: None });
        let mut statements = Vec::new();
        for change in dropped.chain(self.new_checks.iter().filter_map(|draft| draft.plan(cx))) {
            match build_check_constraint_change_sql(self.db_type, &self.schema, &self.table, &change) {
                Ok(sql) => statements.extend(sql),
                Err(problem) => problems.push(problem),
            }
        }
        statements
    }

    /// The indexes to add, change or drop; `problems` gets what cannot be planned.
    fn planned_indexes(&self, problems: &mut Vec<String>, cx: &App) -> Vec<EditableStructureIndex> {
        let dropped = self.indexes.iter().filter(|i| self.dropped_indexes.contains(&i.name));
        let mut planned: Vec<_> = dropped.map(IndexDraft::drop_existing).collect();
        for draft in &self.new_indexes {
            match draft.plan(cx) {
                Ok(index) => planned.push(index),
                Err(problem) => problems.push(problem),
            }
        }
        planned
    }

    fn planned_foreign_keys(&self, problems: &mut Vec<String>, cx: &App) -> Vec<EditableStructureForeignKey> {
        let mut planned: Vec<_> = foreign_key_groups(&self.foreign_keys)
            .into_iter()
            .filter(|key| self.dropped_foreign_keys.contains(&key.name))
            .map(|key| EditableStructureForeignKey { marked_for_drop: true, ..key })
            .collect();
        for draft in &self.new_foreign_keys {
            match draft.plan(cx) {
                Ok(key) => planned.push(key),
                Err(problem) => problems.push(problem),
            }
        }
        planned
    }

    fn push_editable_row(&mut self, editable: EditableStructureColumn, window: &mut Window, cx: &mut Context<Self>) {
        let ix = self.columns.len();
        let name_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx);
            st.set_value(editable.name.clone(), window, cx);
            st
        });
        let type_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx);
            st.set_value(editable.data_type.clone(), window, cx);
            st
        });
        let default_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("NULL");
            st.set_value(editable.default_value.clone(), window, cx);
            st
        });

        let sub_n = cx.subscribe_in(&name_input, window, move |this, inp, ev, window, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(row) = this.columns.get_mut(ix)
            {
                row.col.name = inp.read(cx).value().to_string();
                this.recompute_preview(window, cx);
            }
        });
        let sub_t = cx.subscribe_in(&type_input, window, move |this, inp, ev, window, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(row) = this.columns.get_mut(ix)
            {
                row.col.data_type = inp.read(cx).value().to_string();
                this.recompute_preview(window, cx);
            }
        });
        let sub_d = cx.subscribe_in(&default_input, window, move |this, inp, ev, window, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(row) = this.columns.get_mut(ix)
            {
                row.col.default_value = inp.read(cx).value().to_string();
                this.recompute_preview(window, cx);
            }
        });

        self.columns.push(EditableColRow {
            col: editable,
            name_input,
            type_input,
            default_input,
            _subs: vec![sub_n, sub_t, sub_d],
        });
    }

    pub fn recompute_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cols: Vec<_> = self.columns.iter().map(|r| r.col.clone()).collect();
        let mut warnings = Vec::new();
        let indexes = self.planned_indexes(&mut warnings, cx);
        let foreign_keys = self.planned_foreign_keys(&mut warnings, cx);
        let plan = plan_table_changes(self.db_type, &self.schema, &self.table, cols, indexes, foreign_keys).sql;
        let mut changes = StructureChanges { statements: plan.statements, ..Default::default() };
        warnings.extend(plan.warnings);
        changes.statements.extend(self.planned_checks(&mut warnings, cx));
        let replacing = self.plan_triggers(&mut changes, &mut warnings, cx);
        self.pending_statements = [changes.statements.clone(), replacing].concat();
        self.changes = changes;
        if check_constraint_replacement_is_two_steps(self.db_type)
            && self.new_checks.iter().any(|draft| draft.original_name().is_some())
        {
            warnings.push(CHECK_EDIT_IS_TWO_STEPS.into());
        }
        if self.new_indexes.iter().any(|draft| draft.original_name().is_some()) {
            warnings.push(LOST_BY_INDEX_EDIT.into());
        }
        if self.new_foreign_keys.iter().any(|draft| draft.original_name().is_some()) {
            warnings.push(LOST_BY_KEY_EDIT.into());
            if !matches!(self.db_type, DatabaseType::Postgres | DatabaseType::SqlServer) {
                warnings.push(KEY_EDIT_IS_TWO_STEPS.into());
            }
        }
        self.warnings = warnings;
        if self.not_editable {
            self.pending_statements.clear();
            self.changes = StructureChanges::default();
            self.warnings.insert(
                0,
                "The designer cannot represent every attribute of this table, so it will not alter it. Use a query instead."
                    .into(),
            );
        }
        let text = if self.pending_statements.is_empty() {
            if self.current_ddl.is_empty() {
                "-- No pending structure changes.\n".to_string()
            } else {
                format!("-- Current Table DDL\n{}\n", self.current_ddl)
            }
        } else {
            format!("-- Pending Structure Alterations\n{}\n", self.pending_statements.join("\n"))
        };
        self.preview_editor.update(cx, |ed, cx| ed.set_value(text, window, cx));
        cx.notify();
    }
}

/// The DDL that turns a table's current columns into `columns`.
pub fn plan_column_changes(
    db_type: DatabaseType,
    schema: &str,
    table: &str,
    columns: Vec<EditableStructureColumn>,
) -> TableStructureSqlPlan {
    plan_table_changes(db_type, schema, table, columns, Vec::new(), Vec::new())
}

/// Drops the named constraint, in the form of a foreign key.
fn drop_constraint(name: String) -> EditableStructureForeignKey {
    let row = ForeignKeyInfo {
        name,
        column: String::new(),
        ref_schema: None,
        ref_table: String::new(),
        ref_column: String::new(),
        on_update: None,
        on_delete: None,
    };
    EditableStructureForeignKey { marked_for_drop: true, ..foreign_key_groups(&[row]).remove(0) }
}

/// The planner's input for a table that is not changed.
pub(super) fn structure_options(db_type: DatabaseType, schema: &str, table: &str) -> TableStructureSqlOptions {
    TableStructureSqlOptions {
        database_type: Some(db_type),
        driver_profile: None,
        schema: (!schema.is_empty()).then(|| schema.to_string()),
        table_name: table.to_string(),
        table_type: Some("TABLE".into()),
        columns: Vec::new(),
        indexes: Vec::new(),
        foreign_keys: Vec::new(),
        triggers: Vec::new(),
        table_comment: None,
        original_table_comment: None,
        original_mysql_engine: None,
        mysql_engine: None,
        mysql_auto_increment_value: None,
        transwarp_create: None,
        table_collation: None,
        partitioned: false,
        foreign_table: false,
        is_gaussdb_m_mode: false,
        identifier_quote: None,
        primary_key_name: None,
        primary_key_columns: None,
        primary_key_change: None,
        oracle_foreign_key_changes: None,
        oracle_constraint_changes: None,
    }
}

/// As [`plan_column_changes`], together with indexes and foreign keys to add or drop.
pub fn plan_table_changes(
    db_type: DatabaseType,
    schema: &str,
    table: &str,
    columns: Vec<EditableStructureColumn>,
    indexes: Vec<EditableStructureIndex>,
    mut foreign_keys: Vec<EditableStructureForeignKey>,
) -> TableStructureSqlPlan {
    // PostgreSQL refuses to drop the index behind a UNIQUE constraint; the constraint itself
    // has to go. That is the statement the planner has for dropping a foreign key.
    let (constraints, indexes): (Vec<_>, Vec<_>) = indexes.into_iter().partition(|index| {
        db_type == DatabaseType::Postgres
            && index.marked_for_drop
            && !index.is_primary
            && index.original.as_ref().is_some_and(|original| original.constraint_backed)
    });
    foreign_keys.extend(constraints.into_iter().map(|index| drop_constraint(index.name)));
    let options =
        TableStructureSqlOptions { columns, indexes, foreign_keys, ..structure_options(db_type, schema, table) };
    build_table_structure_change_sql_plan(options, None)
}

pub struct TableStructureCallbacks {
    pub on_refresh: crate::features::UiFn,
    pub on_apply: crate::features::UiFn1<Vec<String>>,
}

pub fn render_table_structure_view(
    st_entity: &Entity<TableStructureState>,
    callbacks: TableStructureCallbacks,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    let pal = NavicatPalette::for_theme(cx.prism().is_dark(), &c);
    let space = tokens.spacing;
    let st = st_entity.read(cx);

    let on_refresh = callbacks.on_refresh.clone();
    let on_apply = callbacks.on_apply.clone();
    let pending_count = st.pending_statements.len();
    let pending_stmts = st.pending_statements.clone();

    let header = div()
        .flex()
        .flex_shrink_0()
        .flex_wrap()
        .items_center()
        .justify_between()
        .min_h(px(34.0))
        .gap(px(4.0))
        .px(px(10.0))
        .py(px(4.0))
        .bg(pal.toolbar_bg.hsla())
        .border_b_1()
        .border_color(pal.separator.hsla())
        .child(
            Tabs::new("struct-tabs")
                .tab_with("Fields", None, Some(st.columns.len().to_string().into()))
                .tab_with("Indexes", None, Some(st.indexes.len().to_string().into()))
                .tab_with("Foreign Keys", None, Some(st.foreign_keys.len().to_string().into()))
                .tab_with("Triggers", None, Some(st.triggers.len().to_string().into()))
                .tab_with("Constraints", None, Some(st.constraints.len().to_string().into()))
                .tab("SQL Preview")
                .selected(st.active_subtab)
                .on_select({
                    let st_entity = st_entity.clone();
                    move |ix, window, cx| {
                        st_entity.update(cx, |s, cx| {
                            s.active_subtab = ix;
                            if ix == 5 {
                                s.recompute_preview(window, cx);
                            }
                            cx.notify();
                        });
                    }
                }),
        )
        .when(st.read_only, |d| d.child(Badge::new("Read-only").status(Status::Neutral).plain()))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                // What is added before the table is read would be gone when it arrives.
                .children((!st.loading).then(|| {
                    disabled_dim(
                        st.read_only,
                        div()
                            .id("struct-add-col")
                            .when(!st.read_only, |d| d.cursor_pointer().hover(|s| s.bg(pal.hover_bg.hsla())))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded(px(4.0))
                            .when(!st.read_only, |d| {
                                d.on_click({
                                    let st_entity = st_entity.clone();
                                    move |_, window, cx| {
                                        st_entity.update(cx, |s, cx| match s.active_subtab {
                                            1 => s.add_index(window, cx),
                                            2 => s.add_foreign_key(window, cx),
                                            3 if supports_new_triggers(s.db_type) => s.add_trigger(window, cx),
                                            4 if supports_check_constraint_changes(s.db_type) => {
                                                s.add_check(window, cx)
                                            }
                                            _ => s.add_column(window, cx),
                                        });
                                    }
                                })
                            })
                            .child(NavIcon::new(NavIconKind::AddRow).size(13.0).dimmed(st.read_only))
                            .child(Text::caption(match st.active_subtab {
                                1 => "Add Index",
                                2 => "Add Foreign Key",
                                3 if supports_new_triggers(st.db_type) => "Add Trigger",
                                4 if supports_check_constraint_changes(st.db_type) => "Add Check",
                                _ => "Add Field",
                            })),
                    )
                }))
                .child(Button::new("struct-preview", "SQL Preview").ghost().small().on_click({
                    let st_entity = st_entity.clone();
                    move |_, window, cx| {
                        st_entity.update(cx, |s, cx| {
                            s.recompute_preview(window, cx);
                            s.active_subtab = 5;
                            cx.notify();
                        });
                    }
                }))
                .child(
                    Button::new("struct-apply", format!("Save ({pending_count})"))
                        .primary()
                        .small()
                        .disabled(st.read_only || st.loading || pending_count == 0)
                        .on_click(move |_, window, cx| {
                            on_apply(pending_stmts.clone(), window, cx);
                        }),
                )
                .child(
                    IconButton::new("struct-refresh", IconName::RefreshCw, "Refresh Structure")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .on_click(move |_, window, cx| on_refresh(window, cx)),
                ),
        );

    let body: AnyElement = match st.active_subtab {
        0 => {
            let mut list = div()
                .id("struct-cols-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .p(px(space.md))
                .flex()
                .flex_col()
                .gap(px(space.xs));
            let heading = |text: &'static str, width: f32| div().w(px(width)).child(Text::caption(text));
            list = list.child(
                div()
                    .flex()
                    .gap(px(space.xs))
                    .px(px(space.xs))
                    .child(heading("Name", 180.0))
                    .child(heading("Type", 140.0))
                    .child(heading("Default", 130.0))
                    .child(Text::caption("Key and Not Null")),
            );
            let ro = st.read_only || st.loading;
            let (can_reorder, last) = (st.can_reorder(), st.columns.len().saturating_sub(1));
            for (ix, row) in st.columns.iter().enumerate() {
                let is_drop = row.col.marked_for_drop;
                let st_null = st_entity.clone();
                let st_pk = st_entity.clone();
                let st_drop = st_entity.clone();
                list = list.child(
                    div()
                        .id(("struct-col-row", ix))
                        .flex()
                        .items_center()
                        .gap(px(space.xs))
                        .p(px(space.xs))
                        .rounded(px(tokens.geometry.radius_md))
                        .bg(if is_drop { c.danger.subtle } else { c.surface }.hsla())
                        .border_1()
                        .border_color(c.border.hsla())
                        .child(div().w(px(180.0)).child(control_sized(
                            Input::new(&row.name_input).disabled(ro),
                            ControlSize::Small,
                            cx,
                        )))
                        .child(div().w(px(140.0)).child(control_sized(
                            Input::new(&row.type_input).disabled(ro),
                            ControlSize::Small,
                            cx,
                        )))
                        .child(div().w(px(130.0)).child(control_sized(
                            Input::new(&row.default_input).disabled(ro),
                            ControlSize::Small,
                            cx,
                        )))
                        .child(disabled_dim(
                            ro,
                            Button::new(("col-pk", ix), "PK")
                                .small()
                                .disabled(ro)
                                .when_else(row.col.is_primary_key, |b| b.primary(), |b| b.ghost())
                                .on_click(move |_, window, cx| {
                                    st_pk.update(cx, |s, cx| {
                                        if let Some(r) = s.columns.get_mut(ix) {
                                            r.col.is_primary_key = !r.col.is_primary_key;
                                        }
                                        s.recompute_preview(window, cx);
                                    });
                                }),
                        ))
                        .child(disabled_dim(
                            ro,
                            Button::new(("col-null", ix), if row.col.is_nullable { "NULL" } else { "NOT NULL" })
                                .small()
                                .disabled(ro)
                                .when_else(!row.col.is_nullable, |b| b.tonal(), |b| b.ghost())
                                .on_click(move |_, window, cx| {
                                    st_null.update(cx, |s, cx| {
                                        if let Some(r) = s.columns.get_mut(ix) {
                                            r.col.is_nullable = !r.col.is_nullable;
                                        }
                                        s.recompute_preview(window, cx);
                                    });
                                }),
                        ))
                        .when(can_reorder, |d| {
                            let step = |id, icon, label, down: bool| {
                                let st_move = st_entity.clone();
                                let disabled = ro || (down && ix == last) || (!down && ix == 0);
                                disabled_dim(
                                    disabled,
                                    IconButton::new((id, ix), icon, label)
                                        .small()
                                        .variant(ButtonVariant::Ghost)
                                        .disabled(disabled)
                                        .on_click(move |_, window, cx| {
                                            st_move.update(cx, |s, cx| s.move_column(ix, down, window, cx));
                                        }),
                                )
                            };
                            d.child(step("col-up", IconName::ChevronUp, "Move Up", false)).child(step(
                                "col-down",
                                IconName::ChevronDown,
                                "Move Down",
                                true,
                            ))
                        })
                        .child(disabled_dim(
                            ro,
                            IconButton::new(("col-drop", ix), IconName::Trash, "Mark drop column")
                                .small()
                                .variant(ButtonVariant::Ghost)
                                .disabled(ro)
                                .selected(is_drop)
                                .on_click(move |_, window, cx| {
                                    st_drop.update(cx, |s, cx| {
                                        if let Some(r) = s.columns.get_mut(ix) {
                                            r.col.marked_for_drop = !r.col.marked_for_drop;
                                        }
                                        s.recompute_preview(window, cx);
                                    });
                                }),
                        )),
                );
            }
            list.into_any_element()
        }
        1 => render_indexes(st_entity, cx),
        2 => render_foreign_keys(st_entity, cx),
        3 => render_triggers(st_entity, cx),
        4 => render_constraints(st_entity, cx),
        _ => div().size_full().p(px(space.md)).child(CodeEditor::new(&st.preview_editor)).into_any_element(),
    };

    div()
        .id("table-structure-root")
        .size_full()
        .flex()
        .flex_col()
        .bg(pal.content_bg.hsla())
        .child(header)
        .when_some(st.unread.clone(), |d, unread| {
            d.child(div().p(px(space.xs)).child(Banner::new(Status::Warning, unread)))
        })
        .when(!st.warnings.is_empty(), |d| {
            d.child(div().p(px(space.xs)).child(Banner::new(Status::Warning, st.warnings.join(" "))))
        })
        .child(div().flex_1().min_h_0().flex().flex_col().child(body))
        .into_any_element()
}

/// One line of the index and foreign key lists; `dropped` is drawn as pending removal.
fn key_row(id: impl Into<ElementId>, dropped: bool, cx: &App) -> gpui_kit::Stateful<gpui_kit::Div> {
    let tokens = cx.prism().tokens();
    let c = tokens.colors;
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(tokens.spacing.xs))
        .p(px(tokens.spacing.xs))
        .rounded(px(tokens.geometry.radius_md))
        .bg(if dropped { c.danger.subtle } else { c.surface }.hsla())
        .border_1()
        .border_color(c.border.hsla())
}

fn key_field(input: &Entity<InputState>, width: f32, cx: &App) -> impl IntoElement {
    div().w(px(width)).child(control_sized(Input::new(input), ControlSize::Small, cx))
}

fn key_text(text: impl Into<SharedString>, width: f32) -> impl IntoElement {
    // Gives way in a narrow window, so that the buttons after it stay in the row.
    div().w(px(width)).min_w_0().overflow_hidden().child(Text::new(text.into()).truncate())
}

/// Takes the rest of the row, so that the buttons after it line up at the right.
fn key_rest(text: impl Into<SharedString>) -> impl IntoElement {
    div().flex_1().min_w_0().overflow_hidden().child(Text::new(text.into()).truncate())
}

fn key_list(id: &'static str, hint: &'static str, cx: &App) -> gpui_kit::Stateful<gpui_kit::Div> {
    let space = cx.prism().tokens().spacing;
    div().id(id).flex_1().min_h_0().p(px(space.md)).flex().flex_col().gap(px(space.xs)).child(Text::caption(hint))
}

fn drop_button(
    id: (&'static str, usize),
    dropped: bool,
    disabled: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    disabled_dim(
        disabled,
        IconButton::new(id, IconName::Trash, if dropped { "Keep" } else { "Drop" })
            .small()
            .variant(ButtonVariant::Ghost)
            .disabled(disabled)
            .selected(dropped)
            .on_click(move |_, window, cx| on_click(window, cx)),
    )
}

fn edit_button(
    id: (&'static str, usize),
    disabled: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    disabled_dim(
        disabled,
        IconButton::new(id, IconName::Pencil, "Edit")
            .small()
            .variant(ButtonVariant::Ghost)
            .disabled(disabled)
            .on_click(move |_, window, cx| on_click(window, cx)),
    )
}

fn render_indexes(st_entity: &Entity<TableStructureState>, cx: &App) -> AnyElement {
    let st = st_entity.read(cx);
    let hint = "Separate several columns with commas. The primary key is set on the Fields tab.";
    let mut list = key_list("struct-indexes", hint, cx);
    let edited: HashSet<_> = st.new_indexes.iter().filter_map(IndexDraft::original_name).collect();
    for (ix, index) in st.indexes.iter().enumerate() {
        if edited.contains(index.name.as_str()) {
            continue;
        }
        let dropped = st.dropped_indexes.contains(&index.name);
        let kind = match (index.is_primary, index.is_unique) {
            (true, _) => "PRIMARY",
            (false, true) => "UNIQUE",
            _ => index.index_type.as_deref().unwrap_or("INDEX"),
        };
        let (st_entity, name) = (st_entity.clone(), index.name.clone());
        let (on_edit, edited_name) = (st_entity.clone(), index.name.clone());
        list = list.child(
            key_row(("index-row", ix), dropped, cx)
                .child(key_text(index.name.clone(), 240.0))
                .child(key_text(index.columns.join(", "), 260.0))
                .child(key_text(kind.to_string(), 90.0))
                .child(edit_button(
                    ("index-edit", ix),
                    st.read_only || st.not_editable || !index_is_editable(index),
                    move |window, cx| on_edit.update(cx, |s, cx| s.edit_index(&edited_name, window, cx)),
                ))
                .child(drop_button(
                    ("index-drop", ix),
                    dropped,
                    st.read_only || index.is_primary,
                    move |window, cx| {
                        st_entity.update(cx, |s, cx| {
                            if !s.dropped_indexes.remove(&name) {
                                s.dropped_indexes.insert(name.clone());
                            }
                            s.recompute_preview(window, cx);
                        });
                    },
                )),
        );
    }
    for (ix, draft) in st.new_indexes.iter().enumerate() {
        let (on_unique, on_remove) = (st_entity.clone(), st_entity.clone());
        list = list.child(
            key_row(("new-index-row", ix), false, cx)
                .child(key_field(&draft.name, 240.0, cx))
                .child(key_field(&draft.columns, 260.0, cx))
                .child(
                    Button::new(("new-index-unique", ix), "UNIQUE")
                        .small()
                        .when_else(draft.unique, |b| b.primary(), |b| b.ghost())
                        .on_click(move |_, window, cx| {
                            on_unique.update(cx, |s, cx| {
                                if let Some(draft) = s.new_indexes.get_mut(ix) {
                                    draft.unique = !draft.unique;
                                }
                                s.recompute_preview(window, cx);
                            });
                        }),
                )
                .child(drop_button(("new-index-remove", ix), false, false, move |window, cx| {
                    on_remove.update(cx, |s, cx| {
                        s.new_indexes.remove(ix);
                        s.recompute_preview(window, cx);
                    });
                })),
        );
    }
    list.overflow_y_scrollbar().into_any_element()
}

fn render_foreign_keys(st_entity: &Entity<TableStructureState>, cx: &App) -> AnyElement {
    let st = st_entity.read(cx);
    let hint = "Name, columns, referenced schema, table and columns. Separate several columns with commas.";
    let mut list = key_list("struct-fks", hint, cx);
    let edited: HashSet<_> = st.new_foreign_keys.iter().filter_map(ForeignKeyDraft::original_name).collect();
    for (ix, key) in foreign_key_groups(&st.foreign_keys).into_iter().enumerate() {
        if edited.contains(key.name.as_str()) {
            continue;
        }
        let dropped = st.dropped_foreign_keys.contains(&key.name);
        let table = if key.ref_schema.is_empty() {
            key.ref_table.clone()
        } else {
            format!("{}.{}", key.ref_schema, key.ref_table)
        };
        let (st_entity, name) = (st_entity.clone(), key.name.clone());
        let (on_edit, edited_name) = (st_entity.clone(), key.name.clone());
        list = list.child(
            key_row(("fk-row", ix), dropped, cx)
                .child(key_text(key.name.clone(), 200.0))
                .child(key_text(key.column.clone(), 150.0))
                .child(key_text(format!("→ {table} ({})", key.ref_column), 260.0))
                .child(key_text(format!("ON DELETE {}", or_no_action(&key.on_delete)), 160.0))
                .child(edit_button(
                    ("fk-edit", ix),
                    st.read_only || st.not_editable || !foreign_key_is_editable(&key),
                    move |window, cx| on_edit.update(cx, |s, cx| s.edit_foreign_key(&edited_name, window, cx)),
                ))
                .child(drop_button(("fk-drop", ix), dropped, st.read_only, move |window, cx| {
                    st_entity.update(cx, |s, cx| {
                        if !s.dropped_foreign_keys.remove(&name) {
                            s.dropped_foreign_keys.insert(name.clone());
                        }
                        s.recompute_preview(window, cx);
                    });
                })),
        );
    }
    for (ix, draft) in st.new_foreign_keys.iter().enumerate() {
        let (on_action, on_remove) = (st_entity.clone(), st_entity.clone());
        list = list.child(
            key_row(("new-fk-row", ix), false, cx)
                .child(key_field(&draft.name, 190.0, cx))
                .child(key_field(&draft.columns, 120.0, cx))
                .child(key_field(&draft.ref_schema, 100.0, cx))
                .child(key_field(&draft.ref_table, 130.0, cx))
                .child(key_field(&draft.ref_columns, 110.0, cx))
                .child(
                    Button::new(("new-fk-delete", ix), format!("ON DELETE {}", or_no_action(&draft.on_delete)))
                        .small()
                        .outline()
                        .on_click(move |_, window, cx| {
                            on_action.update(cx, |s, cx| {
                                if let Some(draft) = s.new_foreign_keys.get_mut(ix) {
                                    draft.next_action();
                                }
                                s.recompute_preview(window, cx);
                            });
                        }),
                )
                .child(drop_button(("new-fk-remove", ix), false, false, move |window, cx| {
                    on_remove.update(cx, |s, cx| {
                        s.new_foreign_keys.remove(ix);
                        s.recompute_preview(window, cx);
                    });
                })),
        );
    }
    list.overflow_y_scrollbar().into_any_element()
}

/// Checks can be changed here; the other constraints have tabs of their own.
fn render_constraints(st_entity: &Entity<TableStructureState>, cx: &App) -> AnyElement {
    let st = st_entity.read(cx);
    if st.constraints.is_empty() && st.new_checks.is_empty() {
        return div().flex_1().child(EmptyState::new(IconName::Layers, "No constraints")).into_any_element();
    }
    let can_change = supports_check_constraint_changes(st.db_type);
    let hint = if can_change {
        "Checks are changed here, keys and unique constraints on their own tabs."
    } else {
        "Checks of this database cannot be changed here."
    };
    let mut list = key_list("struct-constraints", hint, cx);
    let edited: HashSet<_> = st.new_checks.iter().filter_map(CheckDraft::original_name).collect();
    for (ix, constraint) in st.constraints.iter().enumerate() {
        if edited.contains(constraint.name.as_str()) && is_check(constraint) {
            continue;
        }
        let dropped = is_check(constraint) && st.dropped_checks.contains(&constraint.name);
        let detail = if constraint.definition.is_empty() {
            constraint.columns.join(", ")
        } else {
            constraint.definition.clone()
        };
        let detail = if constraint.enabled == Some(false) { format!("{detail} (disabled)") } else { detail };
        let locked = st.read_only || !can_change;
        let mut row = key_row(("constraint-row", ix), dropped, cx)
            .child(key_text(constraint.name.clone(), 220.0))
            .child(key_text(constraint.constraint_type.clone(), 100.0))
            .child(key_rest(detail));
        if is_check(constraint) {
            let (on_edit, on_drop) = (st_entity.clone(), st_entity.clone());
            let (edited_name, name) = (constraint.name.clone(), constraint.name.clone());
            row = row
                .child(edit_button(
                    ("check-edit", ix),
                    locked || st.not_editable || !check_is_editable(constraint),
                    move |window, cx| on_edit.update(cx, |s, cx| s.edit_check(&edited_name, window, cx)),
                ))
                .child(drop_button(("check-drop", ix), dropped, locked, move |window, cx| {
                    on_drop.update(cx, |s, cx| {
                        if !s.dropped_checks.remove(&name) {
                            s.dropped_checks.insert(name.clone());
                        }
                        s.recompute_preview(window, cx);
                    });
                }));
        }
        list = list.child(row);
    }
    for (ix, draft) in st.new_checks.iter().enumerate() {
        let on_remove = st_entity.clone();
        list = list.child(
            key_row(("new-check-row", ix), false, cx)
                .child(key_field(&draft.name, 220.0, cx))
                .child(div().flex_1().min_w_0().child(control_sized(
                    Input::new(&draft.expression),
                    ControlSize::Small,
                    cx,
                )))
                .when(!draft.suffix.is_empty(), |d| d.child(Text::caption(draft.suffix.clone())))
                .child(drop_button(("new-check-remove", ix), false, false, move |window, cx| {
                    on_remove.update(cx, |s, cx| {
                        s.new_checks.remove(ix);
                        s.recompute_preview(window, cx);
                    });
                })),
        );
    }
    list.overflow_y_scrollbar().into_any_element()
}

fn render_triggers(st_entity: &Entity<TableStructureState>, cx: &App) -> AnyElement {
    let st = st_entity.read(cx);
    let can_change = supports_trigger_changes(st.db_type);
    if st.triggers.is_empty() && st.new_triggers.is_empty() {
        return div().flex_1().child(EmptyState::new(IconName::Layers, "No triggers")).into_any_element();
    }
    let hint = match st.db_type {
        DatabaseType::Postgres => "Edit the complete definition. State, comment and extensions are kept.",
        DatabaseType::Mysql => {
            "Name, timing and event, then the statement that runs. Definer, SQL mode and order are kept."
        }
        _ if can_change => "A trigger can be dropped, enabled or disabled here. Its definition is changed in a query.",
        _ => "Triggers of this database are changed in a query.",
    };
    let mut list = key_list("struct-triggers", hint, cx);
    let edited: HashSet<_> = st.new_triggers.iter().filter_map(TriggerDraft::original_name).collect();
    let locked = st.read_only || !can_change;
    for (ix, trigger) in st.triggers.iter().enumerate() {
        if edited.contains(trigger.name.as_str()) {
            continue;
        }
        let dropped = st.dropped_triggers.contains(&trigger.name);
        let state = if trigger.enabled == Some(false) { " (disabled)" } else { "" };
        // Nothing of it can be changed: neither its definition nor its state.
        let stateless = trigger.enabled.is_none() && st.db_type != DatabaseType::Mysql;
        let (on_edit, on_drop) = (st_entity.clone(), st_entity.clone());
        let (edited_name, name) = (trigger.name.clone(), trigger.name.clone());
        list = list.child(
            key_row(("trigger-row", ix), dropped, cx)
                .child(key_text(trigger.name.clone(), 220.0))
                .child(key_rest(format!("{} {}{state}", trigger.timing, trigger.event)))
                .child(edit_button(("trigger-edit", ix), locked || st.not_editable || stateless, move |window, cx| {
                    on_edit.update(cx, |s, cx| s.edit_trigger(&edited_name, window, cx))
                }))
                .child(drop_button(("trigger-drop", ix), dropped, locked, move |window, cx| {
                    on_drop.update(cx, |s, cx| {
                        if !s.dropped_triggers.remove(&name) {
                            s.dropped_triggers.insert(name.clone());
                        }
                        s.recompute_preview(window, cx);
                    });
                })),
        );
    }
    for (ix, draft) in st.new_triggers.iter().enumerate() {
        let (on_enabled, on_remove) = (st_entity.clone(), st_entity.clone());
        let row = key_row(("new-trigger-row", ix), false, cx);
        let row = match (draft.form, draft.original_name()) {
            (TriggerForm::Fields, _) => row
                .child(key_field(&draft.name, 220.0, cx))
                .child(key_field(&draft.timing, 130.0, cx))
                .child(key_field(&draft.event, 170.0, cx)),
            (_, name) => row.child(key_rest(name.unwrap_or("New trigger").to_string())),
        };
        list = list
            .child(
                row.when_some(draft.enabled, |row, enabled| {
                    let label = if enabled { "Enabled" } else { "Disabled" };
                    row.child(Button::new(("new-trigger-enabled", ix), label).small().outline().on_click(
                        move |_, window, cx| {
                            on_enabled.update(cx, |s, cx| {
                                if let Some(draft) = s.new_triggers.get_mut(ix) {
                                    draft.enabled = Some(!enabled);
                                }
                                s.recompute_preview(window, cx);
                            });
                        },
                    ))
                })
                .child(drop_button(("new-trigger-remove", ix), false, false, move |window, cx| {
                    on_remove.update(cx, |s, cx| {
                        s.new_triggers.remove(ix);
                        s.recompute_preview(window, cx);
                    });
                })),
            )
            .when(draft.form != TriggerForm::State, |list| {
                list.child(div().h(px(160.0)).flex_shrink_0().child(CodeEditor::new(&draft.body)))
            });
    }
    list.overflow_y_scrollbar().into_any_element()
}
