//! Privileges on single columns of a table.
//!
//! The engines differ. PostgreSQL keeps them beside those on the table, and access through either
//! is enough. MySQL and MariaDB do the same, but know no grant option for one column. Oracle has no
//! `SELECT` on columns, and takes the others back only for the whole table.

use std::collections::BTreeSet;

use dbx_types::models::connection::DatabaseType;

use super::server_admin::{Account, grantee, mysql_name, mysql_text, oracle_name, oracle_typed, pg_name, pg_text};

/// The privileges the engine grants on a column. None where Thoptera cannot manage them.
pub fn column_privilege_names(db_type: DatabaseType) -> &'static [&'static str] {
    match db_type {
        DatabaseType::Postgres | DatabaseType::Mysql => &["SELECT", "INSERT", "UPDATE", "REFERENCES"],
        DatabaseType::Oracle => &["INSERT", "UPDATE", "REFERENCES"],
        _ => &[],
    }
}

/// Whether a privilege on a column can come with the right to pass it on. Oracle refuses that to roles.
pub fn columns_have_grant_option(db_type: DatabaseType, account: &Account) -> bool {
    db_type == DatabaseType::Postgres || (db_type == DatabaseType::Oracle && !account.is_role)
}

/// One privilege on one column, as the server has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnPrivilege {
    pub column: String,
    pub privilege: String,
    /// Granted to the account on this column.
    pub granted: bool,
    /// The account may pass it on.
    pub grantable: bool,
    /// Granted to the account for the whole table, or for all of a database or server.
    pub by_table: bool,
    /// The account has it, whatever the way: also as the owner, through a role or through PUBLIC.
    /// `None` where the engine does not tell.
    pub effective: Option<bool>,
}

/// A column and a privilege.
pub type Cell = (String, String);

/// Which columns `account` has privileges on, in the order of [`ColumnPrivilege`]'s fields.
/// The names must be as the server has them: see [`column_table`].
pub fn list_column_privileges_sql(
    db_type: DatabaseType,
    account: &Account,
    schema: &str,
    table: &str,
) -> Option<String> {
    Some(match db_type {
        DatabaseType::Postgres => {
            let granted = |acl: &str, what: &str| {
                format!(
                    "(SELECT {what} FROM aclexplode({acl}) x WHERE x.grantee = r.oid AND x.privilege_type = p.name)"
                )
            };
            format!(
                "SELECT a.attname::text, p.name, \
                 CASE WHEN EXISTS {} THEN 'Y' ELSE 'N' END, CASE WHEN {} THEN 'Y' ELSE 'N' END, \
                 CASE WHEN EXISTS {} THEN 'Y' ELSE 'N' END, \
                 CASE WHEN has_column_privilege(r.oid, c.oid, a.attnum, p.name) THEN 'Y' ELSE 'N' END \
                 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                 JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
                 JOIN pg_catalog.pg_roles r ON r.rolname = {} \
                 CROSS JOIN (VALUES (1, 'SELECT'), (2, 'INSERT'), (3, 'UPDATE'), (4, 'REFERENCES')) p (ix, name) \
                 WHERE n.nspname = {} AND c.relname = {} AND c.relkind IN ('r', 'p', 'v', 'm', 'f') \
                 ORDER BY a.attnum, p.ix",
                granted("a.attacl", "1"),
                granted("a.attacl", "bool_or(x.is_grantable)"),
                granted("c.relacl", "1"),
                pg_text(&account.name),
                pg_text(schema),
                pg_text(table),
            )
        }
        DatabaseType::Mysql => {
            let who = |table: &str| {
                format!("{table}.User = {} AND {table}.Host = {}", mysql_text(&account.name), mysql_text(&account.host))
            };
            let (schema, table) = (mysql_text(schema), mysql_text(table));
            let flag = |from: &str| {
                format!(
                    "CASE p.name WHEN 'SELECT' THEN {from}.Select_priv WHEN 'INSERT' THEN {from}.Insert_priv \
                     WHEN 'UPDATE' THEN {from}.Update_priv ELSE {from}.References_priv END = 'Y'"
                )
            };
            // A name of a database in mysql.db can be a pattern.
            format!(
                "SELECT c.COLUMN_NAME, p.name, \
                 CASE WHEN EXISTS (SELECT 1 FROM mysql.columns_priv x WHERE {} AND x.Db = {schema} \
                 AND x.Table_name = {table} \
                 AND x.Column_name = CONVERT(c.COLUMN_NAME USING utf8mb4) COLLATE utf8mb4_general_ci \
                 AND FIND_IN_SET(p.name, x.Column_priv) > 0) THEN 'Y' ELSE 'N' END, 'N', \
                 CASE WHEN EXISTS (SELECT 1 FROM mysql.tables_priv x WHERE {} AND x.Db = {schema} \
                 AND x.Table_name = {table} AND FIND_IN_SET(p.name, x.Table_priv) > 0) \
                 OR EXISTS (SELECT 1 FROM mysql.db x WHERE {} AND {schema} LIKE x.Db AND {}) \
                 OR EXISTS (SELECT 1 FROM mysql.user x WHERE {} AND {}) THEN 'Y' ELSE 'N' END, NULL \
                 FROM information_schema.COLUMNS c \
                 CROSS JOIN (SELECT 1 AS ix, 'SELECT' AS name UNION ALL SELECT 2, 'INSERT' \
                 UNION ALL SELECT 3, 'UPDATE' UNION ALL SELECT 4, 'REFERENCES') p \
                 WHERE c.TABLE_SCHEMA = {schema} AND c.TABLE_NAME = {table} ORDER BY c.ORDINAL_POSITION, p.ix",
                who("x"),
                who("x"),
                who("x"),
                flag("x"),
                who("x"),
                flag("x"),
            )
        }
        DatabaseType::Oracle => oracle_list_sql(account, schema, table, "DBA", "OWNER"),
        _ => return None,
    })
}

