//! Indexes, foreign keys and checks as the DBX structure planner edits them.
//!
//! A changed index or key keeps the attributes that have no field here (filter, included
//! columns, operator classes, ...). What the catalog summary itself leaves out is named in
//! [`LOST_BY_INDEX_EDIT`] and [`LOST_BY_KEY_EDIT`], so the user sees it before saving.

use dbx_core::db::{ConstraintInfo, ForeignKeyInfo, IndexInfo};
use dbx_sql::table_structure_sql as planner;
use dbx_sql::table_structure_sql::{
    CheckCondition, CheckConstraintChange, CheckConstraintDraft, EditableStructureForeignKey, EditableStructureIndex,
    parse_check_condition,
};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{App, Context, Entity, Subscription, Window};
use prism_ui::prelude::*;
use uuid::Uuid;

use super::TableStructureState;

/// The planner writes no other action, so a key with another one cannot be changed here.
const ACTIONS: [&str; 4] = ["", "CASCADE", "SET NULL", "RESTRICT"];

pub const LOST_BY_INDEX_EDIT: &str = "A changed index is created again. A sort direction, storage \
    option or tablespace that the list does not show is not kept; compare with the SQL of the table.";
pub const LOST_BY_KEY_EDIT: &str = "A changed foreign key is created again and checks every row. MATCH, \
    DEFERRABLE, NOT VALID and a disabled state are not kept.";
pub const KEY_EDIT_IS_TWO_STEPS: &str = "This database cannot undo the first step: if it refuses the new \
    foreign key, the table is left without the old one.";

pub const CHECK_EDIT_IS_TWO_STEPS: &str = "This database cannot undo the first step: if a check keeps its name \
    and its new condition is refused, the table is left without it.";

/// The action as it is shown and compared; no action is the same as `NO ACTION`.
pub fn or_no_action(action: &str) -> &str {
    if action.is_empty() { "NO ACTION" } else { action }
}

pub(super) fn field(
    value: String,
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<TableStructureState>,
) -> (Entity<InputState>, Subscription) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value));
    let sub = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
        if matches!(event, InputEvent::Change) {
            this.recompute_preview(window, cx);
        }
    });
    (input, sub)
}

pub(super) fn text(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().trim().to_string()
}

fn names(list: &str) -> Vec<String> {
    list.split(',').map(|name| name.trim().to_string()).filter(|name| !name.is_empty()).collect()
}

/// A new index, or a change to an existing one.
pub struct IndexDraft {
    base: EditableStructureIndex,
    pub name: Entity<InputState>,
    pub columns: Entity<InputState>,
    pub unique: bool,
    _subs: [Subscription; 2],
}

impl IndexDraft {
    pub fn new(table: &str, number: usize, window: &mut Window, cx: &mut Context<TableStructureState>) -> Self {
        Self::of(planned_index(Uuid::new_v4().to_string(), format!("idx_{table}_{number}"), "", false), window, cx)
    }

    /// Starts changing `index`.
    pub fn edit(index: &IndexInfo, window: &mut Window, cx: &mut Context<TableStructureState>) -> Self {
        Self::of(planned_existing(index), window, cx)
    }

    fn of(base: EditableStructureIndex, window: &mut Window, cx: &mut Context<TableStructureState>) -> Self {
        let (name, name_sub) = field(base.name.clone(), "Name", window, cx);
        let (columns, columns_sub) = field(base.columns.join(", "), "Columns", window, cx);
        Self { unique: base.is_unique, base, name, columns, _subs: [name_sub, columns_sub] }
    }

    /// The name of the existing index this changes.
    pub fn original_name(&self) -> Option<&str> {
        self.base.original.as_ref().map(|original| original.name.as_str())
    }

    /// The change, or the reason why it cannot be planned yet. The planner itself would
    /// drop an existing index even when its replacement has no columns.
    pub fn plan(&self, cx: &App) -> Result<EditableStructureIndex, String> {
        changed_index(&self.base, text(&self.name, cx), &text(&self.columns, cx), self.unique)
    }

    /// The change that drops `index`.
    pub fn drop_existing(index: &IndexInfo) -> EditableStructureIndex {
        EditableStructureIndex { marked_for_drop: true, ..planned_existing(index) }
    }
}

/// Whether the designer can change `index`. The index behind a constraint belongs to it.
pub fn index_is_editable(index: &IndexInfo) -> bool {
    !index.is_primary && !index.constraint_backed
}

