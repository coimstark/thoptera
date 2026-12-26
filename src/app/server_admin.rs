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
        (Family::MySql, Users) => {
            // Only MariaDB reads what is behind M!: there a role is another kind of account.
            "SELECT User AS user, Host AS host, plugin /*M!, is_role */ FROM mysql.user ORDER BY User, Host"
        }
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
        (Family::Oracle, Users) => {
            "SELECT USERNAME AS NAME, 'USER' AS KIND, ACCOUNT_STATUS, PROFILE, DEFAULT_TABLESPACE, TEMPORARY_TABLESPACE \
             FROM DBA_USERS UNION ALL SELECT ROLE, 'ROLE', NULL, NULL, NULL, NULL FROM DBA_ROLES ORDER BY 2 DESC, 1"
        }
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

/// What an account without access to the whole dictionary may read instead of [`list_sql`].
/// The answer is incomplete, and whoever shows it has to say so.
pub fn limited_list_sql(db_type: DatabaseType, tab: AdminTab) -> Option<&'static str> {
    (family(db_type)? == Family::Oracle && tab == AdminTab::Users).then_some(
        "SELECT USERNAME AS NAME, 'USER' AS KIND FROM ALL_USERS \
         UNION ALL SELECT DISTINCT GRANTED_ROLE, 'ROLE' FROM USER_ROLE_PRIVS ORDER BY 2 DESC, 1",
    )
}

/// The server refused to show a view, or hides it. Any other failure is a failure.
pub fn is_access_refused(error: &str) -> bool {
    error.contains("ORA-01031") || error.contains("ORA-00942")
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

/// An account: a PostgreSQL role, a MySQL user at a host, a SQL Server login or server role, or
/// an Oracle user or role.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub host: String,
    /// A role of MariaDB, SQL Server or Oracle. The other engines do not tell roles from users.
    pub is_role: bool,
}

impl Account {
    /// Reads the account from a row of [`list_sql`]'s users.
    pub fn from_row(db_type: DatabaseType, row: &[serde_json::Value]) -> Option<Self> {
        let text = |ix: usize| row.get(ix).and_then(|v| v.as_str()).map(str::to_string);
        match family(db_type)? {
            Family::Postgres => Some(Self { name: text(0)?, ..Self::default() }),
            Family::MySql => Some(Self { name: text(0)?, host: text(1)?, is_role: text(3).as_deref() == Some("Y") }),
            Family::SqlServer => {
                Some(Self { name: text(0)?, is_role: text(1).as_deref() == Some("SERVER_ROLE"), ..Self::default() })
            }
            Family::Oracle => {
                Some(Self { name: text(0)?, is_role: text(1).as_deref() == Some("ROLE"), ..Self::default() })
            }
            _ => None,
        }
    }

    pub fn label(&self) -> String {
        if self.host.is_empty() { self.name.clone() } else { format!("{}@{}", self.name, self.host) }
    }
}

pub fn can_manage_accounts(db_type: DatabaseType) -> bool {
    matches!(db_type, DatabaseType::Postgres | DatabaseType::Mysql | DatabaseType::SqlServer | DatabaseType::Oracle)
}

/// Privileges on objects. A SQL Server login has none itself, only its user in each database.
pub fn can_grant_privileges(db_type: DatabaseType) -> bool {
    matches!(db_type, DatabaseType::Postgres | DatabaseType::Mysql | DatabaseType::Oracle)
}

/// Whether a new account needs a privilege before it can log in.
pub fn login_needs_grant(db_type: DatabaseType) -> bool {
    db_type == DatabaseType::Oracle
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
    CreateRole,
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
    /// Makes the account a member of a role.
    Join {
        role: String,
    },
    Leave {
        role: String,
    },
    /// Makes a granted role active when the account logs in. MySQL and MariaDB only.
    DefaultRole {
        role: String,
    },
}

/// Elsewhere a membership counts as soon as the member logs in.
pub fn has_default_roles(db_type: DatabaseType) -> bool {
    db_type == DatabaseType::Mysql
}

/// The account as a statement names it.
pub(super) fn grantee(db_type: DatabaseType, account: &Account) -> Result<String, String> {
    Ok(match db_type {
        DatabaseType::Oracle => oracle_name(&account.name)?,
        DatabaseType::SqlServer => mssql_name(&account.name),
        DatabaseType::Mysql if account.is_role => mysql_text(&account.name),
        DatabaseType::Mysql => {
            let host = if account.host.trim().is_empty() { "%" } else { account.host.trim() };
            format!("{}@{}", mysql_text(&account.name), mysql_text(host))
        }
        _ => pg_name(&account.name),
    })
}

