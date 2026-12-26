use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, RwLock};

use anyhow::Result;
use dbx_types::models::connection::DatabaseType;
use gpui_kit::component::input::{CompletionProvider, Rope};
use gpui_kit::{App, Task, Window};
use lsp_types::{CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse};

#[derive(Clone, Debug, Default)]
pub struct CompletionCatalog {
    pub tables: Vec<(String, String)>, // (table_name, schema_or_kind)
    pub columns_by_table: HashMap<String, Vec<(String, String)>>, // table -> [(col, data_type)]
}

#[derive(Clone)]
pub struct SqlCompletionProvider {
    pub db_type: DatabaseType,
    pub catalog: Arc<RwLock<CompletionCatalog>>,
}

impl SqlCompletionProvider {
    pub fn new(db_type: DatabaseType, catalog: Arc<RwLock<CompletionCatalog>>) -> Self {
        Self { db_type, catalog }
    }

    pub fn suggest_from_str(&self, content: &str, offset: usize) -> Vec<CompletionItem> {
        let clamped = offset.min(content.len());
        let prefix_slice = &content[..clamped];
        let token_start = prefix_slice
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
            .map(|i| i + 1)
            .unwrap_or(0);
        let token = &prefix_slice[token_start..];
        let lower_token = token.to_ascii_lowercase();

        let catalog = self.catalog.read().ok();
        let mut items = Vec::new();
        let mut seen = BTreeSet::new();

        // Check `qualifier.prefix` for table-scoped column completion
        if let Some((qualifier, col_prefix)) = lower_token.rsplit_once('.') {
            if let Some(cat) = &catalog {
                for (table, cols) in &cat.columns_by_table {
                    if table.eq_ignore_ascii_case(qualifier) {
                        for (col, ty) in cols {
                            if (col_prefix.is_empty() || col.to_ascii_lowercase().starts_with(col_prefix))
                                && seen.insert(col.clone())
                            {
                                items.push(CompletionItem {
                                    label: col.clone(),
                                    kind: Some(CompletionItemKind::FIELD),
                                    detail: Some(format!("{table} · {ty}")),
                                    insert_text: Some(col.clone()),
                                    ..Default::default()
                                });
                            }
                        }
                    }
                }
            }
            return items;
        }

        if let Some(cat) = &catalog {
            for (table, kind) in &cat.tables {
                if (lower_token.is_empty() || table.to_ascii_lowercase().contains(&lower_token))
                    && seen.insert(table.clone())
                {
                    items.push(CompletionItem {
                        label: table.clone(),
                        kind: Some(CompletionItemKind::CLASS),
                        detail: Some(kind.clone()),
                        insert_text: Some(table.clone()),
                        ..Default::default()
                    });
                }
            }
            for (table, cols) in &cat.columns_by_table {
                for (col, ty) in cols {
                    if !lower_token.is_empty() && col.to_ascii_lowercase().starts_with(&lower_token) {
                        let key = format!("{table}.{col}");
                        if seen.insert(key) {
                            items.push(CompletionItem {
                                label: col.clone(),
                                kind: Some(CompletionItemKind::FIELD),
                                detail: Some(format!("{table}.{col} ({ty})")),
                                insert_text: Some(col.clone()),
                                ..Default::default()
                            });
                        }
                    }
                }
            }
        }

        for kw in sql_keywords(self.db_type) {
            if (lower_token.is_empty() || kw.to_ascii_lowercase().starts_with(&lower_token))
                && seen.insert((*kw).to_string())
            {
                items.push(CompletionItem {
                    label: (*kw).to_string(),
                    kind: Some(CompletionItemKind::KEYWORD),
                    detail: Some("SQL keyword".to_string()),
                    insert_text: Some((*kw).to_string()),
                    ..Default::default()
                });
            }
        }

        items.truncate(64);
        items
    }
}

impl CompletionProvider for SqlCompletionProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let items = self.suggest_from_str(&text.to_string(), offset);
        Task::ready(Ok(CompletionResponse::Array(items)))
    }
    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        new_text == "." || new_text.chars().any(|c| c.is_ascii_alphanumeric() || c == '_')
    }
}

fn sql_keywords(db_type: DatabaseType) -> &'static [&'static str] {
    match db_type {
        DatabaseType::Postgres
        | DatabaseType::Gaussdb
        | DatabaseType::OpenGauss
        | DatabaseType::Kingbase
        | DatabaseType::Highgo
        | DatabaseType::Vastbase => &[
            "SELECT",
            "FROM",
            "WHERE",
            "JOIN",
            "LEFT JOIN",
            "INNER JOIN",
            "ON",
            "GROUP BY",
            "HAVING",
            "ORDER BY",
            "LIMIT",
            "OFFSET",
            "INSERT INTO",
            "VALUES",
            "UPDATE",
            "SET",
            "DELETE FROM",
            "RETURNING",
            "WITH",
            "AS",
            "DISTINCT",
            "COUNT",
            "SUM",
            "AVG",
            "MIN",
            "MAX",
            "COALESCE",
            "NULLIF",
            "CASE",
            "WHEN",
            "THEN",
            "ELSE",
            "END",
            "EXPLAIN",
            "ANALYZE",
            "BEGIN",
            "COMMIT",
            "ROLLBACK",
            "CREATE TABLE",
            "ALTER TABLE",
            "ILIKE",
            "JSONB",
            "NOW()",
        ],
        DatabaseType::Mysql | DatabaseType::Goldendb | DatabaseType::Doris | DatabaseType::StarRocks => &[
            "SELECT",
            "FROM",
            "WHERE",
            "JOIN",
            "LEFT JOIN",
            "INNER JOIN",
            "ON",
            "GROUP BY",
            "HAVING",
            "ORDER BY",
            "LIMIT",
            "OFFSET",
            "INSERT INTO",
            "VALUES",
            "UPDATE",
            "SET",
            "DELETE FROM",
            "WITH",
            "AS",
            "DISTINCT",
            "COUNT",
            "SUM",
            "AVG",
            "MIN",
            "MAX",
            "IFNULL",
            "CASE",
            "WHEN",
            "THEN",
            "ELSE",
            "END",
            "EXPLAIN",
            "SHOW TABLES",
            "SHOW DATABASES",
            "DESCRIBE",
            "BEGIN",
            "COMMIT",
            "ROLLBACK",
        ],
        _ => &[
            "SELECT",
            "FROM",
            "WHERE",
            "JOIN",
            "LEFT JOIN",
            "INNER JOIN",
            "ON",
            "GROUP BY",
            "HAVING",
            "ORDER BY",
            "LIMIT",
            "OFFSET",
            "INSERT INTO",
            "VALUES",
            "UPDATE",
            "SET",
            "DELETE FROM",
            "WITH",
            "AS",
            "DISTINCT",
            "COUNT",
            "SUM",
            "AVG",
            "MIN",
            "MAX",
            "COALESCE",
            "CASE",
            "WHEN",
            "THEN",
            "ELSE",
            "END",
            "EXPLAIN",
            "BEGIN",
            "COMMIT",
            "ROLLBACK",
            "CREATE TABLE",
            "ALTER TABLE",
        ],
    }
}
