# Upstream DBX Synchronization Strategy

## Recorded Baseline

- **Upstream Repository**: `https://github.com/t8y2/dbx`
- **Version Tag**: `v0.6.85` (`98d85d34`)
- **Branch**: `main`

## Isolation Boundaries

1. **Dedicated Workspace Member**: All Thoptera application code lives under `apps/native-desktop/` (`thoptera-desktop`), registered in the root `Cargo.toml` workspace members and `deploy/Dockerfile`.
2. **Untouched Upstream Applications**: Legacy Tauri (`src-tauri/`), `crates/dbx-cli`, `crates/dbx-mcp`, and `crates/dbx-web` are not edited. Shared crates carry additions for Tibero (manifest, dialect, driver, transaction path, plan strategy); expect merge conflicts there. Two upstream defects are fixed in place and should be offered upstream: the TLS switch that replaced `ssl-mode=verify_ca` and `verify_identity` (`dbx-types`), and MySQL views exported with the name of their database (`dbx-core/src/data/database_export.rs`). `vendor/mysql_async` carries one patch more than upstream, described in its `DBX-PATCH.md`.
3. **Architecture Guardrail**: `node --test scripts/core-architecture.test.mjs` validates one-way crate boundaries (`dbx-types` -> `dbx-sql*`/`dbx-drivers` -> `dbx-core`), directory ownership inside `dbx-core/src/`, and full workspace manifest inclusion in `deploy/Dockerfile`.

## Rebase / Merge Procedure

When pulling a newer upstream DBX release (`git fetch upstream && git merge v0.x.y`):

1. Expect minimal conflict surface because `apps/native-desktop/` and `docs/thoptera/` are cleanly separated from `crates/*` and `apps/desktop/`.
2. Resolve any root `Cargo.toml` / `Cargo.lock` dependency additions by keeping `thoptera-desktop` in `members`.
3. Re-run:
   - `node --test scripts/core-architecture.test.mjs`
   - `cargo test -p thoptera-desktop --offline`
   - `cargo check -p dbx-cli -p dbx-mcp -p dbx-web --offline`
   - `cargo clippy -p thoptera-desktop --all-targets --no-deps --offline -- -D warnings`
4. DBX's own workflows stay in the tree, so that merges do not conflict, and are switched off in the repository's settings: they publish DBX's packages and test programs that Thoptera does not change. Switch off the ones a merge adds: `gh workflow disable NAME`.
5. Update `docs/thoptera/upstream-baseline.md` and `docs/thoptera/feature-parity.md` with any newly introduced DBX providers or capabilities.