pub fn account_sql(db_type: DatabaseType, account: &Account, change: &AccountChange) -> Result<String, String> {
    if !can_manage_accounts(db_type) {
        return Err("Accounts of this database cannot be managed here.".into());
    }
    if account.name.trim().is_empty() {
        return Err("Enter a name.".into());
    }
    if db_type == DatabaseType::Oracle {
        return oracle_account_sql(account, change);
    }
    let mysql = db_type == DatabaseType::Mysql;
    let sql_server = db_type == DatabaseType::SqlServer;
    let who = grantee(db_type, account)?;
    Ok(match change {
        AccountChange::Create { password } | AccountChange::SetPassword { password } if password.is_empty() => {
            return Err("Enter a password.".into());
        }
        AccountChange::Create { password } if mysql => {
            format!("CREATE USER {who} IDENTIFIED BY {}", mysql_text(password))
        }
        AccountChange::Create { password } if sql_server => {
            format!("CREATE LOGIN {who} WITH PASSWORD = {}", mssql_text(password))
        }
        AccountChange::SetPassword { password } if sql_server => {
            format!("ALTER LOGIN {who} WITH PASSWORD = {}", mssql_text(password))
        }
        AccountChange::Create { password } => format!("CREATE ROLE {who} LOGIN PASSWORD {}", pg_text(password)),
        AccountChange::SetPassword { password } if mysql => {
            format!("ALTER USER {who} IDENTIFIED BY {}", mysql_text(password))
        }
        AccountChange::SetPassword { password } => format!("ALTER ROLE {who} PASSWORD {}", pg_text(password)),
        AccountChange::CreateRole => format!("CREATE {} {who}", if sql_server { "SERVER ROLE" } else { "ROLE" }),
        AccountChange::Drop => {
            let kind = match (mysql, sql_server, account.is_role) {
                (true, _, false) => "USER",
                (_, true, false) => "LOGIN",
                (_, true, true) => "SERVER ROLE",
                _ => "ROLE",
            };
            format!("DROP {kind} {who}")
        }
        AccountChange::Grant { .. } | AccountChange::Revoke { .. } if !can_grant_privileges(db_type) => {
            return Err("Privileges of this database cannot be changed here.".into());
        }
        AccountChange::Grant { privileges, database, table } => {
            format!("GRANT {} ON {} TO {who}", privilege_list(privileges)?, target(mysql, database, table)?)
        }
        AccountChange::Revoke { privileges, database, table } => {
            format!("REVOKE {} ON {} FROM {who}", privilege_list(privileges)?, target(mysql, database, table)?)
        }
        AccountChange::Join { role } | AccountChange::Leave { role } | AccountChange::DefaultRole { role }
            if role.trim().is_empty() =>
        {
            return Err("Enter a role.".into());
        }
        AccountChange::Join { role } if sql_server => {
            format!("ALTER SERVER ROLE {} ADD MEMBER {who}", mssql_name(role.trim()))
        }
        AccountChange::Leave { role } if sql_server => {
            format!("ALTER SERVER ROLE {} DROP MEMBER {who}", mssql_name(role.trim()))
        }
        AccountChange::Join { role } => format!("GRANT {} TO {who}", role_name(mysql, role.trim())),
        AccountChange::Leave { role } => format!("REVOKE {} FROM {who}", role_name(mysql, role.trim())),
        AccountChange::DefaultRole { role } if !has_default_roles(db_type) || role.contains("*/") => {
            return Err("This role cannot be made a default role here.".into());
        }
        // MySQL activates all roles that were granted, MariaDB knows one default role.
        // Each reads its own of the two comments.
        AccountChange::DefaultRole { role } => {
            format!("SET DEFAULT ROLE /*!80000 ALL TO */ /*M! {} FOR */ {who}", mysql_text(role.trim()))
        }
    })
}