/// What an account without access to the whole dictionary may read instead. It lists only the grants
/// that the logged-in account made or received.
pub fn limited_column_privileges_sql(
    db_type: DatabaseType,
    account: &Account,
    schema: &str,
    table: &str,
) -> Option<String> {
    (db_type == DatabaseType::Oracle).then(|| oracle_list_sql(account, schema, table, "ALL", "TABLE_SCHEMA"))
}

fn oracle_list_sql(account: &Account, schema: &str, table: &str, views: &str, owner: &str) -> String {
    let who = pg_text(&account.name);
    let found = |view: &str, more: &str| {
        format!(
            "CASE WHEN EXISTS (SELECT 1 FROM {views}_{view}_PRIVS x WHERE x.GRANTEE = {who} AND x.{owner} = c.OWNER \
             AND x.TABLE_NAME = c.TABLE_NAME AND x.PRIVILEGE = p.NAME{more}) THEN 'Y' ELSE 'N' END"
        )
    };
    let column = " AND x.COLUMN_NAME = c.COLUMN_NAME";
    format!(
        "SELECT c.COLUMN_NAME, p.NAME, {}, {}, {}, NULL FROM ALL_TAB_COLUMNS c CROSS JOIN \
         (SELECT 1 AS IX, 'INSERT' AS NAME FROM DUAL UNION ALL SELECT 2, 'UPDATE' FROM DUAL \
         UNION ALL SELECT 3, 'REFERENCES' FROM DUAL) p \
         WHERE c.OWNER = {} AND c.TABLE_NAME = {} ORDER BY c.COLUMN_ID, p.IX",
        found("COL", column),
        found("COL", &format!("{column} AND x.GRANTABLE = 'YES'")),
        found("TAB", ""),
        pg_text(schema),
        pg_text(table),
    )
}

/// The names of a table as the server has them, from what was typed.
pub fn column_table(db_type: DatabaseType, schema: &str, table: &str) -> Result<(String, String), String> {
    let (schema, table) = (schema.trim(), table.trim());
    if schema.is_empty() || table.is_empty() {
        return Err("Enter the place and the name of the table.".into());
    }
    if db_type != DatabaseType::Oracle {
        return Ok((schema.into(), table.into()));
    }
    let exact = |name: &str| oracle_typed(name).map(|name| name.trim_matches('"').to_string());
    Ok((exact(schema)?, exact(table)?))
}