/// `index` as the planner sees it, unchanged.
pub fn planned_existing(index: &IndexInfo) -> EditableStructureIndex {
    // Both types describe the same catalog row under the same field names.
    let original: Option<planner::IndexInfo> =
        serde_json::to_value(index).ok().and_then(|value| serde_json::from_value(value).ok());
    EditableStructureIndex {
        columns: index.columns.clone(),
        is_primary: index.is_primary,
        filter: index.filter.clone().unwrap_or_default(),
        index_type: index.index_type.clone().unwrap_or_default(),
        included_columns: index.included_columns.clone().unwrap_or_default(),
        comment: index.comment.clone().unwrap_or_default(),
        original,
        ..planned_index(format!("existing:{}", index.name), index.name.clone(), "", index.is_unique)
    }
}

/// `base` with the values of its fields.
pub fn changed_index(
    base: &EditableStructureIndex,
    name: String,
    columns: &str,
    is_unique: bool,
) -> Result<EditableStructureIndex, String> {
    let mut changed = EditableStructureIndex { name, is_unique, ..base.clone() };
    if columns != base.columns.join(", ") {
        // An expression may hold commas of its own, which the field cannot tell apart.
        if base.columns.iter().any(|column| column.contains(',')) {
            return Err(format!(
                "The columns of index \"{}\" include an expression; change them in a query.",
                base.name
            ));
        }
        changed.columns = names(columns);
    }
    if base.original.is_some() && (changed.name.is_empty() || changed.columns.is_empty()) {
        return Err(format!("Index \"{}\" needs a name and columns; it stays as it is.", base.name));
    }
    Ok(changed)
}

/// An index over the comma-separated `columns`.
pub fn planned_index(id: String, name: String, columns: &str, is_unique: bool) -> EditableStructureIndex {
    EditableStructureIndex {
        id,
        name,
        columns: names(columns),
        is_unique,
        is_primary: false,
        filter: String::new(),
        index_type: String::new(),
        key_directions: None,
        mysql_order_context: None,
        included_columns: Vec::new(),
        column_opclasses: Vec::new(),
        comment: String::new(),
        concurrently: false,
        original: None,
        oracle_original_missing: false,
        marked_for_drop: false,
    }
}

/// A new foreign key, or a change to an existing one.
pub struct ForeignKeyDraft {
    base: EditableStructureForeignKey,
    pub name: Entity<InputState>,
    pub columns: Entity<InputState>,
    pub ref_schema: Entity<InputState>,
    pub ref_table: Entity<InputState>,
    pub ref_columns: Entity<InputState>,
    pub on_delete: String,
    _subs: [Subscription; 5],
}

impl ForeignKeyDraft {
    pub fn new(
        table: &str,
        schema: &str,
        number: usize,
        window: &mut Window,
        cx: &mut Context<TableStructureState>,
    ) -> Self {
        let base = EditableStructureForeignKey {
            id: Uuid::new_v4().to_string(),
            name: format!("fk_{table}_{number}"),
            column: String::new(),
            ref_schema: schema.to_string(),
            ref_table: String::new(),
            ref_column: String::new(),
            on_update: String::new(),
            on_delete: String::new(),
            original: None,
            marked_for_drop: false,
        };
        Self::edit(base, window, cx)
    }

    /// Starts from `base`, which is an existing key if it has an original.
    pub fn edit(base: EditableStructureForeignKey, window: &mut Window, cx: &mut Context<TableStructureState>) -> Self {
        let (name, a) = field(base.name.clone(), "Name", window, cx);
        let (columns, b) = field(base.column.clone(), "Columns", window, cx);
        let (ref_schema, c) = field(base.ref_schema.clone(), "Schema", window, cx);
        let (ref_table, d) = field(base.ref_table.clone(), "Table", window, cx);
        let (ref_columns, e) = field(base.ref_column.clone(), "Columns", window, cx);
        let on_delete = base.on_delete.clone();
        Self { base, name, columns, ref_schema, ref_table, ref_columns, on_delete, _subs: [a, b, c, d, e] }
    }

    /// The name of the existing key this changes.
    pub fn original_name(&self) -> Option<&str> {
        self.base.original.as_ref().map(|original| original.name.as_str())
    }

