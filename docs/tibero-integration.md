# Tibero 7

The driver, `crates/dbx-driver-tibero` in [our fork of DBX](https://github.com/coimstark/dbx/tree/thoptera), uses [`tibero-rs`](https://github.com/coimstark/tibero-rs), our own Rust SDK (`tibero`). Since 0.5 the SDK speaks Tibero's network protocol itself, so host, port, database, user and password are enough on every platform. There is no JDBC, JVM or ODBC. The protocol is described in the SDK's [`protocol.md`](https://github.com/coimstark/tibero-rs/blob/main/docs/protocol.md).

## The connection

The client runs in the process and opens up to 4 connections. There is one way to connect. The vendor's library and the external driver over SSH were options until 0.1.3 and are gone since 0.1.4: the built-in client gives the same values and errors, writes included, and the external driver could run a statement in the wrong schema. A Tibero server that only another computer can reach is reached through an SSH tunnel, as with every other database. An old connection that names a driver host is refused with that advice instead of connecting some other way. The SDK itself keeps its backend for the vendor's library.

The Advanced tab can name an alias in a DSN file (`tbdsn.tbr`) instead of host and port.

TLS follows the SSL tab. The certificate is checked, with a CA file if one is given, unless "Encrypt only" is chosen.

### Database and schemas

The server accepts only its own `DB_NAME`, so a connection reaches the one database it was set up with. A schema is a user of that database. The tree shows the configured database with its schemas, all of them share one pool, and the name of a schema never replaces the database, as with Oracle. A statement that belongs to a schema runs after `ALTER SESSION SET CURRENT_SCHEMA`, and a connection that was changed this way is set back before it serves another schema.

## Platforms

The state of the SDK's built-in client on each platform is in the table of its README. What was checked through this driver and the app, and when, is in [`ledger.md`](ledger.md).

## Verifying against a server

Read-only check, run in the fork. It runs synthetic `SELECT … FROM DUAL` statements and dictionary reads on a read-only connection, with no DDL or DML. It prints step names, pass or fail, and at most a vendor error code.

```bash
export DBX_TIBERO_ENV_FILE=/path/to/file.env     # TIBERO_HOST, _PORT, _DATABASE, _USER, _PASSWORD
cargo test -p dbx-driver-tibero --test native_tibero_read_only -- --ignored --nocapture
```

The recovery checks put a proxy on 127.0.0.1 of the computer that runs the test.

The writing check runs in this repository, through the functions the app itself uses: the grid, the editor, transactions, the designer, objects, import and export, and transfers with a PostgreSQL and a MariaDB server started for it. It needs a server that may be written to.

```bash
export DBX_TIBERO_ENV_FILE=/path/to/file.env TIBERO_TEST_WRITES=1
export THOPTERA_TEST_INVENTORY=/path/to/an/inventory THOPTERA_TEST_MYSQL_BIN=/path/to/mariadb/bin
cargo test --test integration -- --ignored --exact tibero::tibero_writes --nocapture
```

- Every object is named `COIM_TEST_`, the number of the run and a suffix. The name must be free, and is written to the inventory with its object number before anything uses it.
- At the end, also after a failure, exactly the objects of the inventory are dropped, and the catalog is compared with its state before the run. Nothing is dropped because of how it is called.
- After a run that was killed, `tibero::tibero_cleans_up_an_interrupted_run` does the same from the inventory. A new run refuses to start before that.
- `tibero::tibero_in_the_window` is for operating the app by hand. It creates one table and a profile in `THOPTERA_LIVE_DIR`, waits until a file `end` appears there, prints the rows that the server has then, and removes the table. Start the test app with that directory, and stop it before creating `end`.
- `THOPTERA_TEST_ONLY=transfer` runs only the checks with that word in their name.

The SDK has a writing test of its own for the protocol: [`testing.md`](https://github.com/coimstark/tibero-rs/blob/main/docs/testing.md).

## Behaviour

- A read-only connection refuses writes in the driver as well as in DBX core.
- A cancelled or timed-out write is reported as "outcome unknown" and is never repeated. Client cancellation does not prove that the server stopped.
- Grid saves run in one transaction on one connection and roll back on the first error.
- CLOB, BLOB and long columns are read in pieces. The grid reads a limited result and says when it was cut. An export has no limit.
- Repeated column names are shown as the server returns them. An empty result has its columns.
- A lost connection is an error for the query that met it. The next query gets a new connection. An open transaction ends and is never moved.

- A row with a CLOB or BLOB is saved in a block that checks that exactly one row changed. Such a save reports no row count.
- A failed statement inside a manual transaction ends the whole transaction, as on the other engines.
- New text columns without a length become `NCLOB`. A `CLOB` of the tested server keeps no characters outside the basic plane, such as emoji: it replaces them without an error.
- A transfer into Tibero moves the numbering of an identity column behind the largest copied number.

## Limits

- Empty text is `NULL`, as in Oracle.
- Columns that hold a cursor are not supported.
- A transfer between two Tibero servers copies tables with their keys, but not their other indexes. A `RAW` column becomes text (`0x…`) in other databases.
- Transfers between Oracle and Tibero were not tried.
- TLS was tested against a server of our own only; the Tibero server at hand offers none.
- `PLAN_TABLE` exists and is writable for Explain.
- `ALL_*` dictionary views behave as the SQL in `sql_catalog.rs` expects.
- Server administration selects from `V$SESSION`, `ALL_USERS` and `V$PARAMETERS`. The view names are assumptions. Sessions cannot be ended from the app.
