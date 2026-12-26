mod column_draft;
pub mod data_compare;
pub mod diff;
mod key_drafts;
pub mod structure;
mod trigger_drafts;

pub use column_draft::column_draft;
pub use data_compare::{DataCompareCallbacks, DataCompareState, render_data_compare_view};
pub use diff::{SchemaDiffCallbacks, SchemaDiffState, render_schema_diff_view};
pub use key_drafts::{
    IndexDraft, changed_index, checked_foreign_key, foreign_key_groups, planned_existing, planned_index,
};
pub use structure::{
    TableStructureCallbacks, TableStructureState, plan_column_changes, plan_table_changes, render_table_structure_view,
    unread_parts,
};
pub use trigger_drafts::{TriggerDraft, plan_trigger_change, planned_trigger, supports_trigger_changes, trigger_info};
