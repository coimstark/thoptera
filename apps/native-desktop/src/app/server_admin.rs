//! The statements behind server administration: sessions, accounts and settings.
//!
//! Follows upstream's process list and user admin drivers. An engine without a verified
//! statement gets `None`, never another engine's statement.

use dbx_types::models::connection::DatabaseType;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AdminTab {
    #[default]
    Sessions,
    /// Sessions that wait for a lock, each with the session that holds it.
    Locks,
    Users,
    Variables,
}

impl AdminTab {
    pub const ALL: [Self; 4] = [Self::Sessions, Self::Locks, Self::Users, Self::Variables];
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Postgres,
    MySql,
    SqlServer,
    Oracle,
    Tibero,
    Sqlite,
    DuckDb,
}

fn family(db_type: DatabaseType) -> Option<Family> {
    Some(match db_type {
        DatabaseType::Sqlite => Family::Sqlite,
        DatabaseType::DuckDb => Family::DuckDb,
        DatabaseType::SqlServer => Family::SqlServer,
        DatabaseType::Oracle => Family::Oracle,
        DatabaseType::Tibero => Family::Tibero,
        DatabaseType::Postgres
        | DatabaseType::Gaussdb
        | DatabaseType::OpenGauss
        | DatabaseType::Highgo
        | DatabaseType::Vastbase
        | DatabaseType::Kwdb => Family::Postgres,
        DatabaseType::Mysql | DatabaseType::Goldendb | DatabaseType::Doris | DatabaseType::StarRocks => Family::MySql,
        _ => return None,
    })
}

