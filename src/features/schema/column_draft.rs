//! Turns catalog metadata into the column drafts the DBX structure planner edits.
//!
//! The planner compares a draft with its `original`. Anything lost on the way in looks
//! like something the user removed, so this follows upstream's `createColumnDrafts`:
//! length and precision, defaults, and identity / auto-increment / generated attributes.

use dbx_core::db::ColumnInfo;
use dbx_sql::table_structure_sql::{
    ColumnExtra, ColumnGenerated, ColumnIdentity, ColumnInfo as PlannerColumn, EditableStructureColumn,
};
use dbx_types::models::connection::DatabaseType;

pub fn column_draft(position: usize, column: ColumnInfo, db_type: DatabaseType) -> EditableStructureColumn {
    let data_type = editable_data_type(&column, db_type);
    let default_value = editable_default(&column, db_type);
    EditableStructureColumn {
        id: format!("existing:{}", column.name),
        name: column.name.clone(),
        data_type: data_type.clone(),
        is_nullable: column.is_nullable,
        default_value: default_value.clone(),
        comment: column.comment.clone().unwrap_or_default(),
        is_primary_key: column.is_primary_key,
        extra: Some(parse_extra(column.extra.as_deref().unwrap_or_default(), db_type)),
        character_set: column.character_set.clone().unwrap_or_default(),
        collation: column.collation.clone().unwrap_or_default(),
        original: Some(PlannerColumn {
            name: column.name,
            data_type,
            is_nullable: column.is_nullable,
            column_default: column.column_default.map(|_| default_value),
            is_primary_key: column.is_primary_key,
            extra: column.extra,
            comment: column.comment,
            character_set: column.character_set,
            collation: column.collation,
            identity_seed: column.identity_seed,
            identity_increment: column.identity_increment,
            identity_current: column.identity_current,
        }),
        original_position: Some(position),
        marked_for_drop: false,
    }
}

fn editable_data_type(column: &ColumnInfo, db_type: DatabaseType) -> String {
    use DatabaseType::*;
    let declared = column.data_type.as_str();
    if let (Mysql, Some(values)) = (db_type, column.enum_values.as_deref().filter(|v| !v.is_empty()))
        && declared.trim().get(..4).is_some_and(|kind| kind.eq_ignore_ascii_case("enum"))
    {
        let values: Vec<String> = values.iter().map(|v| format!("'{}'", v.replace('\'', "''"))).collect();
        return format!("enum({})", values.join(","));
    }
    if declared.contains('(') {
        return declared.to_string();
    }
    let base = declared.split_whitespace().collect::<Vec<_>>().join(" ");
    let kind = base.to_ascii_lowercase();
    let precision = column.numeric_precision.filter(|p| *p > 0);
    let scale = column.numeric_scale;

    if matches!(db_type, Oracle | OceanbaseOracle | Tibero) {
        match (kind.as_str(), precision, scale) {
            ("float", Some(p), _) | ("number", Some(p), None) => return format!("{base}({p})"),
            ("number", Some(p), Some(s)) => return format!("{base}({p},{s})"),
            ("number", None, Some(s)) if column.numeric_precision.is_none() => return format!("{base}(*,{s})"),
            _ => {}
        }
    }
    let sized = [
        "binary",
        "bpchar",
        "char",
        "character",
        "character varying",
        "nchar",
        "nvarchar",
        "nvarchar2",
        "varbinary",
        "varchar",
        "varchar2",
    ];
    if sized.contains(&kind.as_str()) {
        match column.character_maximum_length {
            Some(length) if length > 0 => return format!("{base}({length})"),
            // SQL Server reports -1 for MAX; a bare NVARCHAR would mean one character.
            Some(-1) if db_type == SqlServer => return format!("{base}(max)"),
            _ => {}
        }
    }
    if db_type == Dameng
        && matches!(kind.as_str(), "timestamp" | "time")
        && let Some(fraction) = scale
    {
        return format!("{base}({fraction})");
    }
    if matches!(kind.as_str(), "decimal" | "number" | "numeric")
        && let Some(p) = precision
    {
        return match scale.filter(|s| *s >= 0) {
            Some(s) => format!("{base}({p},{s})"),
            None => format!("{base}({p})"),
        };
    }
    declared.to_string()
}

