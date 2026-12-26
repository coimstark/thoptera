# Feature parity: DBX v0.6.85 to Thoptera

Derived from source. `core` is `crates/dbx-core/src`, `app` is `apps/native-desktop/src/app`, `ui` is `apps/native-desktop/src/features`.

Status words are defined in [`AGENTS.md`](../../AGENTS.md). "Inherited" marks code from before the takeover that compiles but was not exercised since.

| Capability | DBX source | Thoptera entry point and path | Status and evidence | Gaps |
|---|---|---|---|---|
| Connections, URI parsing, test | `core/connection` | Connection button → `ui/connections` → `app::connect_connection` | Live verified: SQLite, PostgreSQL with password, saving a server connection, invalid input refused. Automatically tested: PostgreSQL, MariaDB, Redis, SQLite, unknown URI parameters are kept, nothing stays from an earlier URI. A password that is not saved is not in the profile | |
| SSH, TLS, proxies | `core/connection`, transport layers | Connection editor tabs → `connections/tls`, `connections/proxy` | Automatically tested against real servers: SSH with unknown, remembered and changed key; certificates and host names on PostgreSQL, MariaDB and Redis; an HTTP proxy with a password in front of SSH and TLS. Live verified: SSH, SSL tab, Proxy tab | TLS on SQL Server and MongoDB, SOCKS5, HTTP tunnel and the Navicat and SQLyog scripts were never run against a server |
| Credential storage | `core/persistence/secret_codec` | `app::save_connection` | Automatically tested. The password was absent from `dbx.db` and the log | Keychain behaviour after the rename is unverified on macOS |
| Object tree | `core/schema` | `ui/explorer` | Live verified: several databases, schemas, tables, functions | Drag and drop, multi-select |
| Objects list and actions | `dbx-sql-schema/db_admin_sql`, `duplicate_table` | Objects tab → `ui/objects` | Automatically tested: the statements for dropping, renaming and emptying; duplicating with and without rows on PostgreSQL. Live verified on SQLite: rename, empty, duplicate | |
| SQL editor, run, cancel, snippets | `core/query` | New Query → `app::query_ops` | Live verified, also own snippets. Automatically tested: server-side cancel on PostgreSQL; a failed statement of a batch is reported as such | Visual query builder |
| Explain | `core/query/plugin_plan` | Query → Explain → `query/plan` | Plan as a tree or as sent. Automatically tested: PostgreSQL (run), SQLite and MySQL formats (parsing). Live verified: SQLite | Other engines show the text the server sent |
| Manual transactions | `core/query` | Query toolbar → `begin_manual_tx` | Automatically tested (PostgreSQL). Tibero: read-only transactions live verified, writes not | |
| Data grid: paging, sort, filter | `dbx-sql/data_grid_sql` | Table tab → `fetch_table_page` | Live verified. Automatically tested on 1 M SQLite rows, PostgreSQL, MariaDB; the way from a foreign key to its row, the cell menu by keyboard, filters by value and frozen columns | The cell menu was not opened by mouse in the window: the test tools cannot right-click |
| Data grid: edit, insert, delete, paste | `dbx-sql/data_grid_sql` | Double-click a cell, then Commit → `apply_grid_save` | Live verified on PostgreSQL. Automatically tested on SQLite, PostgreSQL, MariaDB; pasting several cells automatically tested | |
| Table designer | `dbx-sql-schema/table_structure_sql` | Design Table → `schema/column_draft`, `key_drafts` | Automatically tested: unedited tables propose no DDL (SQLite, PostgreSQL, MariaDB); indexes, foreign keys and checks are added, changed and dropped (PostgreSQL, MariaDB); columns are moved (MariaDB). Live verified: adding and changing an index | Moving existing columns works only where DBX writes it: MySQL and ClickHouse. Checks can be changed on PostgreSQL, openGauss, MySQL 8.0.16+, MariaDB, SQL Server, Oracle and Tibero; only PostgreSQL and MariaDB were tested. Triggers are read-only |
| Schema and data compare | `dbx-sql-schema/schema_diff` | Tools menu → `schema/diff`, `data_compare` | Automatically tested on PostgreSQL: tables, indexes, foreign keys, triggers, views, a schema per side, and an unreadable side is an error | Data compare is inherited. The schema fields were not used in the window |
| ER diagram, docs export | `core/data/docs` | Model button → `ui/diagrams` | Live verified | Editing the model |
| Transfer | `core/transfer_runner` | Transfer button → `app::run_database_transfer` | Automatically tested on SQLite and PostgreSQL: append, replace, refused self-copy, column mapping, swap. Table picker live verified | Mapping dialog not checked in the window |
| CSV, JSON, XLSX import; CSV export | `core/data` | Transfer tab → `plan_import`, `run_import` | Live verified and automatically tested on PostgreSQL: exact values, mapping, editable types, DDL preview | |
| Backup, restore, schedules | `core/scheduled_backup`, `core/data/sql_file_import` | Backup button → `BackupService` in process | Automatically tested: a dump is restored into an empty database and compared, on PostgreSQL and on MariaDB with a view, a trigger and a foreign key. Schedules every few hours, daily and weekly, with a number of backups to keep, are live verified as saved, listed and deleted. The background worker is live verified on Linux | The login job was never registered on a real desktop. Restore on other servers was not run |
| Users and privileges | `databaseUserAdmin.ts` (statements) | User button → `app::server_admin` | Automatically tested on PostgreSQL and MariaDB: create, password, grant, revoke, delete; role membership on PostgreSQL. Live verified: create | Role membership elsewhere; column privileges; other engines list accounts only |
| Server sessions, locks, settings | process list drivers | Tools menu or User button → `app::server_admin` | Automatically tested on PostgreSQL and MariaDB: list, end a session, name the session that blocks others | SQL Server, Oracle, Tibero, DuckDB: statements never run |
| Monitoring | `core/driver_runtime` | Monitor button | Live verified: shows this app's connections and runtimes | |
| Redis | `core/query/redis_ops` | `ui/nosql/redis` | Automatically tested against a real server | |
| MongoDB, vector, KV, messaging | `core` document, vector, consul, mq | `ui/nosql`, `ui/messaging` | Inherited, never run against a server | |
| AI assistant | `core/ai` | AI button | Unit-tested: read-only by default, tool approval | No live provider was used |
| Plugins | `dbx-plugin-runtime` | Others → Plugins | Unit-tested | HTML workbenches open `dbx-web` in a browser and need it to be running |
| CLI, MCP, web | `dbx-cli`, `dbx-mcp`, `dbx-web` | Separate binaries | Compiled | They read Thoptera's profile only if `DBX_DATA_DIR` points to it |
| Tibero 7 | not in DBX | `dbx-driver-tibero` → `tibero-rs` | See [`tibero-integration.md`](tibero-integration.md). Reads live verified on Linux x86_64; writes not | |

## Not available in Thoptera

These DBX commands have no native screen: cloud sync, PL/SQL debugger, Oracle Data Pump, Dameng dump, MongoDB dump, Redis pub/sub, Salesforce OAuth, shortcut recording.

The provider list comes from DBX's manifest. A provider being listed does not mean it was tested here. Only the engines named above were.