/// Lists what `tab` shows. The first columns identify the row for the actions below.
pub fn list_sql(db_type: DatabaseType, tab: AdminTab) -> Option<&'static str> {
    use AdminTab::{Locks, Sessions, Users, Variables};
    Some(match (family(db_type)?, tab) {
        (Family::Postgres, Sessions) => {
            "SELECT pid, usename AS \"user\", datname AS db, coalesce(host(client_addr), client_hostname, 'local') AS client, \
             application_name AS app, state, \
             floor(extract(epoch FROM (clock_timestamp() - coalesce(query_start, xact_start, backend_start))))::bigint AS seconds, \
             left(query, 500) AS query FROM pg_stat_activity ORDER BY seconds DESC NULLS LAST LIMIT 500"
        }
        // First comes the blocking session: that is the one to end. Only where the engine
        // itself has these views; its relatives differ.
        (Family::Postgres, Locks) if db_type == DatabaseType::Postgres => {
            "SELECT DISTINCT b.pid AS blocking_pid, b.usename AS blocking_user, b.state AS blocking_state, \
             left(b.query, 500) AS blocking_query, w.pid AS waiting_pid, w.usename AS waiting_user, w.datname AS db, \
             floor(extract(epoch FROM (clock_timestamp() - w.query_start)))::bigint AS waiting_seconds, \
             left(w.query, 500) AS waiting_query \
             FROM pg_stat_activity w CROSS JOIN LATERAL unnest(pg_blocking_pids(w.pid)) AS x(pid) \
             JOIN pg_stat_activity b ON b.pid = x.pid ORDER BY waiting_seconds DESC NULLS LAST"
        }
        (Family::MySql, Locks) if db_type == DatabaseType::Mysql => {
            "SELECT blocking_pid, blocking_query, blocking_lock_mode, waiting_pid, waiting_query, waiting_lock_mode, \
             locked_table, locked_index, wait_age_secs AS waiting_seconds FROM sys.innodb_lock_waits \
             ORDER BY wait_age_secs DESC"
        }
        (Family::SqlServer, Locks) => {
            "SELECT r.blocking_session_id, b.login_name AS blocking_login, b.program_name AS blocking_program, \
             b.status AS blocking_status, r.session_id AS waiting_session_id, DB_NAME(r.database_id) AS db, \
             r.wait_type, r.wait_time / 1000 AS waiting_seconds, r.wait_resource FROM sys.dm_exec_requests r \
             LEFT JOIN sys.dm_exec_sessions b ON b.session_id = r.blocking_session_id \
             WHERE r.blocking_session_id > 0 ORDER BY r.wait_time DESC"
        }
        // Session numbers repeat between the instances of a cluster.
        (Family::Oracle, Locks) => {
            "SELECT b.SID AS BLOCKING_SID, b.SERIAL# AS BLOCKING_SERIAL, b.USERNAME AS BLOCKING_USER, \
             b.STATUS AS BLOCKING_STATUS, w.SID AS WAITING_SID, w.USERNAME AS WAITING_USER, w.EVENT, \
             w.SECONDS_IN_WAIT AS WAITING_SECONDS FROM V$SESSION w JOIN V$SESSION b ON b.SID = w.BLOCKING_SESSION \
             WHERE w.BLOCKING_INSTANCE = SYS_CONTEXT('USERENV', 'INSTANCE') ORDER BY w.SECONDS_IN_WAIT DESC"
        }
        (_, Locks) => return None,
        (Family::Postgres, Users) => {
            "SELECT rolname AS name, rolcanlogin AS can_login, rolsuper AS superuser, rolcreatedb AS create_db, \
             rolcreaterole AS create_role, rolreplication AS replication, rolvaliduntil AS valid_until \
             FROM pg_catalog.pg_roles ORDER BY rolname"
        }
        (Family::Postgres, Variables) => {
            "SELECT name, setting, unit, category, short_desc FROM pg_settings ORDER BY name"
        }
        (Family::MySql, Sessions) => "SHOW FULL PROCESSLIST",
        (Family::MySql, Users) => "SELECT User AS user, Host AS host, plugin FROM mysql.user ORDER BY User, Host",
        (Family::MySql, Variables) => "SHOW GLOBAL VARIABLES",
        (Family::SqlServer, Sessions) => {
            "SELECT s.session_id, s.login_name, DB_NAME(s.database_id) AS db, s.host_name, s.program_name, s.status, \
             r.command, r.blocking_session_id, r.wait_type, s.last_request_start_time \
             FROM sys.dm_exec_sessions s LEFT JOIN sys.dm_exec_requests r ON r.session_id = s.session_id \
             WHERE s.is_user_process = 1 ORDER BY s.session_id"
        }
        (Family::SqlServer, Users) => {
            "SELECT name, type_desc, is_disabled, default_database_name, create_date FROM sys.server_principals \
             WHERE type IN ('S', 'U', 'G', 'R') ORDER BY name"
        }
        (Family::SqlServer, Variables) => {
            "SELECT name, value, value_in_use, description FROM sys.configurations ORDER BY name"
        }
        (Family::Oracle, Sessions) => {
            "SELECT SID, SERIAL# AS SERIAL_NUMBER, USERNAME, STATUS, OSUSER, MACHINE, PROGRAM, SQL_ID, EVENT, LOGON_TIME \
             FROM V$SESSION WHERE TYPE = 'USER' ORDER BY SID"
        }
        (Family::Oracle, Users) => "SELECT USERNAME, USER_ID, CREATED FROM ALL_USERS ORDER BY USERNAME",
        (Family::Oracle, Variables) => {
            "SELECT NAME, DISPLAY_VALUE AS VALUE, ISDEFAULT, DESCRIPTION FROM V$PARAMETER ORDER BY NAME"
        }
        // The column names of Tibero's views differ between versions.
        (Family::Tibero, Sessions) => "SELECT * FROM V$SESSION",
        (Family::Tibero, Users) => "SELECT * FROM ALL_USERS",
        (Family::Tibero, Variables) => "SELECT * FROM V$PARAMETERS",
        (Family::Sqlite, Sessions) => "PRAGMA database_list",
        (Family::Sqlite, Users) => "SELECT name, type, tbl_name FROM sqlite_master ORDER BY type, name",
        (Family::Sqlite, Variables) => "PRAGMA compile_options",
        (Family::DuckDb, Sessions) => "SELECT * FROM duckdb_databases()",
        (Family::DuckDb, Users) => "SELECT schema_name, table_name, estimated_size, column_count FROM duckdb_tables()",
        (Family::DuckDb, Variables) => "SELECT name, value, description FROM duckdb_settings() ORDER BY name",
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionAction {
    /// Stops the running statement; the session stays connected.
    CancelQuery,
    /// Disconnects the session. The server rolls back its open transaction.
    Terminate,
}

/// `row` is a row of [`list_sql`]'s sessions or locks. `None` if the engine has no such action.
pub fn session_sql(db_type: DatabaseType, action: SessionAction, row: &[serde_json::Value]) -> Option<String> {
    let id = whole_number(row.first()?)?;
    Some(match (family(db_type)?, action) {
        (Family::Postgres, SessionAction::CancelQuery) => format!("SELECT pg_cancel_backend({id})"),
        (Family::Postgres, SessionAction::Terminate) => format!("SELECT pg_terminate_backend({id})"),
        (Family::MySql, SessionAction::CancelQuery) => format!("KILL QUERY {id}"),
        (Family::MySql, SessionAction::Terminate) | (Family::SqlServer, SessionAction::Terminate) => {
            format!("KILL {id}")
        }
        (Family::Oracle, SessionAction::Terminate) => {
            format!("ALTER SYSTEM KILL SESSION '{id},{}'", whole_number(row.get(1)?)?)
        }
        _ => return None,
    })
}

/// The server's answer says so when the session was already gone.
pub fn session_result(rows: &[Vec<serde_json::Value>]) -> Result<(), String> {
    match rows.first().and_then(|row| row.first()) {
        Some(value) if matches!(value.as_bool(), Some(false)) || value.as_str() == Some("f") => {
            Err("The server did not find that session, or it had already ended.".into())
        }
        _ => Ok(()),
    }
}

fn whole_number(value: &serde_json::Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.trim().parse().ok()).filter(|id| *id > 0)
}

/// An account: a PostgreSQL role, or a MySQL user at a host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub host: String,
}

