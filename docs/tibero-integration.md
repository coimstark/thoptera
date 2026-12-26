# Tibero 7

The driver, `crates/dbx-driver-tibero` in [our fork of DBX](https://github.com/coimstark/dbx/tree/thoptera), uses [`tibero-rs`](https://github.com/coimstark/tibero-rs), our own Rust SDK, from crates.io (`tibero`). It loads the vendor's client library (`libtbcli`) at run time, so every build of Thoptera contains the driver and none needs the library to build. There is no JDBC, JVM, ODBC or own wire protocol.

## Two ways to connect

| | In the process | External driver |
|---|---|---|
| Used when | This computer has a Tibero client | It has none: the vendor has no client for macOS or ARM |
| Set up | Native Lib Dir in the connection, or `TIBERO_NATIVE_LIB_DIR`, `TB_HOME`, or the system's library path | `dbx-tibero-driver` in the `PATH` of a computer with the client, and that computer as Driver Host |
| Runs | One worker thread for each of up to 4 connections | The same driver code in that program, over SSH |

`dbx-tibero-driver` speaks DBX's external-driver protocol, version 2, on standard input and output (`src/driver.rs`; the other side is `src/external.rs`). Install it on Linux x86_64 with `cargo install --git https://github.com/coimstark/dbx --branch thoptera --locked dbx-driver-tibero`. `dbx-tibero-driver --check` says whether it finds the client.

- SSH runs without questions (`BatchMode`): the host key must be known and the login must use a key or agent. The password of the database goes through the encrypted channel, never into an argument.
- The database is reached from the driver host. A tunnel or proxy on the same connection is refused.
- Native Lib Dir is then a folder on the driver host.
- `DBX_TIBERO_DRIVER` holds a command that starts the driver another way, such as `docker run -i …`. It is read only from the environment, never from a connection, so an imported connection cannot start a program.
- A lost driver ends its transactions. The next statement starts a new one; nothing is sent again.

## Platforms

| Platform | State |
|---|---|
| Linux x86_64 (glibc) | Reads live verified, both ways |
| Windows x86_64 | The SDK looks for `libtbcli.dll`. Compiled for this target, never run |
| macOS, Linux ARM64 | External driver only. Reads live verified from macOS over an OpenSSH connection. The SSH server was on the same Mac and started the driver in a `linux/amd64` container; a second computer was not used |

What was checked and when is in [`ledger.md`](ledger.md).

## Verifying against a server

Read-only check, run in the fork. It runs synthetic `SELECT … FROM DUAL` statements and dictionary reads on a read-only connection, with no DDL or DML. It prints step names, pass or fail, and at most a vendor error code.

```bash
export DBX_TIBERO_ENV_FILE=/path/to/file.env     # TIBERO_HOST, _PORT, _DATABASE, _USER, _PASSWORD
export TIBERO_NATIVE_LIB_DIR=/path/to/tibero/client/lib
scripts/verify-tibero-readonly.sh
DBX_TIBERO_DRIVER=target/debug/dbx-tibero-driver scripts/verify-tibero-readonly.sh   # external driver
```

Over SSH, from any platform and without a client on it:

```bash
DBX_TIBERO_DRIVER_HOST=user@host cargo test -p dbx-driver-tibero --test native_tibero_read_only -- --include-ignored --nocapture --test-threads=1
```

The recovery checks put a proxy on 127.0.0.1 of the computer that runs the test, so the driver must be able to reach it there.

On a Mac this must run in a `linux/amd64` container with both paths mounted read-only and access to the server.

`tests/native_tibero.rs` creates and drops one table. It needs `TIBERO_INTEGRATION_ALLOW_DDL=1` and an authorized disposable database.

## Behaviour

- A read-only connection refuses writes in the driver as well as in DBX core.
- A cancelled or timed-out write is reported as "outcome unknown" and is never repeated. Client cancellation does not prove that the server stopped.
- Grid saves run in one transaction on one connection and roll back on the first error.
- All servers of the process share one `tbdsn.tbr`. The file is unlinked and reachable only through the process itself.
- CLOB, BLOB and long columns are read in pieces. The grid reads a limited result and says when it was cut. An export has no limit.
- Repeated column names are shown as the server returns them. An empty result has its columns.
- A lost connection is an error for the query that met it. The next query gets a new connection. An open transaction ends and is never moved.

## Unverified assumptions and limits

- `PLAN_TABLE` exists and is writable for Explain.
- `ALL_*` dictionary views behave as the SQL in `sql_catalog.rs` expects.
- Commit of a change has never run against a server. Begin, read and rollback have.
- Server administration selects from `V$SESSION`, `ALL_USERS` and `V$PARAMETERS`. The view names are assumptions. Sessions cannot be ended from the app.