fn oracle_account_sql(account: &Account, change: &AccountChange) -> Result<String, String> {
    let who = || oracle_name(&account.name);
    let privileges = |privileges: &str, schema: &str, object: &str| {
        let privileges = privilege_list(privileges)?;
        Ok::<_, String>(match (schema.trim(), object.trim()) {
            ("", "") => privileges,
            ("", _) => return Err("Enter the schema of the object.".into()),
            (_, "") => return Err("Enter an object, or leave the schema empty for system privileges.".into()),
            (schema, object) => format!("{privileges} ON {}.{}", oracle_typed(schema)?, oracle_typed(object)?),
        })
    };
    let role = |role: &str| match oracle_typed(role)? {
        role if role == who()? => Err("A role cannot be a member of itself.".to_string()),
        role => Ok(role),
    };
    Ok(match change {
        AccountChange::Create { password } => {
            format!("CREATE USER {} IDENTIFIED BY {}", oracle_typed(&account.name)?, oracle_password(password)?)
        }
        AccountChange::SetPassword { password } => {
            format!("ALTER USER {} IDENTIFIED BY {}", who()?, oracle_password(password)?)
        }
        AccountChange::CreateRole => format!("CREATE ROLE {}", oracle_typed(&account.name)?),
        // Without CASCADE: the server refuses to drop a user that still owns objects.
        AccountChange::Drop => format!("DROP {} {}", if account.is_role { "ROLE" } else { "USER" }, who()?),
        AccountChange::Grant { privileges: names, database, table } => {
            format!("GRANT {} TO {}", privileges(names, database, table)?, who()?)
        }
        AccountChange::Revoke { privileges: names, database, table } => {
            format!("REVOKE {} FROM {}", privileges(names, database, table)?, who()?)
        }
        AccountChange::Join { role: name } => format!("GRANT {} TO {}", role(name)?, who()?),
        AccountChange::Leave { role: name } => format!("REVOKE {} FROM {}", role(name)?, who()?),
        AccountChange::DefaultRole { .. } => return Err("This role cannot be made a default role here.".into()),
    })
}

/// A name as the server returned it. Oracle has no way to write a double quote in a name.
pub(super) fn oracle_name(name: &str) -> Result<String, String> {
    if name.is_empty() || name.contains(['"', '\0', '\r', '\n']) {
        return Err("Oracle does not allow this name.".into());
    }
    Ok(format!("\"{name}\""))
}

/// A name as Oracle reads it when it is typed: upper case, unless it is in double quotes.
pub(super) fn oracle_typed(text: &str) -> Result<String, String> {
    let text = text.trim();
    if let Some(exact) = text.strip_prefix('"').and_then(|text| text.strip_suffix('"')) {
        return oracle_name(exact);
    }
    let plain = text.starts_with(|c: char| c.is_ascii_alphabetic())
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"_$#".contains(&b));
    if !plain {
        return Err("Enter a name. Put it in double quotes if it has lower case letters or special characters.".into());
    }
    oracle_name(&text.to_ascii_uppercase())
}

fn oracle_password(password: &str) -> Result<String, String> {
    match password {
        "" => Err("Enter a password.".into()),
        _ if password.contains(['"', '\0', '\r', '\n']) => {
            Err("Oracle does not allow double quotes or line breaks in a password.".into())
        }
        _ => Ok(format!("\"{password}\"")),
    }
}

