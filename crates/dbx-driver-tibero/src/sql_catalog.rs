//! Pure SQL statement builders and helpers for Tibero 7 system views.
//!
//! Compiled on all platforms so query generation and parsing behavior can be
//! unit-tested without requiring native `libtbcli.so`.

pub fn quote_ident(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

pub fn quote_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Matches a dictionary name the way the caller spelled it.
///
/// Names read from the catalog are exact, and quoted identifiers may be mixed
/// case. Only when no such object exists is the folded (upper-case) form used,
/// which covers unquoted names typed by people and tools.
fn dictionary_name(owner: &str, name: &str) -> String {
    let folded = name.to_ascii_uppercase();
    if folded == name {
        return quote_string(name);
    }
    format!(
        "(SELECT CASE WHEN COUNT(*) > 0 THEN {} ELSE {} END FROM ALL_OBJECTS WHERE OWNER = {owner} AND OBJECT_NAME = {})",
        quote_string(name),
        quote_string(&folded),
        quote_string(name)
    )
}

/// Returns true when the leading non-comment SQL token is expected to yield a
/// result rowset rather than an affected-row count.
pub fn is_query_returning_rows(sql: &str) -> bool {
    let trimmed = strip_leading_comments(sql);
    let upper = trimmed.split_whitespace().next().unwrap_or("").trim_start_matches('(').to_ascii_uppercase();
    matches!(upper.as_str(), "SELECT" | "WITH" | "SHOW" | "DESCRIBE" | "DESC")
}

fn strip_leading_comments(mut input: &str) -> &str {
    loop {
        input = input.trim_start();
        if let Some(rest) = input.strip_prefix("--") {
            if let Some(pos) = rest.find('\n') {
                input = &rest[pos + 1..];
                continue;
            }
            return "";
        }
        if let Some(rest) = input.strip_prefix("/*") {
            if let Some(pos) = rest.find("*/") {
                input = &rest[pos + 2..];
                continue;
            }
            return "";
        }
        return input;
    }
}

pub fn list_databases_sql() -> &'static str {
    "SELECT USERNAME AS name FROM ALL_USERS ORDER BY USERNAME"
}

pub fn current_schema_sql() -> &'static str {
    "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') AS current_schema FROM DUAL"
}

pub fn list_tables_sql(schema: &str, filter: Option<&str>) -> String {
    let owner = quote_string(&schema.to_ascii_uppercase());
    let filter_clause = filter
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(|f| format!(" AND UPPER(t.TABLE_NAME) LIKE UPPER({})", quote_string(&format!("%{f}%"))))
        .unwrap_or_default();
    let view_filter = filter
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(|f| format!(" AND UPPER(v.VIEW_NAME) LIKE UPPER({})", quote_string(&format!("%{f}%"))))
        .unwrap_or_default();

    format!(
        "SELECT t.TABLE_NAME AS name, 'TABLE' AS table_type, o.STATUS AS status, c.COMMENTS AS comments \
         FROM ALL_TABLES t \
         LEFT JOIN ALL_OBJECTS o ON o.OWNER = t.OWNER AND o.OBJECT_NAME = t.TABLE_NAME AND o.OBJECT_TYPE = 'TABLE' \
         LEFT JOIN ALL_TAB_COMMENTS c ON c.OWNER = t.OWNER AND c.TABLE_NAME = t.TABLE_NAME \
         WHERE t.OWNER = {owner}{filter_clause} \
         UNION ALL \
         SELECT v.VIEW_NAME AS name, 'VIEW' AS table_type, o.STATUS AS status, c.COMMENTS AS comments \
         FROM ALL_VIEWS v \
         LEFT JOIN ALL_OBJECTS o ON o.OWNER = v.OWNER AND o.OBJECT_NAME = v.VIEW_NAME AND o.OBJECT_TYPE = 'VIEW' \
         LEFT JOIN ALL_TAB_COMMENTS c ON c.OWNER = v.OWNER AND c.TABLE_NAME = v.VIEW_NAME \
         WHERE v.OWNER = {owner}{view_filter} \
         ORDER BY 2, 1"
    )
}

