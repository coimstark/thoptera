//! Triggers as the DBX structure planner edits them: name, timing, event and body.

use dbx_core::db::TriggerInfo;
use dbx_sql::table_structure_sql::{self as planner, EditableStructureTrigger, build_table_structure_change_sql_plan};
use dbx_types::models::connection::DatabaseType;
use gpui_kit::component::input::{EditorState, InputEvent, InputState};
use gpui_kit::{App, Context, Entity, Subscription, Window};
use uuid::Uuid;

use super::TableStructureState;
use super::key_drafts::{field, text};
use super::structure::structure_options;

pub const LOST_BY_TRIGGER_EDIT: &str = "A changed trigger is created again. Its definer, its order among other \
    triggers and options that the form does not show are not kept.";
pub const TRIGGER_EDIT_IS_TWO_STEPS: &str = "This database cannot undo the first step: if it refuses the new \
    trigger, the table is left without the old one.";

/// A new trigger, or a change to an existing one.
pub struct TriggerDraft {
    base: EditableStructureTrigger,
    pub name: Entity<InputState>,
    pub timing: Entity<InputState>,
    pub event: Entity<InputState>,
    pub body: Entity<EditorState>,
    /// `None` where the database does not say whether a trigger is enabled.
    pub enabled: Option<bool>,
    _subs: [Subscription; 4],
}

impl TriggerDraft {
    pub fn new(table: &str, number: usize, window: &mut Window, cx: &mut Context<TableStructureState>) -> Self {
        let base = EditableStructureTrigger {
            id: Uuid::new_v4().to_string(),
            name: format!("trg_{table}_{number}"),
            timing: "AFTER".into(),
            event: "INSERT".into(),
            statement: "BEGIN\n  \nEND".into(),
            enabled: None,
            oracle_exact: None,
            original: None,
            marked_for_drop: false,
        };
        Self::of(base, window, cx)
    }

    /// Starts changing `trigger`.
    pub fn edit(trigger: &TriggerInfo, window: &mut Window, cx: &mut Context<TableStructureState>) -> Self {
        Self::of(planned_trigger(trigger), window, cx)
    }

    fn of(base: EditableStructureTrigger, window: &mut Window, cx: &mut Context<TableStructureState>) -> Self {
        let (name, a) = field(base.name.clone(), "Name", window, cx);
        let (timing, b) = field(base.timing.clone(), "BEFORE or AFTER", window, cx);
        let (event, c) = field(base.event.clone(), "INSERT, UPDATE or DELETE", window, cx);
        let body = crate::theme::code_editor_no_fold("sql", base.statement.clone(), window, cx);
        let d = cx.subscribe_in(&body, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.recompute_preview(window, cx);
            }
        });
        Self { enabled: base.enabled, base, name, timing, event, body, _subs: [a, b, c, d] }
    }

    /// The name of the existing trigger this changes.
    pub fn original_name(&self) -> Option<&str> {
        self.base.original.as_ref().map(|original| original.name.as_str())
    }

    pub fn plan(&self, cx: &App) -> EditableStructureTrigger {
        EditableStructureTrigger {
            name: text(&self.name, cx),
            timing: text(&self.timing, cx),
            event: text(&self.event, cx),
            statement: self.body.read(cx).value().to_string(),
            enabled: self.enabled,
            ..self.base.clone()
        }
    }
}

/// A trigger with nothing but its name, timing, event and body.
pub fn trigger_info(name: &str, timing: &str, event: &str, statement: String) -> TriggerInfo {
    TriggerInfo {
        name: name.into(),
        event: event.into(),
        timing: timing.into(),
        statement: Some(statement),
        level: None,
        condition: None,
        language: None,
        enabled: None,
        valid: None,
        comment: None,
        created_at: None,
        oracle_metadata: None,
    }
}

/// `trigger` as the planner sees it, unchanged.
pub fn planned_trigger(trigger: &TriggerInfo) -> EditableStructureTrigger {
    // Both types describe the same catalog row under the same field names.
    let original: Option<planner::TriggerInfo> =
        serde_json::to_value(trigger).ok().and_then(|value| serde_json::from_value(value).ok());
    EditableStructureTrigger {
        id: format!("existing:{}", trigger.name),
        name: trigger.name.clone(),
        timing: trigger.timing.clone(),
        event: trigger.event.clone(),
        statement: trigger.statement.clone().unwrap_or_default(),
        enabled: trigger.enabled,
        oracle_exact: None,
        original,
        marked_for_drop: false,
    }
}

/// The statements for one trigger, or the reason why it stays as it is. The planner drops the
/// old trigger even when it cannot write the new one, so any warning refuses the whole change.
pub fn plan_trigger_change(
    db_type: DatabaseType,
    schema: &str,
    table: &str,
    trigger: EditableStructureTrigger,
) -> Result<Vec<String>, String> {
    let name = trigger.original.as_ref().map_or(&trigger.name, |original| &original.name).clone();
    let options =
        planner::TableStructureSqlOptions { triggers: vec![trigger], ..structure_options(db_type, schema, table) };
    let plan = build_table_structure_change_sql_plan(options, None).sql;
    if plan.warnings.is_empty() {
        Ok(plan.statements)
    } else {
        Err(format!("Trigger \"{name}\" stays as it is: {}", plan.warnings.join(" ")))
    }
}

/// Whether the planner writes triggers for this database.
pub fn supports_trigger_changes(db_type: DatabaseType) -> bool {
    let drop = EditableStructureTrigger {
        marked_for_drop: true,
        ..planned_trigger(&trigger_info("t", "AFTER", "INSERT", String::new()))
    };
    plan_trigger_change(db_type, "", "t", drop).is_ok_and(|statements| !statements.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn existing(db_type: DatabaseType, change: impl Fn(&mut EditableStructureTrigger)) -> Result<Vec<String>, String> {
        let trigger = trigger_info("log", "AFTER", "INSERT", "BEGIN\n  SET @a = 1;\nEND".into());
        let mut planned = planned_trigger(&trigger);
        change(&mut planned);
        plan_trigger_change(db_type, "", "orders", planned)
    }

    #[test]
    fn a_trigger_is_replaced_only_by_a_complete_one() {
        let mysql = DatabaseType::Mysql;
        assert_eq!(existing(mysql, |_| {}), Ok(Vec::new()), "an untouched trigger proposes nothing");
        let sql = existing(mysql, |t| t.timing = "BEFORE".into()).expect("complete");
        assert_eq!(sql[0], "DROP TRIGGER `log`;");
        assert!(sql[1].starts_with("CREATE TRIGGER `log` BEFORE INSERT ON `orders` FOR EACH ROW"), "{sql:?}");
        assert!(existing(mysql, |t| t.statement = " ".into()).is_err(), "no body");
        assert!(existing(mysql, |t| t.name = String::new()).is_err(), "no name");
        assert!(existing(mysql, |t| t.event = "TRUNCATE".into()).is_err(), "an event MySQL does not have");
        assert_eq!(existing(mysql, |t| t.marked_for_drop = true), Ok(vec!["DROP TRIGGER `log`;".into()]));
    }

    #[test]
    fn only_databases_the_planner_knows_offer_the_form() {
        for db_type in [DatabaseType::Mysql, DatabaseType::SqlServer, DatabaseType::Oracle] {
            assert!(supports_trigger_changes(db_type), "{db_type:?}");
        }
        for db_type in [DatabaseType::Postgres, DatabaseType::Sqlite] {
            assert!(!supports_trigger_changes(db_type), "{db_type:?}");
        }
    }
}
