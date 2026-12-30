use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::app::parameters::QueryParameters;
use crate::features::data_grid::GridLayout;
use crate::i18n::Locale;
use crate::theme::ThemePreference;
use crate::update::UpdatePreferences;

pub const WORKSPACE_SESSION_KEY: &str = "thoptera.workspace_session.v1";
/// Key used while the product was named Coimmand; read once when no newer session exists.
pub const LEGACY_WORKSPACE_SESSION_KEY: &str = "coimmand.workspace_session.v1";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SafetyPreferences {
    pub confirm_high_risk_sql: bool,
    pub confirm_production_writes: bool,
}

impl Default for SafetyPreferences {
    fn default() -> Self {
        Self { confirm_high_risk_sql: true, confirm_production_writes: true }
    }
}

impl SafetyPreferences {
    pub fn requires_confirmation(&self, is_production: bool, is_write: bool) -> bool {
        is_write && is_production && self.confirm_production_writes
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SavedTab {
    pub kind: String,
    pub title: String,
    pub connection_id: Option<String>,
    pub database: Option<String>,
    pub schema: Option<String>,
    pub table: Option<String>,
    pub sql: Option<String>,
    /// The text of a query is kept nowhere else.
    pub unsaved: bool,
    /// The saved query it shows.
    pub saved_id: Option<String>,
    pub parameters: Option<QueryParameters>,
}

impl Default for SavedTab {
    fn default() -> Self {
        Self {
            kind: "query".to_string(),
            title: "Query".to_string(),
            connection_id: None,
            database: None,
            schema: None,
            table: None,
            sql: None,
            unsaved: false,
            saved_id: None,
            parameters: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WorkspaceSession {
    pub sidebar_collapsed: bool,
    pub sidebar_width: f32,
    pub right_dock_width: f32,
    pub inspector_open: bool,
    pub active_connection_id: Option<String>,
    pub active_database: Option<String>,
    pub active_tab: usize,
    pub tabs: Vec<SavedTab>,
    pub favorites: Vec<String>,
    pub recent_connections: Vec<String>,
    pub groups: Vec<ConnectionGroupEntry>,
    pub theme: ThemePreference,
    pub locale: Locale,
    pub safety: SafetyPreferences,
    pub grid_column_widths: HashMap<String, HashMap<String, f32>>,
    /// Order, visibility and frozen columns of each table.
    #[serde(default)]
    pub grid_layouts: HashMap<String, GridLayout>,
    /// What saved queries say about their parameters, by the identifier of the query.
    #[serde(default)]
    pub query_parameters: HashMap<String, QueryParameters>,
    pub default_page_size: usize,
    pub snippets: Vec<Snippet>,
    pub updates: UpdatePreferences,
}

/// A piece of SQL that the user keeps for later.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Snippet {
    pub name: String,
    pub sql: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectionGroupEntry {
    pub id: String,
    pub name: String,
    pub connection_ids: Vec<String>,
}

impl Default for WorkspaceSession {
    fn default() -> Self {
        Self {
            sidebar_collapsed: false,
            sidebar_width: 248.0,
            right_dock_width: 360.0,
            inspector_open: false,
            active_connection_id: None,
            active_database: None,
            active_tab: 0,
            tabs: Vec::new(),
            favorites: Vec::new(),
            recent_connections: Vec::new(),
            groups: Vec::new(),
            theme: ThemePreference::default(),
            locale: Locale::default(),
            safety: SafetyPreferences::default(),
            grid_column_widths: HashMap::new(),
            grid_layouts: HashMap::new(),
            query_parameters: HashMap::new(),
            default_page_size: 200,
            snippets: Vec::new(),
            updates: UpdatePreferences::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safety_preferences_enable_confirmation_by_default() {
        let prefs = SafetyPreferences::default();
        assert!(prefs.confirm_high_risk_sql);
        assert!(prefs.confirm_production_writes);
        assert!(prefs.requires_confirmation(true, true));
        assert!(!prefs.requires_confirmation(true, false));
        assert!(!prefs.requires_confirmation(false, true));
    }
}