fn editable_default(column: &ColumnInfo, db_type: DatabaseType) -> String {
    let Some(default) = column.column_default.as_deref() else { return String::new() };
    match db_type {
        DatabaseType::Mysql if default.is_empty() && is_mysql_text(&column.data_type) => "''".to_string(),
        DatabaseType::Postgres => strip_text_cast(default, &column.data_type),
        DatabaseType::SqlServer => strip_outer_parens(default),
        _ => default.to_string(),
    }
}

fn base_type(data_type: &str) -> String {
    data_type.split('(').next().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()
}

fn is_mysql_text(data_type: &str) -> bool {
    let text = ["char", "varchar", "tinytext", "text", "mediumtext", "longtext", "enum", "set"];
    text.contains(&base_type(data_type).as_str())
}

/// `'x'::character varying` on a text column is just `'x'`.
fn strip_text_cast(default: &str, data_type: &str) -> String {
    let text = [
        "char",
        "character",
        "varchar",
        "character varying",
        "text",
        "bpchar",
        "name",
        "json",
        "jsonb",
        "xml",
        "bytea",
        "uuid",
    ];
    let trimmed = default.trim();
    if text.contains(&base_type(data_type).as_str())
        && let Some((literal, cast)) = trimmed.rsplit_once("::")
        && text.contains(&base_type(cast).as_str())
        && literal.len() >= 2
        && literal.starts_with('\'')
        && literal.ends_with('\'')
        && !literal[1..literal.len() - 1].replace("''", "").contains('\'')
    {
        return literal.to_string();
    }
    default.to_string()
}

/// SQL Server stores `((0))` for a default that was written as `0`.
fn strip_outer_parens(default: &str) -> String {
    let mut value = default.trim();
    while wrapped_in_parens(value) {
        value = value[1..value.len() - 1].trim();
    }
    value.to_string()
}