/// Everything granted directly to the account.
pub fn grants_sql(db_type: DatabaseType, account: &Account) -> Option<String> {
    match db_type {
        DatabaseType::Mysql if account.is_role => Some(format!("SHOW GRANTS FOR {}", mysql_text(&account.name))),
        DatabaseType::Mysql => {
            Some(format!("SHOW GRANTS FOR {}@{}", mysql_text(&account.name), mysql_text(&account.host)))
        }
        DatabaseType::SqlServer => {
            let who = mssql_text(&account.name);
            Some(format!(
                "SELECT 'member of' AS kind, r.name AS object, 'MEMBER' AS privileges FROM sys.server_role_members m \
                 JOIN sys.server_principals r ON r.principal_id = m.role_principal_id \
                 JOIN sys.server_principals p ON p.principal_id = m.member_principal_id WHERE p.name = {who} \
                 UNION ALL SELECT 'server', g.permission_name, g.state_desc FROM sys.server_permissions g \
                 JOIN sys.server_principals p ON p.principal_id = g.grantee_principal_id WHERE p.name = {who} \
                 ORDER BY kind, object"
            ))
        }
        DatabaseType::Oracle => {
            let who = pg_text(&account.name);
            Some(format!(
                "SELECT 'member of' AS KIND, GRANTED_ROLE AS OBJECT, 'MEMBER' AS PRIVILEGE, ADMIN_OPTION AS GRANTABLE \
                 FROM DBA_ROLE_PRIVS WHERE GRANTEE = {who} \
                 UNION ALL SELECT 'system', NULL, PRIVILEGE, ADMIN_OPTION FROM DBA_SYS_PRIVS WHERE GRANTEE = {who} \
                 UNION ALL SELECT 'object', OWNER || '.' || TABLE_NAME, PRIVILEGE, GRANTABLE FROM DBA_TAB_PRIVS \
                 WHERE GRANTEE = {who} \
                 UNION ALL SELECT 'column', OWNER || '.' || TABLE_NAME || '.' || COLUMN_NAME, PRIVILEGE, GRANTABLE \
                 FROM DBA_COL_PRIVS WHERE GRANTEE = {who} ORDER BY 1, 2, 3"
            ))
        }
        DatabaseType::Postgres => {
            let who = pg_text(&account.name);
            Some(format!(
                "SELECT kind, object, string_agg(privilege, ', ' ORDER BY privilege) AS privileges FROM (\
                 SELECT 'table' AS kind, n.nspname || '.' || c.relname AS object, a.privilege_type AS privilege, a.grantee \
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace, aclexplode(c.relacl) a \
                 UNION ALL SELECT 'column', n.nspname || '.' || c.relname || '.' || t.attname, a.privilege_type, a.grantee \
                 FROM pg_attribute t JOIN pg_class c ON c.oid = t.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace, \
                 aclexplode(t.attacl) a WHERE NOT t.attisdropped \
                 UNION ALL SELECT 'schema', n.nspname, a.privilege_type, a.grantee FROM pg_namespace n, aclexplode(n.nspacl) a \
                 UNION ALL SELECT 'database', d.datname, a.privilege_type, a.grantee FROM pg_database d, aclexplode(d.datacl) a \
                 UNION ALL SELECT 'member of', r.rolname, 'MEMBER', m.member FROM pg_auth_members m JOIN pg_roles r ON r.oid = m.roleid\
                 ) g WHERE grantee = (SELECT oid FROM pg_roles WHERE rolname = {who}) GROUP BY kind, object ORDER BY kind, object"
            ))
        }
        _ => None,
    }
}