impl Account {
    /// Reads the account from a row of [`list_sql`]'s users.
    pub fn from_row(db_type: DatabaseType, row: &[serde_json::Value]) -> Option<Self> {
        let text = |ix: usize| row.get(ix).and_then(|v| v.as_str()).map(str::to_string);
        match family(db_type)? {
            Family::Postgres => Some(Self { name: text(0)?, host: String::new() }),
            Family::MySql => Some(Self { name: text(0)?, host: text(1)? }),
            _ => None,
        }
    }

    pub fn label(&self) -> String {
        if self.host.is_empty() { self.name.clone() } else { format!("{}@{}", self.name, self.host) }
    }
}

/// Accounts can only be changed where DBX has verified statements for it.
pub fn can_manage_accounts(db_type: DatabaseType) -> bool {
    matches!(db_type, DatabaseType::Postgres | DatabaseType::Mysql)
}

pub fn accounts_have_hosts(db_type: DatabaseType) -> bool {
    family(db_type) == Some(Family::MySql)
}

#[derive(Clone, Debug)]
pub enum AccountChange {
    Create {
        password: String,
    },
    SetPassword {
        password: String,
    },
    Drop,
    Grant {
        privileges: String,
        database: String,
        table: String,
    },
    Revoke {
        privileges: String,
        database: String,
        table: String,
    },
    /// Makes the account a member of a role. PostgreSQL only.
    Join {
        role: String,
    },
    Leave {
        role: String,
    },
}

/// MySQL and MariaDB write roles differently, and MySQL also has to activate them.
pub fn has_role_membership(db_type: DatabaseType) -> bool {
    db_type == DatabaseType::Postgres
}

