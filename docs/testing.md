# Testing

Results belong in [`ledger.md`](ledger.md) with their date and host. This file says how to run things and what each run proves.

| Command | Proves | Needs |
|---|---|---|
| `cargo test -p thoptera-desktop --lib` | UI logic, profile migration, connection editing, grid staging | |
| `cargo test -p thoptera-desktop --test integration` | Real SQLite (1 M rows), PostgreSQL and Redis: values, saves, structure, transfer, backup, cancel | PostgreSQL and Redis binaries, a non-root user. `THOPTERA_TEST_PG_BIN` overrides discovery |
| the same with `-- --include-ignored` | Adds a real MariaDB server: values, structure, locks, dump and restore | `mariadbd`, `THOPTERA_TEST_MYSQL_BIN` |
| | It also runs PostgreSQL behind a real SSH server and an HTTP proxy, and checks certificates on PostgreSQL, MariaDB and Redis | `sshd`, `ssh-keygen`, `openssl` |
| `… --test integration -- --ignored container_` | MySQL 8.4, and MongoDB with TLS and with documents, in containers | Docker. CI runs it on Linux |
| `cargo test -p thoptera-desktop --test visual` | Rendered fixture screens. Fixtures, not live data | macOS. It skips elsewhere, and a skip is not a pass |
| `cargo test -p dbx-driver-tibero` | SQL, DSN, the external driver as a process. No connectivity | |
| `scripts/verify-tibero-readonly.sh` | Live Tibero, read-only; with `THOPTERA_TIBERO_DRIVER` through the external driver | Linux x86_64, vendor library, server access |
| `cargo test -p dbx-sql-core -p dbx-sql-dialect` | DBX SQL generation | |
| `RUST_MIN_STACK=33554432 cargo test -p dbx-core --lib` | The DBX engine: transfer, export, backup, debugger, AI, history. Run it after every change in `crates/dbx-core`; the app's tests do not compile these | |
| `node --test scripts/core-architecture.test.mjs` | Crate boundaries | Node and `yaml` |
| `node scripts/sync-connection-types.mjs --check` | Generated provider types are current | Node and `yaml` |

`dbx-core` tests need `RUST_MIN_STACK=33554432` in a debug build. On a small machine set `CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0`.

To operate the app by hand or with an automation tool, use the test app, never an installed Thoptera:

```bash
cargo build -p thoptera-desktop
scripts/test-app-macos.sh start DIR     # DIR is new, or was used by this script before
scripts/test-app-macos.sh pid DIR       # before every automated action
scripts/test-app-macos.sh stop DIR
```

It has the bundle identifier `uk.coim.thoptera.test`, its own name, executable, profile and password key, and it cannot open the real profile however it is started. `pid` fails unless exactly one test app runs, from that folder, with that profile open. When it fails, stop. Address windows by the test identifier and window number only. On other systems set `THOPTERA_DATA_DIR` to an empty folder and `DBX_SECRET_KEY_FILE` to a file in it. Use databases started for the test, with invented data.

Mouse and keyboard can be tested without a screen: see `tables_are_dragged_out_of_the_tree` in `workspace/mod.rs`. It proves what the app does with an event, not how it looks.