fn wrapped_in_parens(value: &str) -> bool {
    if value.len() < 2 || !value.starts_with('(') || !value.ends_with(')') {
        return false;
    }
    let (mut depth, mut in_text, mut in_name) = (0usize, false, false);
    for (at, ch) in value.char_indices() {
        match ch {
            '\'' if !in_name => in_text = !in_text,
            _ if in_text => {}
            ']' if in_name => in_name = false,
            _ if in_name => {}
            '[' => in_name = true,
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && at + 1 < value.len() {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

/// The integers that follow `marker`, skipping separators: `identity(1, 2)` gives 1 and 2.
fn numbers_after(text: &str, marker: &str) -> Option<(i64, i64)> {
    let rest = &text[text.find(marker)? + marker.len()..];
    let mut numbers = rest
        .split(|ch: char| !(ch.is_ascii_digit() || ch == '-'))
        .filter(|part| !part.is_empty())
        .map(str::parse::<i64>);
    Some((numbers.next()?.ok()?, numbers.next()?.ok()?))
}

fn parse_extra(extra: &str, db_type: DatabaseType) -> ColumnExtra {
    use DatabaseType::*;
    let lower = extra.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    let mut parsed = ColumnExtra::default();
    match db_type {
        Mysql | Sqlite => {
            if lower.contains("auto_increment") || lower.contains("autoincrement") {
                parsed.auto_increment = Some(true);
            }
            if db_type == Mysql {
                if lower.contains("on update current_timestamp") {
                    parsed.on_update_current_timestamp = Some(true);
                }
                parsed.generated = parse_generated(extra);
            }
        }
        Postgres | Gaussdb | Kwdb | Questdb | Highgo | Uxdb | Vastbase | Kingbase => {
            let generation = if lower.contains("generated by default as identity") {
                Some("BY DEFAULT")
            } else if lower.contains("generated always as identity") {
                Some("ALWAYS")
            } else {
                None
            };
            if let Some(generation) = generation {
                let sequence = numbers_after(&lower, "start with");
                parsed.identity = Some(ColumnIdentity {
                    generation: Some(generation.to_string()),
                    seed: sequence.map(|(seed, _)| seed),
                    increment: sequence.map(|(_, step)| step),
                    current_value: None,
                });
            } else if db_type == Kingbase
                && let Some((seed, step)) = numbers_after(&lower, "identity")
            {
                parsed.auto_increment = Some(true);
                parsed.identity = Some(ColumnIdentity {
                    generation: None,
                    seed: Some(seed),
                    increment: Some(step),
                    current_value: None,
                });
            }
        }
        SqlServer | Dameng if lower.contains("identity") => {
            parsed.auto_increment = Some(true);
            parsed.identity = numbers_after(&lower, "identity").map(|(seed, step)| ColumnIdentity {
                generation: None,
                seed: Some(seed),
                increment: Some(step),
                current_value: None,
            });
        }
        ManticoreSearch => {
            let has = |word: &str| lower.split(' ').any(|token| token == word).then_some(true);
            parsed.manticore_indexed = has("indexed");
            parsed.manticore_stored = has("stored");
            parsed.manticore_attribute = has("attribute");
            let compact = lower.replace([' ', '\'', '"'], "");
            parsed.manticore_secondary_index = compact.contains("secondary_index=1").then_some(true);
        }
        _ => {}
    }
    parsed
}

fn parse_generated(extra: &str) -> Option<ColumnGenerated> {
    let marker = "generated always as";
    let rest = extra[extra.to_ascii_lowercase().find(marker)? + marker.len()..].trim_start().strip_prefix('(')?;
    let close = rest.rfind(')')?;
    let expression = rest[..close].trim();
    if expression.is_empty() {
        return None;
    }
    let tail = rest[close + 1..].trim().to_ascii_uppercase();
    let stored = tail.starts_with("STORED") || tail.starts_with("PERSISTENT");
    Some(ColumnGenerated {
        expression: expression.to_string(),
        storage: Some(if stored { "STORED" } else { "VIRTUAL" }.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(data_type: &str, default: Option<&str>, extra: Option<&str>) -> ColumnInfo {
        serde_json::from_value(serde_json::json!({
            "name": "c", "data_type": data_type, "is_nullable": false, "column_default": default,
            "is_primary_key": false, "extra": extra, "comment": null, "numeric_precision": null,
            "numeric_scale": null, "character_maximum_length": null
        }))
        .expect("valid column")
    }

    #[test]
    fn attributes_that_define_the_column_survive_loading() {
        use DatabaseType::*;
        let extra = |text, db| column_draft(0, column("bigint", None, Some(text)), db).extra.expect("extra");
        let identity =
            extra("generated always as identity (start with 5 increment by 2 minvalue 1 cache 1 no cycle)", Postgres)
                .identity
                .expect("identity");
        assert_eq!(identity.generation.as_deref(), Some("ALWAYS"));
        assert_eq!((identity.seed, identity.increment), (Some(5), Some(2)));
        assert_eq!(extra("auto_increment", Mysql).auto_increment, Some(true));
        assert_eq!(
            extra("DEFAULT_GENERATED on update CURRENT_TIMESTAMP", Mysql).on_update_current_timestamp,
            Some(true)
        );
        let generated = extra("GENERATED ALWAYS AS ((`a` * `b`)) STORED", Mysql).generated.expect("generated");
        assert_eq!((generated.expression.as_str(), generated.storage.as_deref()), ("(`a` * `b`)", Some("STORED")));
        let identity = extra("identity(10, 5)", SqlServer).identity.expect("identity");
        assert_eq!((identity.seed, identity.increment), (Some(10), Some(5)));
    }

    #[test]
    fn lengths_and_defaults_match_the_declaration() {
        use DatabaseType::*;
        let sized = |ty: &str, length, db| {
            let mut c = column(ty, None, None);
            c.character_maximum_length = Some(length);
            column_draft(0, c, db).data_type
        };
        assert_eq!(sized("nvarchar", 50, SqlServer), "nvarchar(50)");
        assert_eq!(sized("nvarchar", -1, SqlServer), "nvarchar(max)");
        assert_eq!(sized("varchar(20)", 20, Mysql), "varchar(20)");
        let mut number = column("NUMBER", None, None);
        (number.numeric_precision, number.numeric_scale) = (Some(18), Some(2));
        assert_eq!(column_draft(0, number, Tibero).data_type, "NUMBER(18,2)");

        let default = |ty, text, db| column_draft(0, column(ty, Some(text), None), db).default_value;
        assert_eq!(default("int", "((0))", SqlServer), "0");
        assert_eq!(default("int", "(1)+(2)", SqlServer), "(1)+(2)");
        assert_eq!(default("varchar(9)", "'it''s'::character varying", Postgres), "'it''s'");
        assert_eq!(default("sales.state", "'open'::sales.state", Postgres), "'open'::sales.state");
        assert_eq!(default("varchar(9)", "", Mysql), "''");
    }
}