pub fn list_objects_sql(schema: &str) -> String {
    let owner = quote_string(&schema.to_ascii_uppercase());
    format!(
        "SELECT o.OBJECT_NAME AS name, \
                REPLACE(o.OBJECT_TYPE, ' ', '_') AS object_type, \
                o.OWNER AS schema_name, \
                o.STATUS AS status, \
                c.COMMENTS AS comments, \
                TO_CHAR(o.CREATED, 'YYYY-MM-DD HH24:MI:SS') AS created_at, \
                TO_CHAR(o.LAST_DDL_TIME, 'YYYY-MM-DD HH24:MI:SS') AS updated_at, \
                i.TABLE_OWNER AS parent_schema, \
                i.TABLE_NAME AS parent_name \
         FROM ALL_OBJECTS o \
         LEFT JOIN ALL_TAB_COMMENTS c ON c.OWNER = o.OWNER AND c.TABLE_NAME = o.OBJECT_NAME AND o.OBJECT_TYPE IN ('TABLE', 'VIEW') \
         LEFT JOIN ALL_INDEXES i ON o.OBJECT_TYPE = 'INDEX' AND i.OWNER = o.OWNER AND i.INDEX_NAME = o.OBJECT_NAME \
         WHERE o.OWNER = {owner} \
           AND o.OBJECT_TYPE IN ('TABLE', 'VIEW', 'MATERIALIZED VIEW', 'SEQUENCE', 'PROCEDURE', 'FUNCTION', 'PACKAGE', 'PACKAGE BODY', 'TRIGGER', 'SYNONYM', 'TYPE', 'INDEX') \
         ORDER BY CASE o.OBJECT_TYPE \
           WHEN 'TABLE' THEN 0 WHEN 'VIEW' THEN 1 WHEN 'MATERIALIZED VIEW' THEN 2 \
           WHEN 'PROCEDURE' THEN 3 WHEN 'FUNCTION' THEN 4 WHEN 'PACKAGE' THEN 5 \
           WHEN 'PACKAGE BODY' THEN 6 WHEN 'TRIGGER' THEN 7 WHEN 'SEQUENCE' THEN 8 \
           WHEN 'SYNONYM' THEN 9 WHEN 'TYPE' THEN 10 ELSE 11 END, o.OBJECT_NAME"
    )
}

pub fn get_columns_sql(schema: &str, table: &str) -> String {
    let owner = quote_string(&schema.to_ascii_uppercase());
    let table_name = dictionary_name(&owner, table);
    format!(
        "SELECT c.COLUMN_NAME AS column_name, \
                c.DATA_TYPE AS data_type, \
                c.NULLABLE AS nullable, \
                c.DATA_DEFAULT AS data_default, \
                NVL(pk.IS_PK, 0) AS is_primary_key, \
                NVL(uq.IS_UNIQUE, 0) AS is_unique, \
                c.DATA_PRECISION AS data_precision, \
                c.DATA_SCALE AS data_scale, \
                COALESCE(c.CHAR_LENGTH, c.DATA_LENGTH) AS char_length, \
                cc.COMMENTS AS comments \
         FROM ALL_TAB_COLUMNS c \
         LEFT JOIN ALL_COL_COMMENTS cc \
           ON cc.OWNER = c.OWNER AND cc.TABLE_NAME = c.TABLE_NAME AND cc.COLUMN_NAME = c.COLUMN_NAME \
         LEFT JOIN ( \
           SELECT col.OWNER, col.TABLE_NAME, col.COLUMN_NAME, 1 AS IS_PK \
           FROM ALL_CONSTRAINTS con \
           JOIN ALL_CONS_COLUMNS col ON col.OWNER = con.OWNER AND col.CONSTRAINT_NAME = con.CONSTRAINT_NAME \
           WHERE con.CONSTRAINT_TYPE = 'P' AND con.OWNER = {owner} AND con.TABLE_NAME = {table_name} \
         ) pk ON pk.OWNER = c.OWNER AND pk.TABLE_NAME = c.TABLE_NAME AND pk.COLUMN_NAME = c.COLUMN_NAME \
         LEFT JOIN ( \
           SELECT col.OWNER, col.TABLE_NAME, col.COLUMN_NAME, 1 AS IS_UNIQUE \
           FROM ALL_CONSTRAINTS con \
           JOIN ALL_CONS_COLUMNS col ON col.OWNER = con.OWNER AND col.CONSTRAINT_NAME = con.CONSTRAINT_NAME \
           WHERE con.CONSTRAINT_TYPE = 'U' AND con.OWNER = {owner} AND con.TABLE_NAME = {table_name} \
         ) uq ON uq.OWNER = c.OWNER AND uq.TABLE_NAME = c.TABLE_NAME AND uq.COLUMN_NAME = c.COLUMN_NAME \
         WHERE c.OWNER = {owner} AND c.TABLE_NAME = {table_name} \
         ORDER BY c.COLUMN_ID"
    )
}

