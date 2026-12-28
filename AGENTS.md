# Thoptera: agent instructions

Canonical instructions for every coding agent. Thoptera (publisher COIM, bundle id `uk.coim.thoptera`, executable `thoptera`) is a native desktop database manager built on the DBX Rust engine, GPUI and PRISM UI. This repository holds the application only; the engine is a dependency. It was previously named Coimmand.

## Start or resume here

1. Run `git status` and `git log --oneline -15`.
2. Read [`docs/ledger.md`](docs/ledger.md): state, decisions, evidence, gaps, blockers, next work.
3. Continue with the first unblocked item under "Next work". Do not restart the audit.

Update the ledger whenever a gap closes, a decision is made or evidence changes. 

## Evidence

- Never claim a result you did not observe. Use these words and no others: implemented, compiled, automatically tested, live verified, partially verified, unsupported, blocked.
- A stub, mock, fixture, screenshot or type check is not proof of connectivity or behaviour.
- Do not remove a feature or provider silently or as a side effect of other work.
- A skipped or ignored test did not pass. A configured CI job did not run.
- Do not weaken tests or alter fixtures to hide a defect. Fix defects at their source.
- Do not lower a requirement silently. Record it in the ledger.
- Work in this order: inspect, understand, implement, verify, record, continue. When something is blocked, record it and take the next unblocked item.

## Commits

No AI attribution anywhere: no `Co-Authored-By` for an AI model, no "Generated with" lines, in commits, pull requests, scripts or generated messages. Use the configured Git identity. Leave existing history and third-party attribution as they are.

## Safety

- Never print, log, commit or pass as an argument any credential, connection detail, institutional data or internal schema metadata, and never send them to an external service.
- Live Tibero credentials are read only inside the test process, from the file named by `DBX_TIBERO_ENV_FILE`. Do not open that file or anything else in its directory.
- On the authorized Tibero instance, never read business records and never change anything that exists. Writing is allowed only to `tibero::tibero_writes` and the SDK's writing test (owner, 2026-12-28): new objects named `COIM_TEST_…`, kept in an inventory and removed from it, never by name prefix. Other mutation tests need an explicitly authorized disposable target.
- A client timeout or cancellation does not prove that the server stopped or rolled back. Report an unknown write outcome as unknown and never replay the write.
- Operate only the test app from `scripts/test-app-macos.sh` with automation tools, and check it with `pid` first. The owner's own Thoptera has the same window title and real connections. If the target is not certain, stop.
- Do not publish, push, deploy or release without the owner's authorization. The Navicat screenshots are proprietary and must not reach public source control. Neither may internal host, registry or schema names.
- Never ship the vendor Tibero libraries.

## Architecture

- Three public repositories, owner's decision: `coimstark/thoptera` (this application), `coimstark/dbx` (a GitHub fork of `t8y2/dbx`) and `coimstark/tibero-rs` (the Tibero SDK). Engine, driver and SQL changes go into the fork, SDK changes into the SDK, interface and application changes here. See [`upstream-sync.md`](docs/upstream-sync.md).
- The engine is a Git dependency pinned to one commit of the fork's branch `thoptera`. No vendored DBX source, no local paths, no synchronization scripts.
- The app contains no Tauri, WebView, Electron, JavaScript UI or localhost IPC.
- Call existing DBX services (`dbx-core`, `dbx-sql*`, `dbx-drivers`) for SQL generation, quoting, value encoding, safety checks and persistence. Do not reimplement them in the UI.
- Every `dbx-core` async call runs on `DbRuntime` (`src/tasks/`), never on GPUI's executor.
- In the fork: follow DBX's own `CONTRIBUTING.md`, keep one commit for each subject, keep the difference to upstream small, and keep `src-tauri`, `dbx-cli`, `dbx-mcp` and `dbx-web` building. Never push to `t8y2/dbx` and never merge there. Verified improvements that suit DBX may be offered as small pull requests without asking first (owner's decision). Security defects go to DBX privately, through the owner.
- Keep DBX crate names, `LICENSE`, `NOTICE` and attribution.
- Tibero always runs on the owner's native Rust SDK, [`tibero-rs`](https://github.com/coimstark/tibero-rs), through `dbx-driver-tibero` in the fork. Owner's decision, not open to reinterpretation:
  - The default connection uses the SDK's own implementation of the Tibero protocol (owner, 2026-12-27). A user needs ordinary connection parameters and nothing else: no vendor library, container, driver host or setting of the environment.
  - It is the only way to connect. The vendor's library and the external driver were retired in 0.1.4, after the built-in client had shown the same correctness, writing included (owner, 2026-12-28). Do not bring them back. The SDK keeps its vendor backend.
  - No Java, JDBC, JVM, Gradle, JAR or ODBC for Tibero, not even as a fallback, an option or a test aid. Protocol code belongs in the SDK, never here or in the fork. DBX's JDBC providers for other databases stay as they are.
  - `tibero-rs` is an independent public SDK, published on crates.io as `tibero` and `tibero-sys`. It is not restricted material: the driver is public, and there is no separate public and private variant of either.
  - The SDK is an ordinary Cargo dependency from crates.io. To work on several repositories at once, use a `[patch]` in your own Cargo configuration, not in a repository. Fix its limits in the SDK, not with workarounds here. Do not copy it into this repository.
  - Do not regress the live-verified checks. A diagnostic stub is not Tibero support, and neither is a successful login or `SELECT` alone.