pub fn account_sql(db_type: DatabaseType, account: &Account, change: &AccountChange) -> Result<String, String> {
    if !can_manage_accounts(db_type) {
        return Err("Accounts of this database cannot be managed here.".into());
    }
    if account.name.trim().is_empty() {
        return Err("Enter a name.".into());
    }
    let mysql = db_type == DatabaseType::Mysql;
    let who = if mysql {
        let host = if account.host.trim().is_empty() { "%" } else { account.host.trim() };
        format!("{}@{}", mysql_text(&account.name), mysql_text(host))
    } else {
        pg_name(&account.name)
    };
    Ok(match change {
        AccountChange::Create { password } | AccountChange::SetPassword { password } if password.is_empty() => {
            return Err("Enter a password.".into());
        }
        AccountChange::Create { password } if mysql => {
            format!("CREATE USER {who} IDENTIFIED BY {}", mysql_text(password))
        }
        AccountChange::Create { password } => format!("CREATE ROLE {who} LOGIN PASSWORD {}", pg_text(password)),
        AccountChange::SetPassword { password } if mysql => {
            format!("ALTER USER {who} IDENTIFIED BY {}", mysql_text(password))
        }
        AccountChange::SetPassword { password } => format!("ALTER ROLE {who} PASSWORD {}", pg_text(password)),
        AccountChange::Drop => format!("DROP {} {who}", if mysql { "USER" } else { "ROLE" }),
        AccountChange::Grant { privileges, database, table } => {
            format!("GRANT {} ON {} TO {who}", privilege_list(privileges)?, target(mysql, database, table)?)
        }
        AccountChange::Revoke { privileges, database, table } => {
            format!("REVOKE {} ON {} FROM {who}", privilege_list(privileges)?, target(mysql, database, table)?)
        }
        AccountChange::Join { role } | AccountChange::Leave { role } if role.trim().is_empty() => {
            return Err("Enter a role.".into());
        }
        AccountChange::Join { .. } | AccountChange::Leave { .. } if !has_role_membership(db_type) => {
            return Err("Role membership of this database cannot be changed here.".into());
        }
        AccountChange::Join { role } => format!("GRANT {} TO {who}", pg_name(role.trim())),
        AccountChange::Leave { role } => format!("REVOKE {} FROM {who}", pg_name(role.trim())),
    })
}

/// Everything granted directly to the account.
pub fn grants_sql(db_type: DatabaseType, account: &Account) -> Option<String> {
    match db_type {
        DatabaseType::Mysql => {
            Some(format!("SHOW GRANTS FOR {}@{}", mysql_text(&account.name), mysql_text(&account.host)))
        }
        DatabaseType::Postgres => {
            let who = pg_text(&account.name);
            Some(format!(
                "SELECT kind, object, string_agg(privilege, ', ' ORDER BY privilege) AS privileges FROM (\
                 SELECT 'table' AS kind, n.nspname || '.' || c.relname AS object, a.privilege_type AS privilege, a.grantee \
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace, aclexplode(c.relacl) a \
                 UNION ALL SELECT 'schema', n.nspname, a.privilege_type, a.grantee FROM pg_namespace n, aclexplode(n.nspacl) a \
                 UNION ALL SELECT 'database', d.datname, a.privilege_type, a.grantee FROM pg_database d, aclexplode(d.datacl) a \
                 UNION ALL SELECT 'member of', r.rolname, 'MEMBER', m.member FROM pg_auth_members m JOIN pg_roles r ON r.oid = m.roleid\
                 ) g WHERE grantee = (SELECT oid FROM pg_roles WHERE rolname = {who}) GROUP BY kind, object ORDER BY kind, object"
            ))
        }
        _ => None,
    }
}

/// Keywords only, so that the text cannot smuggle in another clause.
fn privilege_list(text: &str) -> Result<String, String> {
    let names: Vec<String> = text
        .split(',')
        .map(|name| name.split_whitespace().collect::<Vec<_>>().join(" ").to_uppercase())
        .filter(|name| !name.is_empty())
        .collect();
    let word = |name: &String| name.bytes().all(|b| b.is_ascii_uppercase() || b == b' ' || b == b'_');
    if names.is_empty() || !names.iter().all(word) {
        return Err("Enter privileges separated by commas, such as SELECT, INSERT.".into());
    }
    Ok(names.join(", "))
}

/// The database (MySQL) or schema (PostgreSQL), and optionally one of its tables.
fn target(mysql: bool, database: &str, table: &str) -> Result<String, String> {
    let (database, table) = (database.trim(), table.trim());
    if database.is_empty() {
        return Err(if mysql { "Enter a database." } else { "Enter a schema." }.into());
    }
    let all = table.is_empty() || table == "*";
    Ok(match (mysql, all) {
        (true, true) => format!("{}.*", mysql_name(database)),
        (true, false) => format!("{}.{}", mysql_name(database), mysql_name(table)),
        (false, true) => format!("ALL TABLES IN SCHEMA {}", pg_name(database)),
        (false, false) => format!("TABLE {}.{}", pg_name(database), pg_name(table)),
    })
}

