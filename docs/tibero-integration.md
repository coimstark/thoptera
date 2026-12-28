# Tibero 7

The driver, `crates/dbx-driver-tibero` in [our fork of DBX](https://github.com/coimstark/dbx/tree/thoptera), uses [`tibero-rs`](https://github.com/coimstark/tibero-rs), our own Rust SDK (`tibero`). Since 0.5 the SDK speaks Tibero's network protocol itself, so host, port, database, user and password are enough on every platform. There is no JDBC, JVM or ODBC. The protocol is described in the SDK's [`protocol.md`](https://github.com/coimstark/tibero-rs/blob/main/docs/protocol.md).

## Three ways to connect

| | Built-in client | Vendor's library | External driver |
|---|---|---|---|
| Used when | Always, unless one of the others is set | Native Lib Dir is set in the connection | Driver Host is set in the connection |
| Needs | Nothing | A Tibero client for this computer | `dbx-tibero-driver` in the `PATH` of the other computer |
| Runs | In the process, up to 4 connections | In the process, one worker thread for each of up to 4 connections | The same driver code in that program, over SSH |

The last two are options from before the built-in client. They stay until it has shown the same correctness for writing too, and are on the Advanced tab of the connection.

TLS follows the SSL tab. The certificate is checked, with a CA file if one is given, unless "Encrypt only" is chosen. The vendor's library takes TLS from a DSN file with `PROTOCOL=TCPS` instead, and an external driver refuses the setting, so that no connection is unencrypted by mistake.

### Database and schemas

The server accepts only its own `DB_NAME`, so a connection reaches the one database it was set up with. A schema is a user of that database. The tree shows the configured database with its schemas, all of them share one pool, and the name of a schema never replaces the database, as with Oracle. A statement that belongs to a schema runs after `ALTER SESSION SET CURRENT_SCHEMA`, and a connection that was changed this way is set back before it serves another schema. An external driver has no such step: names without a schema belong to the login there.

### External driver

`dbx-tibero-driver` speaks DBX's external-driver protocol, version 2, on standard input and output (`src/driver.rs`; the other side is `src/external.rs`). Install it with `cargo install --git https://github.com/coimstark/dbx --branch thoptera --locked dbx-driver-tibero`.

- SSH runs without questions (`BatchMode`): the host key must be known and the login must use a key or agent. The password of the database goes through the encrypted channel, never into an argument.
- The database is reached from the driver host. A tunnel or proxy on the same connection is refused.
- Native Lib Dir is then a folder on the driver host.
- `DBX_TIBERO_DRIVER` holds a command that starts the driver another way, such as `docker run -i …`. It is read only from the environment, never from a connection, so an imported connection cannot start a program.
- A lost driver ends its transactions. The next statement starts a new one; nothing is sent again.

## Platforms

The state of the SDK's built-in client on each platform is in the table of its README. What was checked through this driver and the app, and when, is in [`ledger.md`](ledger.md).

## Verifying against a server

Read-only check, run in the fork. It runs synthetic `SELECT … FROM DUAL` statements and dictionary reads on a read-only connection, with no DDL or DML. It prints step names, pass or fail, and at most a vendor error code.

```bash
export DBX_TIBERO_ENV_FILE=/path/to/file.env     # TIBERO_HOST, _PORT, _DATABASE, _USER, _PASSWORD
cargo test -p dbx-driver-tibero --test native_tibero_read_only -- --ignored --nocapture
```

The same checks run with the vendor's library when `TIBERO_NATIVE_LIB_DIR` names its folder, and through an external driver when `DBX_TIBERO_DRIVER_HOST=user@host` or `DBX_TIBERO_DRIVER` is set.

The recovery checks put a proxy on 127.0.0.1 of the computer that runs the test, so the driver must be able to reach it there.

`tests/native_tibero.rs` creates and drops one table. It needs `TIBERO_INTEGRATION_ALLOW_DDL=1` and an authorized disposable database.

## Behaviour

- A read-only connection refuses writes in the driver as well as in DBX core.
- A cancelled or timed-out write is reported as "outcome unknown" and is never repeated. Client cancellation does not prove that the server stopped.
- Grid saves run in one transaction on one connection and roll back on the first error.
- With the vendor's library, all servers of the process share one `tbdsn.tbr`. The file is unlinked and reachable only through the process itself.
- CLOB, BLOB and long columns are read in pieces. The grid reads a limited result and says when it was cut. An export has no limit.
- Repeated column names are shown as the server returns them. An empty result has its columns.
- A lost connection is an error for the query that met it. The next query gets a new connection. An open transaction ends and is never moved.

## Unverified assumptions and limits

- Columns that hold a cursor are not supported by the built-in client.
- TLS was tested against a server of our own only; the Tibero server at hand offers none.
- `PLAN_TABLE` exists and is writable for Explain.
- `ALL_*` dictionary views behave as the SQL in `sql_catalog.rs` expects.
- Commit of a change has never run against a server. Begin, read and rollback have.
- Server administration selects from `V$SESSION`, `ALL_USERS` and `V$PARAMETERS`. The view names are assumptions. Sessions cannot be ended from the app.
