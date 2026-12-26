# Development Guide

## Prerequisites

- **Rust**: `1.100.0` (Edition `2024`), `rustfmt`, `clippy`
- **Node.js**: `>= 20` (for `scripts/core-architecture.test.mjs`)
- **macOS**: Xcode Command Line Tools (`sips`, `iconutil`, `codesign`)
- **Linux**: `libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libxkbcommon-x11-dev libfontconfig1-dev libwayland-dev libssl-dev`
- **Windows**: Visual Studio C++ Build Tools (MSVC)
- **Integration tests**: PostgreSQL, Redis and optionally MariaDB server binaries, see [`testing.md`](testing.md)

## Repository Guardrails

- Do **not** override Cargo `target-dir` or `rustc-wrapper` in the repository; the developer's global Cargo configuration manages them.
- Never run `cargo check --workspace --all-features` (SQLite cipher features `sqlite-bundled`, `sqlite-sqlcipher`, and `sqlite-multiple-ciphers` are mutually exclusive).
- Keep `crates/dbx-core/src/` root limited to `lib.rs` and `cc_switch.rs`. Place shared domain code inside subdirectories (`connection/`, `query/`, `schema/`, `data/`, `ai/`, `admin/`, `persistence/`, `safety/`, `host/`).

## Common Commands

```bash
# Run native Thoptera desktop app
cargo run -p thoptera-desktop

# Launch deterministic UI fixture states (connections, editor, sql, grid, er, redis, assistant, plugins, settings)
cargo run -p thoptera-desktop -- --fixture sql

# Run all unit, visual, and integration tests
cargo test -p thoptera-desktop

# Check upstream boundary & workspace manifest rules
node --test scripts/core-architecture.test.mjs

# Format & lint thoptera-desktop strictly
cargo fmt -p thoptera-desktop -- --check
cargo clippy -p thoptera-desktop --all-targets --no-deps -- -D warnings
```

## Shared DBX Storage Interoperability

Thoptera keeps its profile in its own data directory. `dbx`, `dbx-mcp` and `dbx-web` use the same `dbx.db` format, so they share the profile when `DBX_DATA_DIR` points to that directory. `THOPTERA_DATA_DIR` overrides the location for Thoptera.