pub fn list_indexes_sql(schema: &str, table: &str) -> String {
    let owner = quote_string(&schema.to_ascii_uppercase());
    let table_name = dictionary_name(&owner, table);
    format!(
        "SELECT i.OWNER AS owner, \
                i.INDEX_NAME AS index_name, \
                i.UNIQUENESS AS uniqueness, \
                i.INDEX_TYPE AS index_type, \
                ic.COLUMN_NAME AS column_name, \
                ic.COLUMN_POSITION AS column_position, \
                ic.DESCEND AS descend, \
                CASE WHEN c.CONSTRAINT_TYPE = 'P' THEN 1 ELSE 0 END AS is_primary, \
                CASE WHEN c.CONSTRAINT_NAME IS NOT NULL THEN 1 ELSE 0 END AS constraint_backed \
         FROM ALL_INDEXES i \
         JOIN ALL_IND_COLUMNS ic ON ic.INDEX_OWNER = i.OWNER AND ic.INDEX_NAME = i.INDEX_NAME \
         LEFT JOIN ALL_CONSTRAINTS c ON c.OWNER = i.TABLE_OWNER AND c.TABLE_NAME = i.TABLE_NAME AND c.INDEX_NAME = i.INDEX_NAME AND c.CONSTRAINT_TYPE IN ('P', 'U') \
         WHERE i.TABLE_OWNER = {owner} AND i.TABLE_NAME = {table_name} \
         ORDER BY i.INDEX_NAME, ic.COLUMN_POSITION"
    )
}

pub fn list_foreign_keys_sql(schema: &str, table: &str) -> String {
    let owner = quote_string(&schema.to_ascii_uppercase());
    let table_name = dictionary_name(&owner, table);
    format!(
        "SELECT c.CONSTRAINT_NAME AS name, \
                col.COLUMN_NAME AS column_name, \
                r.OWNER AS ref_schema, \
                r.TABLE_NAME AS ref_table, \
                rcol.COLUMN_NAME AS ref_column, \
                c.DELETE_RULE AS delete_rule \
         FROM ALL_CONSTRAINTS c \
         JOIN ALL_CONS_COLUMNS col ON col.OWNER = c.OWNER AND col.CONSTRAINT_NAME = c.CONSTRAINT_NAME \
         JOIN ALL_CONSTRAINTS r ON r.OWNER = c.R_OWNER AND r.CONSTRAINT_NAME = c.R_CONSTRAINT_NAME \
         JOIN ALL_CONS_COLUMNS rcol ON rcol.OWNER = r.OWNER AND rcol.CONSTRAINT_NAME = r.CONSTRAINT_NAME AND rcol.POSITION = col.POSITION \
         WHERE c.CONSTRAINT_TYPE = 'R' AND c.OWNER = {owner} AND c.TABLE_NAME = {table_name} \
         ORDER BY c.CONSTRAINT_NAME, col.POSITION"
    )
}

pub fn list_constraints_sql(schema: &str, table: &str) -> String {
    let owner = quote_string(&schema.to_ascii_uppercase());
    let table_name = dictionary_name(&owner, table);
    format!(
        "SELECT c.CONSTRAINT_NAME AS name, \
                c.CONSTRAINT_TYPE AS constraint_type, \
                c.SEARCH_CONDITION AS search_condition, \
                c.STATUS AS status, \
                c.VALIDATED AS validated, \
                c.DEFERRABLE AS deferrable, \
                c.DEFERRED AS deferred, \
                c.DELETE_RULE AS delete_rule, \
                col.COLUMN_NAME AS column_name, \
                r.OWNER AS ref_schema, \
                r.TABLE_NAME AS ref_table, \
                rcol.COLUMN_NAME AS ref_column \
         FROM ALL_CONSTRAINTS c \
         LEFT JOIN ALL_CONS_COLUMNS col ON col.OWNER = c.OWNER AND col.CONSTRAINT_NAME = c.CONSTRAINT_NAME \
         LEFT JOIN ALL_CONSTRAINTS r ON r.OWNER = c.R_OWNER AND r.CONSTRAINT_NAME = c.R_CONSTRAINT_NAME \
         LEFT JOIN ALL_CONS_COLUMNS rcol ON rcol.OWNER = r.OWNER AND rcol.CONSTRAINT_NAME = r.CONSTRAINT_NAME AND rcol.POSITION = col.POSITION \
         WHERE c.OWNER = {owner} AND c.TABLE_NAME = {table_name} \
         ORDER BY c.CONSTRAINT_NAME, col.POSITION"
    )
}