    pub fn next_action(&mut self) {
        let at = ACTIONS.iter().position(|action| *action == self.on_delete).unwrap_or(0);
        self.on_delete = ACTIONS[(at + 1) % ACTIONS.len()].to_string();
    }

    /// The change, or the reason why it cannot be planned yet; see [`IndexDraft::plan`].
    pub fn plan(&self, cx: &App) -> Result<EditableStructureForeignKey, String> {
        checked_foreign_key(EditableStructureForeignKey {
            name: text(&self.name, cx),
            column: text(&self.columns, cx),
            ref_schema: text(&self.ref_schema, cx),
            ref_table: text(&self.ref_table, cx),
            ref_column: text(&self.ref_columns, cx),
            on_delete: if or_no_action(&self.on_delete) == or_no_action(&self.base.on_delete) {
                self.base.on_delete.clone()
            } else {
                self.on_delete.clone()
            },
            ..self.base.clone()
        })
    }
}

/// A new check, or a change to an existing one.
pub struct CheckDraft {
    original: Option<String>,
    /// What follows the condition in the catalog, such as `NO INHERIT`. It is kept.
    pub suffix: String,
    pub name: Entity<InputState>,
    pub expression: Entity<InputState>,
    _subs: [Subscription; 2],
}

impl CheckDraft {
    pub fn new(table: &str, number: usize, window: &mut Window, cx: &mut Context<TableStructureState>) -> Self {
        Self::of(None, format!("chk_{table}_{number}"), parse_check_condition(""), window, cx)
    }

    /// Starts changing `check`.
    pub fn edit(check: &ConstraintInfo, window: &mut Window, cx: &mut Context<TableStructureState>) -> Self {
        let condition = parse_check_condition(&check.definition);
        Self::of(Some(check.name.clone()), check.name.clone(), condition, window, cx)
    }

    fn of(
        original: Option<String>,
        name: String,
        condition: CheckCondition,
        window: &mut Window,
        cx: &mut Context<TableStructureState>,
    ) -> Self {
        let (name, name_sub) = field(name, "Name", window, cx);
        let (expression, expression_sub) = field(condition.expression, "Condition, such as price > 0", window, cx);
        Self { original, suffix: condition.suffix, name, expression, _subs: [name_sub, expression_sub] }
    }

    pub fn original_name(&self) -> Option<&str> {
        self.original.as_deref()
    }

    /// The change, or `None` while a new check has no condition yet.
    pub fn plan(&self, cx: &App) -> Option<CheckConstraintChange> {
        let (name, expression) = (text(&self.name, cx), text(&self.expression, cx));
        if self.original.is_none() && expression.is_empty() {
            return None;
        }
        let condition = CheckCondition { expression, suffix: self.suffix.clone() };
        Some(CheckConstraintChange {
            original: self.original.clone(),
            target: Some(CheckConstraintDraft { name, condition }),
        })
    }
}

pub fn is_check(constraint: &ConstraintInfo) -> bool {
    constraint.constraint_type == "CHECK"
}

/// A disabled check would be enabled by replacing it.
pub fn check_is_editable(constraint: &ConstraintInfo) -> bool {
    is_check(constraint) && constraint.enabled != Some(false)
}

/// Whether the planner can write every action of `key` again.
pub fn foreign_key_is_editable(key: &EditableStructureForeignKey) -> bool {
    let known = |action: &str| {
        let action = action.to_ascii_uppercase();
        action == "NO ACTION" || ACTIONS.contains(&action.as_str())
    };
    known(&key.on_update) && known(&key.on_delete)
}

/// Refuses a change that would drop an existing key without a complete replacement.
pub fn checked_foreign_key(key: EditableStructureForeignKey) -> Result<EditableStructureForeignKey, String> {
    let (columns, ref_columns) = (names(&key.column), names(&key.ref_column));
    let complete = !key.name.is_empty() && !key.ref_table.is_empty() && !columns.is_empty();
    match &key.original {
        Some(original) if !complete || columns.len() != ref_columns.len() => Err(format!(
            "Foreign key \"{}\" needs a name, a table and as many referenced columns as columns; it stays as it is.",
            original.name
        )),
        _ => Ok(key),
    }
}