/// What the logged-in account may read instead of [`grants_sql`]. As incomplete as
/// [`limited_list_sql`].
pub fn limited_grants_sql(db_type: DatabaseType, account: &Account) -> Option<String> {
    (db_type == DatabaseType::Oracle).then(|| {
        let who = pg_text(&account.name);
        format!(
            "SELECT 'member of' AS KIND, GRANTED_ROLE AS OBJECT, 'MEMBER' AS PRIVILEGE, ADMIN_OPTION AS GRANTABLE \
             FROM USER_ROLE_PRIVS WHERE USERNAME = {who} \
             UNION ALL SELECT 'member of', GRANTED_ROLE, 'MEMBER', ADMIN_OPTION FROM ROLE_ROLE_PRIVS WHERE ROLE = {who} \
             UNION ALL SELECT 'system', NULL, PRIVILEGE, ADMIN_OPTION FROM USER_SYS_PRIVS WHERE USERNAME = {who} \
             UNION ALL SELECT 'system', NULL, PRIVILEGE, ADMIN_OPTION FROM ROLE_SYS_PRIVS WHERE ROLE = {who} \
             UNION ALL SELECT 'object', TABLE_SCHEMA || '.' || TABLE_NAME, PRIVILEGE, GRANTABLE FROM ALL_TAB_PRIVS \
             WHERE GRANTEE = {who} ORDER BY 1, 2, 3"
        )
    })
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

/// MySQL keeps roles as accounts: `reader`, or `reader@host`. MariaDB's have no host.
fn role_name(mysql: bool, role: &str) -> String {
    match role.rsplit_once('@') {
        Some((name, host)) if mysql => format!("{}@{}", mysql_text(name), mysql_text(host)),
        _ if mysql => mysql_text(role),
        _ => pg_name(role),
    }
}

fn mssql_name(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

fn mssql_text(text: &str) -> String {
    format!("N'{}'", text.replace('\'', "''"))
}

pub(super) fn pg_name(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `E''` is not needed: with standard_conforming_strings, backslashes are plain text.
pub(super) fn pg_text(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

pub(super) fn mysql_name(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

pub(super) fn mysql_text(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn account(name: &str, host: &str) -> Account {
        Account { name: name.into(), host: host.into(), is_role: false }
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
        assert_eq!(sql(DatabaseType::Mysql, &user, join("r")), "GRANT 'r' TO 'u'@'%'");
        assert_eq!(sql(DatabaseType::Mysql, &user, join("r@local'")), "GRANT 'r'@'local''' TO 'u'@'%'");
        let sql_server = |change| sql(DatabaseType::SqlServer, &account("a]b", ""), change);
        assert_eq!(sql_server(join("r]")), "ALTER SERVER ROLE [r]]] ADD MEMBER [a]]b]");
        assert_eq!(sql_server(AccountChange::Drop), "DROP LOGIN [a]]b]");
        assert_eq!(
            sql_server(AccountChange::Create { password: "p'w".into() }),
            "CREATE LOGIN [a]]b] WITH PASSWORD = N'p''w'"
        );
        assert!(account_sql(DatabaseType::SqlServer, &user, &grant("SELECT", "")).is_err());
        let role = Account { is_role: true, ..account("r", "") };
        assert_eq!(sql(DatabaseType::Mysql, &role, AccountChange::Drop), "DROP ROLE 'r'");
        let default = |role: &str| AccountChange::DefaultRole { role: role.into() };
        assert!(account_sql(DatabaseType::Mysql, &user, &default("*/ x")).is_err());
        assert!(account_sql(DatabaseType::Postgres, &user, &default("r")).is_err());
    }

    #[test]
    fn oracle_accounts_follow_its_rules_for_names() {
        let row = |name: &str, kind: &str| Account::from_row(DatabaseType::Oracle, &[json!(name), json!(kind)]);
        let clerk = row("Clerk", "USER").expect("user");
        let team = row("TEAM", "ROLE").expect("role");
        let sql = |who: &Account, change: AccountChange| account_sql(DatabaseType::Oracle, who, &change);
        let password = |text: &str| AccountChange::Create { password: text.into() };
        let typed = |name: &str| account(name, "");
        // What is typed is read as Oracle reads it, what was listed is taken as it is.
        assert_eq!(sql(&typed("clerk"), password("p'w ;")).unwrap(), r#"CREATE USER "CLERK" IDENTIFIED BY "p'w ;""#);
        assert_eq!(sql(&typed("\"Clerk\""), AccountChange::CreateRole).unwrap(), r#"CREATE ROLE "Clerk""#);
        assert_eq!(sql(&clerk, AccountChange::Drop).unwrap(), r#"DROP USER "Clerk""#);
        assert_eq!(sql(&team, AccountChange::Drop).unwrap(), r#"DROP ROLE "TEAM""#);
        assert!(sql(&typed("a b"), AccountChange::CreateRole).is_err());
        assert!(sql(&typed("a\" x"), AccountChange::Drop).is_err());
        for text in ["", "a\"b", "a\nb"] {
            assert!(sql(&typed("clerk"), password(text)).is_err(), "{text:?}");
        }
        let grant = |names: &str, schema: &str, object: &str| {
            let (privileges, database, table) = (names.into(), schema.into(), object.into());
            sql(&clerk, AccountChange::Grant { privileges, database, table })
        };
        assert_eq!(grant("create  session", "", "").unwrap(), r#"GRANT CREATE SESSION TO "Clerk""#);
        assert_eq!(grant("select", "shop", "\"Child\"").unwrap(), r#"GRANT SELECT ON "SHOP"."Child" TO "Clerk""#);
        assert!(grant("select", "shop", "").is_err());
        assert!(grant("select", "", "child").is_err());
        let (join, leave) = (
            |role: &str| AccountChange::Join { role: role.into() },
            |role: &str| AccountChange::Leave { role: role.into() },
        );
        assert_eq!(sql(&clerk, join("team")).unwrap(), r#"GRANT "TEAM" TO "Clerk""#);
        assert_eq!(sql(&clerk, leave("team")).unwrap(), r#"REVOKE "TEAM" FROM "Clerk""#);
        assert!(sql(&team, join("team")).is_err());
    }

    #[test]
    fn a_limited_list_only_replaces_one_that_was_refused() {
        assert!(is_access_refused("ORA-00942: table or view does not exist"));
        assert!(!is_access_refused("ORA-03113: end-of-file on communication channel"));
        let user = account("O'NEIL", "");
        for db in [DatabaseType::Postgres, DatabaseType::Mysql, DatabaseType::SqlServer, DatabaseType::Tibero] {
            assert_eq!(limited_list_sql(db, AdminTab::Users), None);
            assert_eq!(limited_grants_sql(db, &user), None);
        }
        assert_eq!(limited_list_sql(DatabaseType::Oracle, AdminTab::Sessions), None);
        assert!(!limited_list_sql(DatabaseType::Oracle, AdminTab::Users).expect("limited").contains("DBA_"));
        for sql in [grants_sql(DatabaseType::Oracle, &user), limited_grants_sql(DatabaseType::Oracle, &user)] {
            assert!(sql.expect("grants").contains("= 'O''NEIL'"));
        }
    }
}