fn pg_name(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `E''` is not needed: with standard_conforming_strings, backslashes are plain text.
fn pg_text(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn mysql_name(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

fn mysql_text(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn account(name: &str, host: &str) -> Account {
        Account { name: name.into(), host: host.into() }
    }

    #[test]
    fn no_engine_is_sent_the_statements_of_another() {
        for tab in AdminTab::ALL {
            for db in [DatabaseType::Oracle, DatabaseType::Tibero] {
                let sql = list_sql(db, tab);
                assert!(!sql.is_some_and(|sql| sql.contains("PRAGMA")));
                assert!(sql.is_some() || tab == AdminTab::Locks, "{db:?} {tab:?}");
            }
            assert_eq!(list_sql(DatabaseType::Redis, tab), None);
        }
        assert!(list_sql(DatabaseType::Mysql, AdminTab::Sessions).expect("mysql").contains("PROCESSLIST"));
    }

    #[test]
    fn session_actions_take_only_numeric_ids() {
        let pg = |id| session_sql(DatabaseType::Postgres, SessionAction::Terminate, &[id]);
        assert_eq!(pg(json!(42)).as_deref(), Some("SELECT pg_terminate_backend(42)"));
        assert_eq!(pg(json!("42); DROP TABLE t; --")), None);
        assert_eq!(pg(json!(null)), None);
        let row = [json!("12"), json!("345")];
        let oracle = session_sql(DatabaseType::Oracle, SessionAction::Terminate, &row);
        assert_eq!(oracle.as_deref(), Some("ALTER SYSTEM KILL SESSION '12,345'"));
        assert_eq!(session_sql(DatabaseType::Tibero, SessionAction::Terminate, &row), None);
        assert!(session_result(&[vec![json!(false)]]).is_err());
        assert!(session_result(&[]).is_ok());
    }

    #[test]
    fn account_statements_quote_every_name_and_password() {
        let sql = |db, who: &Account, change| account_sql(db, who, &change).expect("sql");
        let password = r"p'w\".to_string();
        let odd = account("a\"b'c", "%");
        assert_eq!(
            sql(DatabaseType::Postgres, &odd, AccountChange::Create { password: password.clone() }),
            r#"CREATE ROLE "a""b'c" LOGIN PASSWORD 'p''w\'"#
        );
        assert_eq!(
            sql(DatabaseType::Mysql, &odd, AccountChange::SetPassword { password }),
            r#"ALTER USER 'a"b''c'@'%' IDENTIFIED BY 'p''w\\'"#
        );
        let grant = |privileges: &str, table: &str| AccountChange::Grant {
            privileges: privileges.into(),
            database: "shop".into(),
            table: table.into(),
        };
        let user = account("u", "");
        assert_eq!(
            sql(DatabaseType::Postgres, &user, grant("select,  insert", "")),
            r#"GRANT SELECT, INSERT ON ALL TABLES IN SCHEMA "shop" TO "u""#
        );
        assert_eq!(sql(DatabaseType::Mysql, &user, grant("SELECT", "t")), "GRANT SELECT ON `shop`.`t` TO 'u'@'%'");
        assert!(account_sql(DatabaseType::Postgres, &user, &grant("SELECT ON x TO y; --", "")).is_err());
        let empty = AccountChange::Create { password: String::new() };
        assert!(account_sql(DatabaseType::Postgres, &user, &empty).is_err());
        assert!(account_sql(DatabaseType::Tibero, &user, &AccountChange::Drop).is_err());
        let join = |role: &str| AccountChange::Join { role: role.into() };
        assert_eq!(sql(DatabaseType::Postgres, &user, join("a\"b")), r#"GRANT "a""b" TO "u""#);
        assert!(account_sql(DatabaseType::Postgres, &user, &join(" ")).is_err());
        assert!(account_sql(DatabaseType::Mysql, &user, &join("r")).is_err());
    }
}
