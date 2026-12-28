# Testing

Results belong in [`ledger.md`](ledger.md) with their date and host. This file says how to run things and what each run proves.

| Command | Proves | Needs |
|---|---|---|
| `cargo test --lib` | UI logic, profile migration, connection editing, grid staging | |
| `cargo test --test integration` | Real SQLite (1 M rows), PostgreSQL and Redis: values, saves, structure, transfer, backup, cancel | PostgreSQL and Redis binaries, a non-root user. `THOPTERA_TEST_PG_BIN` overrides discovery |
| the same with `-- --include-ignored --skip tibero_` | Adds a real MariaDB server: values, structure, locks, dump and restore | `mariadbd`, `THOPTERA_TEST_MYSQL_BIN` |
| | It also runs PostgreSQL behind a real SSH server and an HTTP proxy, and checks certificates on PostgreSQL, MariaDB and Redis | `sshd`, `ssh-keygen`, `openssl` |
| `… --test integration -- --ignored container_` | MySQL 8.4, and MongoDB with TLS and with documents, in containers | Docker. CI runs it on Linux |
| `cargo test --test visual` | Rendered fixture screens, and the whole app with an invented SQLite shop, which also gives the pictures of the README. It also operates the whole app on a PostgreSQL server of its own: checks, rows, filters, foreign keys, query builder. Only the pictures in `target/prism-visual/shop` show the app's own icons | macOS. It skips elsewhere, and a skip is not a pass. Without PostgreSQL binaries it prints `NOT RUN` for that part |

The engine is tested in our fork of DBX, on the branch `thoptera`. Run these there after every change of the engine; nothing here compiles them:

| Command | Proves | Needs |
|---|---|---|
| `RUST_MIN_STACK=33554432 cargo test -p dbx-core --lib` | Transfer, export, backup, debugger, AI, history | |
| `cargo test -p dbx-types -p dbx-sql-core -p dbx-sql-dialect -p dbx-sql-schema` | Connection settings, SQL generation | |
| `cargo test -p dbx-driver-tibero` | SQL, DSN, settings. No connectivity | |
| `cargo test -p dbx-driver-tibero --test native_tibero_read_only -- --ignored` | Live Tibero, read-only, see [`tibero-integration.md`](tibero-integration.md) | Server access |
| `cargo test --test integration tibero_writes -- --ignored`, in this repository | Live Tibero, writing: grid, editor, transactions, structure, files, transfers, a lost connection. Removes what it created and compares the catalog | A server that may be written to, and the variables in [`tibero-integration.md`](tibero-integration.md) |
| `cargo test --test integration tibero_from_a_saved_connection -- --ignored` | Live Tibero through a saved connection, read-only, with the network cut on the way. Then it keeps serving the prepared profile to the app from `scripts/test-app-macos.sh`, so the packaged program can be tried without showing a real address | Server access; see the comment of the test |
| `node --test scripts/core-architecture.test.mjs` | Crate boundaries | Node and `yaml` |
| `node scripts/sync-connection-types.mjs --check` | Generated provider types are current | Node and `yaml` |

On a small machine set `CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0`.

To operate the app by hand or with an automation tool, use the test app, never an installed Thoptera:

```bash
cargo build
scripts/test-app-macos.sh start DIR     # DIR is new, or was used by this script before
scripts/test-app-macos.sh pid DIR       # before every automated action
scripts/test-app-macos.sh stop DIR
```

It has the bundle identifier `uk.coim.thoptera.test`, its own name, executable and profile, and it cannot open the real profile however it is started. `pid` fails unless exactly one test app runs, from that folder, with that profile open. When it fails, stop. Address windows by the test identifier and window number only. On other systems set `THOPTERA_DATA_DIR` to an empty folder. Use databases started for the test, with invented data.

Mouse and keyboard can be tested without a screen: see `tables_are_dragged_out_of_the_tree` in `workspace/mod.rs`. It proves what the app does with an event, not how it looks.