/// The catalog lists a foreign key once per column; this joins those rows.
pub fn foreign_key_groups(rows: &[ForeignKeyInfo]) -> Vec<EditableStructureForeignKey> {
    let mut keys: Vec<EditableStructureForeignKey> = Vec::new();
    for row in rows {
        if let Some(key) = keys.iter_mut().find(|key| key.name == row.name) {
            key.column = format!("{}, {}", key.column, row.column);
            key.ref_column = format!("{}, {}", key.ref_column, row.ref_column);
            continue;
        }
        keys.push(EditableStructureForeignKey {
            id: format!("existing:{}", row.name),
            name: row.name.clone(),
            column: row.column.clone(),
            ref_schema: row.ref_schema.clone().unwrap_or_default(),
            ref_table: row.ref_table.clone(),
            ref_column: row.ref_column.clone(),
            on_update: row.on_update.clone().unwrap_or_default(),
            on_delete: row.on_delete.clone().unwrap_or_default(),
            original: Some(planner::ForeignKeyInfo {
                name: row.name.clone(),
                column: row.column.clone(),
                ref_schema: row.ref_schema.clone(),
                ref_table: row.ref_table.clone(),
                ref_column: row.ref_column.clone(),
                on_update: row.on_update.clone(),
                on_delete: row.on_delete.clone(),
            }),
            marked_for_drop: false,
        });
    }
    keys
}

#[cfg(test)]
mod tests {
    use dbx_types::models::connection::DatabaseType;

    use super::*;
    use crate::features::schema::plan_table_changes;

    fn statements(indexes: Vec<EditableStructureIndex>, keys: Vec<EditableStructureForeignKey>) -> Vec<String> {
        plan_table_changes(DatabaseType::Postgres, "public", "orders", Vec::new(), indexes, keys).sql.statements
    }

    #[test]
    fn a_changed_index_keeps_what_has_no_field_and_is_never_only_dropped() {
        let index: IndexInfo = serde_json::from_value(serde_json::json!({
            "name": "open_orders", "columns": ["lower(a, b)", "id"], "is_unique": false, "is_primary": false,
            "filter": "closed IS NULL", "index_type": "btree", "included_columns": ["total"], "comment": null,
            "key_is_expression": [true, false]
        }))
        .expect("index");
        let base = planned_existing(&index);
        assert!(statements(vec![base.clone()], Vec::new()).is_empty(), "an untouched index proposes nothing");

        let renamed = changed_index(&base, "open".into(), "lower(a, b), id", true).expect("complete");
        let sql = statements(vec![renamed], Vec::new()).join("\n");
        for part in ["DROP INDEX", "UNIQUE INDEX", "\"open\"", "lower(a, b)", "(\"total\")", "closed IS NULL"] {
            assert!(sql.contains(part), "{part} is missing: {sql}");
        }
        assert!(changed_index(&base, "open".into(), "lower(a, b)", true).is_err(), "commas inside an expression");
        let plain = EditableStructureIndex { columns: vec!["id".into()], ..base };
        assert!(changed_index(&plain, "open".into(), " , ", true).is_err(), "no columns");
        assert!(changed_index(&plain, String::new(), "id", true).is_err(), "no name");
    }

    #[test]
    fn a_changed_foreign_key_is_replaced_only_when_complete() {
        let rows = ["a", "b"].map(|column| ForeignKeyInfo {
            name: "fk".into(),
            column: column.into(),
            ref_schema: Some("public".into()),
            ref_table: "parent".into(),
            ref_column: column.into(),
            on_update: Some("CASCADE".into()),
            on_delete: Some("NO ACTION".into()),
        });
        let key = foreign_key_groups(&rows).remove(0);
        assert!(foreign_key_is_editable(&key));
        assert!(!foreign_key_is_editable(&EditableStructureForeignKey {
            on_delete: "SET DEFAULT".into(),
            ..key.clone()
        }));

        let changed = EditableStructureForeignKey { on_delete: "SET NULL".into(), ..key.clone() };
        let sql = statements(Vec::new(), vec![checked_foreign_key(changed).expect("complete")]);
        assert_eq!(sql.len(), 2, "{sql:?}");
        assert!(sql[1].contains("ON DELETE SET NULL ON UPDATE CASCADE"), "{sql:?}");
        for broken in [
            EditableStructureForeignKey { ref_column: "a".into(), ..key.clone() },
            EditableStructureForeignKey { ref_table: String::new(), ..key.clone() },
            EditableStructureForeignKey { name: String::new(), ..key },
        ] {
            assert!(checked_foreign_key(broken).is_err());
        }
    }
}