- An instruction that seems to need a change to a decision recorded here or in the ledger is a reason to ask the owner, not to choose a different architecture.
- Nothing may read a saved secret while the app starts. Secrets are read when they are used, through `src/app/saved_secrets.rs`; see [`security.md`](docs/security.md).
- Saved connections, credentials, history and workspaces must survive upgrades. If a profile cannot be opened, show an error. Never create an empty profile in its place.
- Saved secrets have one store: encrypted in the profile, with a key of the profile, and an optional master password over that key. Normal use must not touch Keychain or any other store of the system, or ask a question. The old key there is read once, to move a profile of 0.1.0 or 0.1.1, and never changed. A missing key is an error, never a reason for a new one.
- The identifiers of that old key (`com.dbx.app…`) belong to DBX. Renaming them would orphan the passwords that were not moved yet.
- Do not upgrade dependencies without a concrete reason.
- The website and the download mirror run at <https://thoptera.coim.uk>, as the one application `thoptera` of the existing Dokploy project (owner, 2026-12-28). GitHub Releases stays the source of every file; the mirror offers only what `website/public/downloads/approved.json` lists. See [`packaging.md`](docs/packaging.md).

## Interface

- The live Navicat Premium 18 app is the reference for layout, density and workflow. Do not copy its assets, code or text. Lessons and measured values are in [`navicat-lessons.md`](docs/navicat-lessons.md).
- Use PRISM UI and `gpui-kit` components, with colours and spacing from `src/theme/mod.rs`.
- Icons are Fluent UI System Icons through `NavIcon`; provider marks come from `ProviderIcon`. Do not add another icon family, emoji or letter avatars, and do not flatten the Color variants.
- A failed task must be shown to the user (`succeeded` in `src/workspace/mod.rs`). `ExecuteMultiResult` can hold a failure inside `Ok`: check `failed_statement`.
- `database_manifest::dialect_name` returns display names ("PostgreSQL"). Match on `DatabaseType` instead.

## Commands

```bash
cargo run                                              # opens your real profile
scripts/test-app-macos.sh start DIR                    # the separate test app, invented data only
cargo test --lib
cargo test --test integration                          # needs PostgreSQL and Redis binaries; not as root
cargo nextest run --test behavior                      # journeys; docs/testing.md
cargo test --test visual                               # captures on macOS only; skips elsewhere
cargo clippy --all-targets -- -D warnings
cargo fmt -- --check
```

The engine's own checks run in the fork: [`testing.md`](docs/testing.md).

Never run `cargo check --all-features`: the SQLite cipher features exclude each other. Do not set `target-dir` or `rustc-wrapper` in the repository.

## Reference

[`feature-parity.md`](docs/feature-parity.md) · [`architecture.md`](docs/architecture.md) · [`tibero-integration.md`](docs/tibero-integration.md) · [`testing.md`](docs/testing.md) · [`security.md`](docs/security.md) · [`packaging.md`](docs/packaging.md) · [`performance.md`](docs/performance.md) · [`product-design.md`](docs/product-design.md) · [`upstream-sync.md`](docs/upstream-sync.md)
