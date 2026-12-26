# Development Guide

## Prerequisites

- **Rust**: `1.100.0` (Edition `2024`), `rustfmt`, `clippy`
- **macOS**: Xcode Command Line Tools (`sips`, `iconutil`, `codesign`)
- **Linux**: `libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libxkbcommon-x11-dev libfontconfig1-dev libwayland-dev libssl-dev`
- **Windows**: Visual Studio C++ Build Tools (MSVC)
- **Integration tests**: PostgreSQL, Redis and optionally MariaDB server binaries, see [`testing.md`](testing.md)

## Repository Guardrails

- Do **not** override Cargo `target-dir` or `rustc-wrapper` in the repository; the developer's global Cargo configuration manages them.
- Never run `cargo check --all-features` (SQLite cipher features `sqlite-bundled`, `sqlite-sqlcipher`, and `sqlite-multiple-ciphers` are mutually exclusive).
- The engine is a dependency. Change it in our fork of DBX, see [`upstream-sync.md`](upstream-sync.md).

## Common Commands

```bash
# Run native Thoptera desktop app
cargo run

# Launch deterministic UI fixture states (connections, editor, sql, grid, er, redis, assistant, plugins, settings)
cargo run -- --fixture sql

# Run all unit, visual, and integration tests
cargo test

# Format and lint
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
```

## Shared DBX Storage Interoperability

Thoptera keeps its profile in its own data directory. `dbx`, `dbx-mcp` and `dbx-web` use the same `dbx.db` format, so they share the profile when `DBX_DATA_DIR` points to that directory. `THOPTERA_DATA_DIR` overrides the location for Thoptera.
