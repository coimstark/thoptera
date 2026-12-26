//! Adding, changing and dropping CHECK constraints outside Oracle's structured editor.

use super::dialect::StructureDialect;
use super::util::{qualified_table, quote_ident};
use crate::models::connection::DatabaseType;

/// A condition as the catalog writes it, taken apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckCondition {
    pub expression: String,
    /// What follows the condition, such as `NO INHERIT`.
    pub suffix: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckConstraintDraft {
    pub name: String,
    pub condition: CheckCondition,
}

/// `original` alone drops the constraint, `target` alone adds one, both replace it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckConstraintChange {
    pub original: Option<String>,
    pub target: Option<CheckConstraintDraft>,
}

fn dialect(database_type: DatabaseType) -> Option<StructureDialect> {
    Some(match database_type {
        DatabaseType::Postgres | DatabaseType::OpenGauss => StructureDialect::Postgres,
        DatabaseType::Mysql => StructureDialect::Mysql,
        DatabaseType::SqlServer => StructureDialect::SqlServer,
        DatabaseType::Oracle | DatabaseType::Tibero => StructureDialect::Oracle,
        _ => return None,
    })
}

pub fn supports_check_constraint_changes(database_type: DatabaseType) -> bool {
    dialect(database_type).is_some()
}

/// Whether a replaced constraint of the same name is gone when the new one is refused.
pub fn check_constraint_replacement_is_two_steps(database_type: DatabaseType) -> bool {
    matches!(database_type, DatabaseType::Oracle | DatabaseType::Tibero)
}

/// The position after the parenthesis that closes the one at the start of `text`.
fn closing_parenthesis(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    for (at, ch) in text.char_indices() {
        match (quote, ch) {
            (Some(end), _) if ch == end => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"' | '`') => quote = Some(ch),
            (None, '(') => depth += 1,
            (None, ')') => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Takes `CHECK ((a > 0)) NO INHERIT`, `([a]>(0))` or `a > 0` apart.
pub fn parse_check_condition(definition: &str) -> CheckCondition {
    let mut text = definition.trim();
    let mut suffix = "";
    if text.get(..5).is_some_and(|word| word.eq_ignore_ascii_case("CHECK")) {
        let rest = text[5..].trim_start();
        if let Some(end) = rest.starts_with('(').then(|| closing_parenthesis(rest)).flatten() {
            (text, suffix) = (&rest[..end], rest[end..].trim());
        }
    }
    while text.starts_with('(') && closing_parenthesis(text) == Some(text.len()) {
        text = text[1..text.len() - 1].trim();
    }
    CheckCondition { expression: text.to_string(), suffix: suffix.to_string() }
}

/// A condition that would end early could turn its rest into another clause.
fn validate(target: &CheckConstraintDraft) -> Result<(), String> {
    let (name, expression) = (target.name.trim(), target.condition.expression.trim());
    if name.is_empty() || expression.is_empty() {
        return Err("A check needs a name and a condition.".to_string());
    }
    let closed = format!("({expression})");
    if closing_parenthesis(&closed) != Some(closed.len()) || expression.contains("--") || expression.contains("/*") {
        return Err(format!("The condition of check \"{name}\" has unbalanced brackets or quotes, or a comment."));
    }
    Ok(())
}

pub fn build_check_constraint_change_sql(
    database_type: DatabaseType,
    schema: &str,
    table: &str,
    change: &CheckConstraintChange,
) -> Result<Vec<String>, String> {
    let dialect = dialect(database_type).ok_or("Checks of this database cannot be changed here.")?;
    let table = qualified_table(dialect, Some(schema), table);
    let drop = change.original.as_ref().map(|name| format!("DROP CONSTRAINT {}", quote_ident(dialect, name)));
    let add = match &change.target {
        Some(target) => {
            validate(target)?;
            let (name, condition) = (quote_ident(dialect, target.name.trim()), &target.condition);
            let clause = format!("ADD CONSTRAINT {name} CHECK ({}) {}", condition.expression.trim(), condition.suffix);
            Some(clause.trim_end().to_string())
        }
        None => None,
    };
    let clauses = match (drop, add) {
        // One statement, so a refused condition leaves the old check in place.
        (Some(drop), Some(add)) if matches!(dialect, StructureDialect::Postgres | StructureDialect::Mysql) => {
            vec![format!("{drop}, {add}")]
        }
        // Under another name the new check can come first, with the same effect.
        (Some(drop), Some(add)) if change.original != change.target.as_ref().map(|t| t.name.trim().to_string()) => {
            vec![add, drop]
        }
        (drop, add) => drop.into_iter().chain(add).collect(),
    };
    Ok(clauses.into_iter().map(|clause| format!("ALTER TABLE {table} {clause};")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(name: &str, definition: &str) -> Option<CheckConstraintDraft> {
        Some(CheckConstraintDraft { name: name.into(), condition: parse_check_condition(definition) })
    }

    fn sql(db: DatabaseType, original: Option<&str>, target: Option<CheckConstraintDraft>) -> Vec<String> {
        let change = CheckConstraintChange { original: original.map(str::to_string), target };
        build_check_constraint_change_sql(db, "s", "t", &change).expect("planned")
    }

    #[test]
    fn catalog_definitions_are_taken_apart() {
        for (definition, expression, suffix) in [
            ("CHECK (((a > 0) AND (b <> ')'::text))) NO INHERIT", "(a > 0) AND (b <> ')'::text)", "NO INHERIT"),
            ("([a]>(0))", "[a]>(0)", ""),
            ("(a) OR (b)", "(a) OR (b)", ""),
            ("checked = 1", "checked = 1", ""),
        ] {
            let condition = parse_check_condition(definition);
            assert_eq!((condition.expression.as_str(), condition.suffix.as_str()), (expression, suffix));
        }
    }

    #[test]
    fn changes_replace_a_check_without_leaving_the_table_unchecked() {
        use DatabaseType::*;
        assert_eq!(sql(Mysql, Some("c"), None), ["ALTER TABLE `t` DROP CONSTRAINT `c`;"]);
        assert_eq!(
            sql(Postgres, Some("c"), draft("c", "CHECK ((a > 1)) NOT VALID")),
            [r#"ALTER TABLE "s"."t" DROP CONSTRAINT "c", ADD CONSTRAINT "c" CHECK (a > 1) NOT VALID;"#]
        );
        assert_eq!(
            sql(Tibero, Some("C"), draft("D", "A > 1")),
            [r#"ALTER TABLE "s"."t" ADD CONSTRAINT "D" CHECK (A > 1);"#, r#"ALTER TABLE "s"."t" DROP CONSTRAINT "C";"#]
        );
        assert!(sql(SqlServer, Some("c"), draft("c", "a > 1"))[0].contains("DROP CONSTRAINT [c]"));
    }

    #[test]
    fn a_condition_cannot_end_early() {
        for expression in ["", "a > 0) , DROP COLUMN b, ADD CHECK (1 = 1", "a = 'x", "a > 0 -- b", "(a > 0"] {
            let condition = CheckCondition { expression: expression.into(), suffix: String::new() };
            let target = Some(CheckConstraintDraft { name: "c".into(), condition });
            let change = CheckConstraintChange { original: None, target };
            let planned = build_check_constraint_change_sql(DatabaseType::Postgres, "s", "t", &change);
            assert!(planned.is_err(), "{expression}");
        }
    }
}
