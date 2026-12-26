//! Triggers in the table designer. The engine decides what a change needs and refuses what it cannot keep.

use dbx_core::types::TableTrigger;
use dbx_sql::table_structure_sql::{TriggerChange, build_trigger_change};
use dbx_types::models::connection::DatabaseType;
use gpui_kit::component::input::{EditorState, InputEvent, InputState};
use gpui_kit::{App, Context, Entity, Subscription, Window};

use super::TableStructureState;
use super::key_drafts::{field, text};

/// How the designer edits a trigger.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TriggerForm {
    /// The whole `CREATE TRIGGER` as text.
    Definition,
    /// Name, timing, event and body.
    Fields,
    /// Only whether it is enabled.
    State,
}

/// A new trigger, or a change to an existing one.
pub struct TriggerDraft {
    original: Option<TableTrigger>,
    pub form: TriggerForm,
    pub name: Entity<InputState>,
    pub timing: Entity<InputState>,
    pub event: Entity<InputState>,
    pub body: Entity<EditorState>,
    /// `None` where the database does not say whether a trigger is enabled.
    pub enabled: Option<bool>,
    _subs: [Subscription; 4],
}

impl TriggerDraft {
    pub fn new(
        db_type: DatabaseType,
        (schema, table): (&str, &str),
        number: usize,
        window: &mut Window,
        cx: &mut Context<TableStructureState>,
    ) -> Self {
        let name = format!("trg_{table}_{number}");
        let (form, source) = if db_type == DatabaseType::Postgres {
            let quote = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
            let table = format!("{}.{}", quote(schema), quote(table));
            let source = format!(
                "CREATE TRIGGER {}\n  AFTER INSERT ON {table}\n  FOR EACH ROW\n  EXECUTE FUNCTION function_name();",
                quote(&name)
            );
            (TriggerForm::Definition, source)
        } else {
            (TriggerForm::Fields, "BEGIN\n  \nEND".to_string())
        };
        let start = TableTrigger { name, timing: "AFTER".into(), event: "INSERT".into(), source, ..Default::default() };
        Self::of(None, start, form, window, cx)
    }

    /// Starts changing `trigger`.
    pub fn edit(
        db_type: DatabaseType,
        trigger: &TableTrigger,
        window: &mut Window,
        cx: &mut Context<TableStructureState>,
    ) -> Self {
        let form = match db_type {
            DatabaseType::Postgres => TriggerForm::Definition,
            DatabaseType::Mysql => TriggerForm::Fields,
            _ => TriggerForm::State,
        };
        Self::of(Some(trigger.clone()), trigger.clone(), form, window, cx)
    }

    fn of(
        original: Option<TableTrigger>,
        start: TableTrigger,
        form: TriggerForm,
        window: &mut Window,
        cx: &mut Context<TableStructureState>,
    ) -> Self {
        let (name, a) = field(start.name, "Name", window, cx);
        let (timing, b) = field(start.timing, "BEFORE or AFTER", window, cx);
        let (event, c) = field(start.event, "INSERT, UPDATE or DELETE", window, cx);
        let body = crate::theme::code_editor_no_fold("sql", start.source, window, cx);
        let d = cx.subscribe_in(&body, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.recompute_preview(window, cx);
            }
        });
        Self { original, form, enabled: start.enabled, name, timing, event, body, _subs: [a, b, c, d] }
    }

    /// The name of the existing trigger this changes.
    pub fn original_name(&self) -> Option<&str> {
        self.original.as_ref().map(|original| original.name.as_str())
    }

    pub fn change(&self, cx: &App) -> TriggerChange {
        let mut target = TableTrigger { enabled: self.enabled, ..self.original.clone().unwrap_or_default() };
        if self.form != TriggerForm::State {
            target.source = self.body.read(cx).value().to_string();
        }
        if self.form == TriggerForm::Fields {
            target.name = text(&self.name, cx);
            target.timing = text(&self.timing, cx);
            target.event = text(&self.event, cx);
        }
        TriggerChange { original: self.original.clone(), target: Some(target) }
    }
}

fn plans(db_type: DatabaseType, change: TriggerChange) -> bool {
    build_trigger_change(db_type, "", "t", &change).is_ok_and(|plan| !plan.statements().is_empty())
}

fn any_trigger() -> Option<TableTrigger> {
    let source = "CREATE TRIGGER t AFTER INSERT ON t EXECUTE FUNCTION f()".into();
    Some(TableTrigger {
        name: "t".into(),
        timing: "AFTER".into(),
        event: "INSERT".into(),
        source,
        ..Default::default()
    })
}

/// Whether the designer can drop a trigger of this database, and change what the engine can keep.
pub fn supports_trigger_changes(db_type: DatabaseType) -> bool {
    plans(db_type, TriggerChange { original: any_trigger(), target: None })
}

pub fn supports_new_triggers(db_type: DatabaseType) -> bool {
    plans(db_type, TriggerChange { original: None, target: any_trigger() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_designer_offers_what_the_engine_can_do() {
        use DatabaseType::*;
        for db_type in [Mysql, Postgres, SqlServer] {
            assert!(supports_trigger_changes(db_type) && supports_new_triggers(db_type), "{db_type:?}");
        }
        assert!(supports_trigger_changes(Oracle) && !supports_new_triggers(Oracle));
        assert!(!supports_trigger_changes(Sqlite) && !supports_new_triggers(Sqlite));
    }
}