/// Reads the rows of [`list_column_privileges_sql`].
pub fn read_column_privileges(rows: &[Vec<serde_json::Value>]) -> Result<Vec<ColumnPrivilege>, String> {
    let read = |row: &Vec<serde_json::Value>| {
        let text = |ix: usize| row.get(ix).and_then(|value| value.as_str());
        Some(ColumnPrivilege {
            column: text(0)?.to_string(),
            privilege: text(1)?.to_string(),
            granted: text(2)? == "Y",
            grantable: text(3)? == "Y",
            by_table: text(4)? == "Y",
            effective: text(5).map(|value| value == "Y"),
        })
    };
    if rows.is_empty() {
        return Err("The server shows no such table, or none of its columns.".into());
    }
    rows.iter().map(read).collect::<Option<_>>().ok_or_else(|| "The answer of the server was not understood.".into())
}

pub fn granted_cells(rows: &[ColumnPrivilege]) -> BTreeSet<Cell> {
    rows.iter().filter(|row| row.granted).map(|row| (row.column.clone(), row.privilege.clone())).collect()
}

/// The statements that make the grants on columns those of `wanted`. New ones get the grant option if
/// `grant_option` is set. What is not certain to end as it should is refused before anything runs.
pub fn column_privileges_sql(
    db_type: DatabaseType,
    account: &Account,
    (schema, table): (&str, &str),
    rows: &[ColumnPrivilege],
    wanted: &BTreeSet<Cell>,
    grant_option: bool,
    limited: bool,
) -> Result<Vec<String>, String> {
    let who = grantee(db_type, account)?;
    let quote = |name: &str| match db_type {
        DatabaseType::Postgres => Ok(pg_name(name)),
        DatabaseType::Mysql => Ok(mysql_name(name)),
        DatabaseType::Oracle => oracle_name(name),
        _ => Err("Privileges on columns of this database cannot be changed here.".to_string()),
    };
    let kind = if db_type == DatabaseType::Postgres { "TABLE " } else { "" };
    let target = format!("{kind}{}.{}", quote(schema)?, quote(table)?);
    let known = |cell: &Cell| rows.iter().any(|row| (&row.column, &row.privilege) == (&cell.0, &cell.1));
    if !wanted.iter().all(known) {
        return Err("A column is no longer in the table. Read the privileges again.".into());
    }
    let option = if grant_option && columns_have_grant_option(db_type, account) { " WITH GRANT OPTION" } else { "" };
    let (mut grants, mut revokes, mut statements) = (Vec::new(), Vec::new(), Vec::new());
    for privilege in column_privilege_names(db_type) {
        let of = |keep: &dyn Fn(&ColumnPrivilege, bool) -> bool| {
            let rows = rows.iter().filter(|row| row.privilege == *privilege);
            let rows = rows.filter(|row| keep(row, wanted.contains(&(row.column.clone(), row.privilege.clone()))));
            rows.map(|row| quote(&row.column)).collect::<Result<Vec<_>, _>>()
        };
        let (added, removed) = (of(&|row, wanted| wanted && !row.granted)?, of(&|row, wanted| row.granted && !wanted)?);
        if !removed.is_empty() && db_type == DatabaseType::Oracle {
            let refuse = |why: &str| {
                Err(format!("Oracle takes {privilege} back only for the whole table, and {why}. Nothing was changed."))
            };
            if limited {
                return refuse("this login does not see everything that was granted");
            }
            if rows.iter().any(|row| row.privilege == *privilege && row.by_table) {
                return refuse("the account also has it for the whole table, which it would lose");
            }
            if rows.iter().any(|row| row.privilege == *privilege && row.grantable) {
                return refuse("with it what the account passed on to others");
            }
            statements.push(format!("REVOKE {privilege} ON {target} FROM {who}"));
            let left = of(&|_, wanted| wanted)?;
            if !left.is_empty() {
                statements.push(format!("GRANT {privilege} ({}) ON {target} TO {who}{option}", left.join(", ")));
            }
            continue;
        }
        if !added.is_empty() {
            grants.push(format!("{privilege} ({})", added.join(", ")));
        }
        if !removed.is_empty() {
            revokes.push(format!("{privilege} ({})", removed.join(", ")));
        }
    }
    // Granting first: if the second statement fails, the account has not lost anything it should keep.
    if !grants.is_empty() {
        statements.push(format!("GRANT {} ON {target} TO {who}{option}", grants.join(", ")));
    }
    if !revokes.is_empty() {
        statements.push(format!("REVOKE {} ON {target} FROM {who}", revokes.join(", ")));
    }
    Ok(statements)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(column: &str, privilege: &str, granted: bool) -> ColumnPrivilege {
        let (column, privilege) = (column.to_string(), privilege.to_string());
        ColumnPrivilege { column, privilege, granted, grantable: false, by_table: false, effective: None }
    }

    fn cells(wanted: &[(&str, &str)]) -> BTreeSet<Cell> {
        wanted.iter().map(|(column, privilege)| (column.to_string(), privilege.to_string())).collect()
    }

    #[test]
    fn only_the_difference_is_granted_and_revoked() {
        let clerk = Account { name: "clerk".into(), host: "%".into(), is_role: false };
        let rows = [
            row("a\"`b", "SELECT", false),
            row("id", "SELECT", true),
            row("id", "UPDATE", true),
            row("id", "INSERT", false),
        ];
        let sql = |db, wanted: &[(&str, &str)], option| {
            column_privileges_sql(db, &clerk, ("s", "t"), &rows, &cells(wanted), option, false)
        };
        let wanted = [("a\"`b", "SELECT"), ("id", "UPDATE"), ("id", "INSERT")];
        assert_eq!(
            sql(DatabaseType::Postgres, &wanted, true).unwrap(),
            [
                r#"GRANT SELECT ("a""`b"), INSERT ("id") ON TABLE "s"."t" TO "clerk" WITH GRANT OPTION"#,
                r#"REVOKE SELECT ("id") ON TABLE "s"."t" FROM "clerk""#,
            ]
        );
        // MySQL would read the option as one for everything on the table.
        assert_eq!(
            sql(DatabaseType::Mysql, &wanted, true).unwrap(),
            [
                "GRANT SELECT (`a\"``b`), INSERT (`id`) ON `s`.`t` TO 'clerk'@'%'",
                "REVOKE SELECT (`id`) ON `s`.`t` FROM 'clerk'@'%'",
            ]
        );
        assert!(sql(DatabaseType::Postgres, &[("id", "SELECT"), ("id", "UPDATE")], false).unwrap().is_empty());
        assert!(sql(DatabaseType::Postgres, &[("gone", "SELECT")], false).is_err());
        assert!(sql(DatabaseType::SqlServer, &wanted, false).is_err());
    }

    #[test]
    fn oracle_takes_a_privilege_back_only_where_nothing_else_is_lost() {
        let clerk = Account { name: "CLERK".into(), ..Account::default() };
        let sql = |rows: &[ColumnPrivilege], wanted: &[(&str, &str)], limited| {
            column_privileges_sql(DatabaseType::Oracle, &clerk, ("S", "T"), rows, &cells(wanted), false, limited)
        };
        let rows = [row("A", "UPDATE", true), row("B", "UPDATE", true), row("C", "UPDATE", false)];
        let wanted = [("A", "UPDATE"), ("C", "UPDATE")];
        assert_eq!(
            sql(&rows, &wanted, false).unwrap(),
            [r#"REVOKE UPDATE ON "S"."T" FROM "CLERK""#, r#"GRANT UPDATE ("A", "C") ON "S"."T" TO "CLERK""#]
        );
        assert!(sql(&rows, &wanted, true).unwrap_err().contains("does not see everything"));
        let more = [("A", "UPDATE"), ("B", "UPDATE"), ("C", "UPDATE")];
        assert_eq!(sql(&rows, &more, true).unwrap(), [r#"GRANT UPDATE ("C") ON "S"."T" TO "CLERK""#]);
        let by_table = rows.clone().map(|row| ColumnPrivilege { by_table: true, ..row });
        assert!(sql(&by_table, &wanted, false).unwrap_err().contains("whole table, which"));
        let grantable = rows.map(|row| ColumnPrivilege { grantable: true, ..row });
        assert!(sql(&grantable, &wanted, false).unwrap_err().contains("passed on"));
        assert!(!column_privilege_names(DatabaseType::Oracle).contains(&"SELECT"));
        assert_eq!(column_table(DatabaseType::Oracle, "shop", "\"Tent\"").unwrap(), ("SHOP".into(), "Tent".into()));
    }
}