pub fn list_triggers_sql(schema: &str, table: &str) -> String {
    let owner = quote_string(&schema.to_ascii_uppercase());
    let table_name = dictionary_name(&owner, table);
    format!(
        "SELECT t.TRIGGER_NAME AS name, \
                t.TRIGGERING_EVENT AS event, \
                t.TRIGGER_TYPE AS timing, \
                t.STATUS AS status, \
                t.WHEN_CLAUSE AS condition, \
                t.TRIGGER_BODY AS body \
         FROM ALL_TRIGGERS t \
         WHERE t.TABLE_OWNER = {owner} AND t.TABLE_NAME = {table_name} \
         ORDER BY t.TRIGGER_NAME"
    )
}

pub fn object_source_sql(schema: &str, name: &str, object_type: &str) -> String {
    let owner = quote_string(&schema.to_ascii_uppercase());
    let obj_name = dictionary_name(&owner, name);
    let upper_type = object_type.trim().to_ascii_uppercase().replace('_', " ");
    match upper_type.as_str() {
        "VIEW" => format!(
            "SELECT TEXT AS source_text FROM ALL_VIEWS WHERE OWNER = {owner} AND VIEW_NAME = {obj_name}"
        ),
        "PROCEDURE" | "FUNCTION" | "PACKAGE" | "PACKAGE BODY" | "TRIGGER" | "TYPE" => format!(
            "SELECT TEXT AS line_text FROM ALL_SOURCE WHERE OWNER = {owner} AND NAME = {obj_name} AND TYPE = {} ORDER BY LINE",
            quote_string(&upper_type)
        ),
        _ => format!(
            "SELECT DBMS_METADATA.GET_DDL({}, {obj_name}, {owner}) AS ddl FROM DUAL",
            quote_string(&upper_type)
        ),
    }
}

pub fn explain_plan_sql(statement_id: &str, sql: &str) -> String {
    format!("EXPLAIN PLAN SET STATEMENT_ID = {} FOR {}", quote_string(statement_id), sql.trim())
}

pub fn fetch_explain_plan_sql(statement_id: &str) -> String {
    format!(
        "SELECT ID, PARENT_ID, OPERATION, OPTIONS, OBJECT_NAME, COST, CARDINALITY, BYTES \
         FROM PLAN_TABLE \
         WHERE STATEMENT_ID = {} \
         ORDER BY ID",
        quote_string(statement_id)
    )
}

/// Renders [`fetch_explain_plan_sql`] rows as an indented operation tree.
pub fn format_plan_rows(rows: &[Vec<serde_json::Value>]) -> String {
    let text = |row: &[serde_json::Value], ix: usize| match row.get(ix) {
        None | Some(serde_json::Value::Null) => String::new(),
        Some(serde_json::Value::String(value)) => value.trim().to_string(),
        Some(other) => other.to_string(),
    };
    let mut depths: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut lines = Vec::with_capacity(rows.len());
    for row in rows {
        let (id, parent) = (text(row, 0), text(row, 1));
        let depth = depths.get(&parent).map_or(0, |depth| depth + 1);
        depths.insert(id, depth);
        let mut line = "  ".repeat(depth);
        line.push_str(&text(row, 2));
        for part in [text(row, 3), text(row, 4)].iter().filter(|part| !part.is_empty()) {
            line.push(' ');
            line.push_str(part);
        }
        let estimates: Vec<String> = [("cost", 5), ("rows", 6), ("bytes", 7)]
            .into_iter()
            .map(|(label, ix)| (label, text(row, ix)))
            .filter(|(_, value)| !value.is_empty())
            .map(|(label, value)| format!("{label}={value}"))
            .collect();
        if !estimates.is_empty() {
            line.push_str(&format!("  ({})", estimates.join(", ")));
        }
        lines.push(line);
    }
    lines.join("\n")
}

