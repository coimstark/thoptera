# Testing

Results belong in [`ledger.md`](ledger.md) with their date and host. This file says how to run things and what each run proves.

| Command | Proves | Needs |
|---|---|---|
| `cargo test --lib` | UI logic, profile migration, connection editing, grid staging | |
| `cargo test --test integration` | Real SQLite (1 M rows), PostgreSQL and Redis: values, saves, structure, transfer, backup, cancel | PostgreSQL and Redis binaries, a non-root user. `THOPTERA_TEST_PG_BIN` overrides discovery |
| the same with `-- --include-ignored --skip tibero_` | Adds a real MariaDB server: values, structure, locks, dump and restore | `mariadbd`, `THOPTERA_TEST_MYSQL_BIN` |
| | It also runs PostgreSQL behind a real SSH server and an HTTP proxy, and checks certificates on PostgreSQL, MariaDB and Redis | `sshd`, `ssh-keygen`, `openssl` |
| `… --test integration -- --ignored container_` | MySQL 8.4, and MongoDB with TLS and with documents, in containers | Docker. CI runs it on Linux |
| `cargo nextest run --test behavior` | Whole journeys through the app with simulated mouse and keyboard, on real SQLite, PostgreSQL and Redis. See below | PostgreSQL and Redis binaries. `--profile files` runs the part that needs none. `cargo test --test behavior` works too, one scenario after another |
| `cargo test --test visual` | How it looks: rendered fixture screens, and the whole app with an invented SQLite shop, which also gives the pictures of the README. Only the pictures in `target/prism-visual/shop` show the app's own icons | macOS. It skips elsewhere, and a skip is not a pass |
| `scripts/native-journey.sh PROGRAM REPORT.json` | The program as the system sees it: real keyboard, mouse, clipboard, window size, and the accessibility tree | A runner of the CI, Linux or Windows |

## Behaviour scenarios

`tests/behavior` starts the real workspace in GPUI's headless platform with a profile of its own. A scenario finds controls by role and name, and only clicks, types, drags and scrolls. It never calls a handler, sets a state or fills a field in another way. What happened is read from the screen, from the text of the editor, and from the database over a second connection. Time is virtual where the app waits for itself; for a server the scenario waits until a state is reached, not for a time.

- Which features have scenarios, and what is not covered, stands under "Behaviour scenarios" in [`feature-parity.md`](feature-parity.md). A scenario checks that table, so a new one has to be entered there.
- Each scenario writes `target/behavior/NAME/report.json`: scenario, feature, result, duration, and after a failure the failed action, expected and actual state, all events and the seed. On macOS a failure also leaves `failure.png`.
- Scenarios that choose at random use seed 1. `THOPTERA_SEED=N` chooses another one, and repeats a reported one.
- `session::any_order_…` works for 100 steps in an order nobody planned, with two databases. A model says after each step what the tabs, texts, results and both files must hold. When that breaks, the session is run again with fewer steps, and the report names the shortest that still fails: `THOPTERA_STEPS="new0 write3 run0"` repeats it. `THOPTERA_SESSION_STEPS=300` makes them longer.
- The dialogs of the system for files are answered by the test, which gives a path or cancels. Choosing in the dialog itself is not tested.
- Run some by name: `cargo nextest run --test behavior completion::`.
- To add one: write the function in the file of its area, with the helpers of `tests/support/screen.rs`, and enter it in that file's list.

| Profile | What it runs | Needs |
|---|---|---|
| default | All but the ones below | PostgreSQL, Redis and MariaDB binaries. `THOPTERA_TEST_MYSQL_BIN` names the folder of `mariadbd` |
| `--profile files` | What needs only a SQLite file. The CI runs it on macOS and Windows | |
| `--profile containers` | MySQL 8.4 and MongoDB 8.0. The CI runs it on Linux | Docker |
| `--profile long` | A million rows, a long result, 1,500 steps in one window, 240 tabs that come and go. The last one fails if closed tabs stay in memory. It prints how long things took and how memory grew: [`performance.md`](performance.md) | Some minutes |
| `--profile live` | Suggestions on a real Tibero server, read-only. It prints counts, never names | `DBX_TIBERO_ENV_FILE` |

nextest is used for these because each scenario gets its own process and they run at the same time. For the unit tests it gains nothing. Install it with `cargo install cargo-nextest --locked`; the CI uses 0.9.144.

## Long runs and live checks without building here

The workflow `long-runs.yml` runs by hand, or for a branch `long/…`. On macOS it runs `--profile long` and keeps the test programs for three days as `tests-macos-arm64`. On Linux it builds GPUI with `GPUI_LEAK_DETECTION=1`, which counts every handle, and demands that no tab leaves one behind.

A build of all tests needs several gigabytes. With the programs of the workflow a check against a server that only you can reach needs a few hundred megabytes and no build:

```bash
gh run download RUN --name tests-macos-arm64 --dir DIR
cargo nextest run --archive-file DIR/tests-macos-arm64.tar.zst --workspace-remap . -E 'test(=tibero::tibero_writes)' --run-ignored only
```

`tests/support/suggestions.rs` takes the catalog of a real server, accepts suggestions and lets the server run each statement; it also asks for every suggested function. It is part of the integration tests of SQLite, PostgreSQL, MariaDB and MySQL, and of `tibero::tibero_writes`.

## Native journeys

`scripts/native-journey.py` operates a started app from outside through [xa11y](https://github.com/xa11y/xa11y) (MIT, pinned by checksum): it completes and runs a statement, copies through the clipboard, checks the row in the SQLite file, and makes the window small. The CI runs it on Linux and Windows with the program that the tests built, and the package workflow with the installed package. It writes the same kind of report, marked `native`.

It takes over keyboard, mouse and clipboard, so `native-journey.sh` refuses to run outside the CI. **It does not run on macOS:** there a person has to allow a program to operate others, and we neither approve nor go around that question. On macOS the package is only started; use the test app below for more.

## The engine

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

## By hand

To operate the app by hand or with an automation tool, use the test app, never an installed Thoptera:

```bash
cargo build
scripts/test-app-macos.sh start DIR     # DIR is new, or was used by this script before
scripts/test-app-macos.sh pid DIR       # before every automated action
scripts/test-app-macos.sh stop DIR
```

It has the bundle identifier `uk.coim.thoptera.test`, its own name, executable and profile, and it cannot open the real profile however it is started. `pid` fails unless exactly one test app runs, from that folder, with that profile open. When it fails, stop. Address windows by the test identifier and window number only. On other systems set `THOPTERA_DATA_DIR` to an empty folder. Use databases started for the test, with invented data.

Mouse and keyboard can be tested without a screen: see `tables_are_dragged_out_of_the_tree` in `workspace/mod.rs`. It proves what the app does with an event, not how it looks.
