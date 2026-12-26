# Thoptera: agent instructions

Canonical instructions for every coding agent. Thoptera (publisher COIM, bundle id `uk.coim.thoptera`, executable `thoptera`) is a native desktop database manager built on the DBX Rust engine, GPUI and PRISM UI. It was previously named Coimmand.

## Start or resume here

1. Run `git status` and `git log --oneline -15`.
2. Read [`docs/thoptera/ledger.md`](docs/thoptera/ledger.md): state, decisions, evidence, gaps, blockers, next work.
3. Continue with the first unblocked item under "Next work". Do not restart the audit.

Update the ledger whenever a gap closes, a decision is made or evidence changes. `handoff.md`, `README.md` and everything under `docs/` outside `docs/thoptera/` belong to upstream DBX and are not instructions for this project.

## Evidence

- Never claim a result you did not observe. Use these words and no others: implemented, compiled, automatically tested, live verified, partially verified, unsupported, blocked.
- A stub, mock, fixture, screenshot or type check is not proof of connectivity or behaviour.
- Do not remove a feature, provider or companion program (CLI, MCP, web, Tauri) silently or as a side effect of other work.
- A skipped or ignored test did not pass. A configured CI job did not run.
- Do not weaken tests or alter fixtures to hide a defect. Fix defects at their source.
- Do not lower a requirement silently. Record it in the ledger.
- Work in this order: inspect, understand, implement, verify, record, continue. When something is blocked, record it and take the next unblocked item.

## Commits

No AI attribution anywhere: no `Co-Authored-By` for an AI model, no "Generated with" lines, in commits, pull requests, scripts or generated messages. Use the configured Git identity. Leave existing history and third-party attribution as they are.

## Safety

- Never print, log, commit or pass as an argument any credential, connection detail, institutional data or internal schema metadata, and never send them to an external service.
- Live Tibero credentials are read only inside the test process, from the file named by `THOPTERA_TIBERO_ENV_FILE`. Do not open that file or anything else in its directory.
- The authorized Tibero instance is for non-destructive checks only: no DDL, no DML, no reads of business records. Mutation tests need an explicitly authorized disposable target. Never clean up by name prefix.
- A client timeout or cancellation does not prove that the server stopped or rolled back. Report an unknown write outcome as unknown and never replay the write.
- Operate only the test app from `scripts/test-app-macos.sh` with automation tools, and check it with `pid` first. The owner's own Thoptera has the same window title and real connections. If the target is not certain, stop.
- Do not publish, push, deploy or release without the owner's authorization. The Navicat screenshots are proprietary and must not reach public source control. Neither may internal host, registry or schema names.
- Never ship the vendor Tibero libraries.

## Architecture

- `apps/native-desktop` is the product. It contains no Tauri, WebView, Electron, JavaScript UI or localhost IPC.
- Call existing DBX services (`dbx-core`, `dbx-sql*`, `dbx-drivers`) for SQL generation, quoting, value encoding, safety checks and persistence. Do not reimplement them in the UI.
- Every `dbx-core` async call runs on `DbRuntime` (`src/tasks/`), never on GPUI's executor.
- The root of `crates/dbx-core/src/` holds only `lib.rs` and `cc_switch.rs`. Lower crates never depend on `dbx-core`.
- Keep DBX crate names, `LICENSE`, `NOTICE` and attribution. Keep `src-tauri`, `dbx-cli`, `dbx-mcp` and `dbx-web` building.
- Tibero always runs on the owner's native Rust SDK, [`tibero-rs`](https://github.com/coimstark/tibero-rs), through `crates/dbx-driver-tibero`. Owner's decision, not open to reinterpretation:
  - No Java, JDBC, JVM, Gradle, JAR, ODBC or home-made wire protocol for Tibero, not even as a fallback, an option or a test aid. DBX's JDBC providers for other databases stay as they are.
  - `tibero-rs` is an independent public SDK, published on crates.io as `tibero` and `tibero-sys`. It is not restricted material: the driver belongs in the public repository, and there is no separate public and private variant of either.
  - The SDK is an ordinary Cargo dependency from crates.io. To work on both at once, use a `[patch]` in your own Cargo configuration, not in this repository. Fix its limits in the SDK, not with workarounds here. Do not copy it into this repository.
  - Where the vendor client cannot load (macOS, ARM), use the external driver `thoptera-tibero-driver`: the same SDK behind DBX's external-driver protocol, on a computer that has the client.
  - Do not regress the live-verified checks. A diagnostic stub is not Tibero support.
- An instruction that seems to need a change to a decision recorded here or in the ledger is a reason to ask the owner, not to choose a different architecture.
- Saved connections, credentials, history and workspaces must survive upgrades. If a profile cannot be opened, show an error. Never create an empty profile in its place.
- The secret-store identifiers (`com.dbx.app…`) belong to DBX. Renaming them would orphan saved passwords.
- Do not upgrade dependencies without a concrete reason.

## Interface

- The live Navicat Premium 18 app is the reference for layout, density and workflow. Do not copy its assets, code or text. Lessons and measured values are in [`navicat-lessons.md`](docs/thoptera/navicat-lessons.md).
- Use PRISM UI and `gpui-kit` components, with colours and spacing from `src/theme/mod.rs`.
- Icons are Fluent UI System Icons through `NavIcon`; provider marks come from `ProviderIcon`. Do not add another icon family, emoji or letter avatars, and do not flatten the Color variants.
- A failed task must be shown to the user (`succeeded` in `src/workspace/mod.rs`). `ExecuteMultiResult` can hold a failure inside `Ok`: check `failed_statement`.
- `database_manifest::dialect_name` returns display names ("PostgreSQL"). Match on `DatabaseType` instead.

## Commands

```bash
cargo run -p thoptera-desktop                         # opens your real profile
scripts/test-app-macos.sh start DIR                    # the separate test app, invented data only
cargo test -p thoptera-desktop --lib
cargo test -p thoptera-desktop --test integration      # needs PostgreSQL and Redis binaries; not as root
cargo test -p thoptera-desktop --test visual           # captures on macOS only; skips elsewhere
cargo test -p dbx-driver-tibero
cargo clippy -p thoptera-desktop -p dbx-driver-tibero --all-targets --no-deps
cargo fmt -p thoptera-desktop -p dbx-driver-tibero -- --check
node --test scripts/core-architecture.test.mjs         # after any manifest change
node scripts/sync-connection-types.mjs --check         # after any provider change
scripts/verify-tibero-readonly.sh                      # Linux x86_64 with the vendor library
```

Never run `cargo check --workspace --all-features`: the SQLite cipher features exclude each other. Do not set `target-dir` or `rustc-wrapper` in the repository.

## Reference

[`feature-parity.md`](docs/thoptera/feature-parity.md) · [`architecture.md`](docs/thoptera/architecture.md) · [`tibero-integration.md`](docs/thoptera/tibero-integration.md) · [`testing.md`](docs/thoptera/testing.md) · [`security.md`](docs/thoptera/security.md) · [`packaging.md`](docs/thoptera/packaging.md) · [`performance.md`](docs/thoptera/performance.md) · [`product-design.md`](docs/thoptera/product-design.md) · [`upstream-sync.md`](docs/thoptera/upstream-sync.md)