/// Reported when a write is cancelled while the server may still be running it.
pub const MUTATION_OUTCOME_UNKNOWN: &str = "The statement was cancelled while running, so its outcome is unknown. \
     Check the data before running it again (automatic retry is disabled).";

/// Normalizes an execution error while preserving `OutcomeUnknown` safety
/// semantics so callers never auto-retry indeterminate mutations.
pub fn format_outcome_safe_error(detail: impl Into<String>) -> String {
    let msg = detail.into();
    if msg.contains("outcome is unknown") || msg.contains("OutcomeUnknown") {
        format!("{msg} (reconcile database state manually; automatic retry is disabled)")
    } else {
        msg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_returning_rows_handles_comments_and_keywords() {
        assert!(is_query_returning_rows("  -- lead\n  SELECT * FROM DUAL"));
        assert!(is_query_returning_rows("/* block */ WITH cte AS (SELECT 1 FROM DUAL) SELECT * FROM cte"));
        assert!(!is_query_returning_rows("INSERT INTO t VALUES (1)"));
        assert!(!is_query_returning_rows("UPDATE t SET x = 1"));
    }

    #[test]
    fn dictionary_lookups_prefer_the_exact_spelling() {
        assert_eq!(dictionary_name("'HR'", "EMPLOYEES"), "'EMPLOYEES'");
        let mixed = dictionary_name("'HR'", "OrderItems");
        assert!(mixed.contains("THEN 'OrderItems' ELSE 'ORDERITEMS'"), "{mixed}");
        assert!(dictionary_name("'HR'", "o'x").contains("'o''x'"));
    }

    #[test]
    fn plan_rows_become_an_indented_tree() {
        use serde_json::json;
        let rows = vec![
            vec![
                json!(0),
                json!(null),
                json!("SELECT STATEMENT"),
                json!(null),
                json!(null),
                json!(4),
                json!(null),
                json!(null),
            ],
            vec![json!(1), json!(0), json!("NESTED LOOPS"), json!(""), json!(null), json!(4), json!("10"), json!(null)],
            vec![
                json!(2),
                json!(1),
                json!("TABLE ACCESS"),
                json!("FULL"),
                json!("DEPT"),
                json!(2),
                json!(4),
                json!(80),
            ],
        ];
        assert_eq!(
            format_plan_rows(&rows),
            "SELECT STATEMENT  (cost=4)\n  NESTED LOOPS  (cost=4, rows=10)\n    TABLE ACCESS FULL DEPT  (cost=2, rows=4, bytes=80)"
        );
    }

    #[test]
    fn identifier_and_dictionary_sql_escape_safely() {
        assert_eq!(quote_ident("my\"col"), "\"my\"\"col\"");
        assert!(list_tables_sql("HR", Some("emp's")).contains("emp''s"));
        assert!(get_columns_sql("hr", "employees").contains("ALL_TAB_COLUMNS"));
    }

    #[test]
    fn read_only_guard_allows_dictionary_reads_and_refuses_writes() {
        use dbx_sql_core::query_execution_sql::check_read_only;
        use dbx_types::models::connection::DatabaseType::Tibero;
        let reads = [
            list_databases_sql().to_string(),
            current_schema_sql().to_string(),
            list_tables_sql("APP", Some("T")),
            list_objects_sql("APP"),
            get_columns_sql("APP", "T"),
            list_indexes_sql("APP", "T"),
            list_foreign_keys_sql("APP", "T"),
            list_constraints_sql("APP", "T"),
            list_triggers_sql("APP", "T"),
            object_source_sql("APP", "P", "PROCEDURE"),
            fetch_explain_plan_sql("ID"),
            "SELECT COUNT(*) FROM (SELECT LEVEL FROM DUAL CONNECT BY LEVEL <= 10)".to_string(),
        ];
        for sql in &reads {
            assert_eq!(check_read_only(sql, "c", Tibero), Ok(()), "{sql}");
        }
        for sql in [
            "DELETE FROM T WHERE 1 = 0",
            "INSERT INTO T VALUES (1)",
            "MERGE INTO T USING DUAL ON (1=1) WHEN MATCHED THEN UPDATE SET A = 1",
            "DROP TABLE T",
            "BEGIN NULL; END;",
            "CALL P()",
            "/* SELECT */ UPDATE T SET A = 1",
            "SELECT * FROM T FOR UPDATE",
        ] {
            assert!(check_read_only(sql, "c", Tibero).is_err(), "{sql}");
        }
    }
}
