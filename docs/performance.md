# Performance

> The macOS figures below were recorded by an earlier agent on an earlier build. They were not reproduced during the takeover and `benchmarks/latest.json` is that agent's output. Linux figures measured since are in [`ledger.md`](ledger.md).

All numbers below were measured on `Darwin 27.2.0` (`arm64`) from release builds generated with `cargo build --release` and collected reproducibly via [`scripts/bench-thoptera.py`](../../scripts/bench-thoptera.py) (raw output: [`benchmarks/latest.json`](benchmarks/latest.json)).

## Measured Artifact Sizes

| Artifact | Measured Size | Notes |
|---|---:|---|
| `thoptera` release binary | **67.14 MB** | Single native GPUI + PRISM + DBX binary |
| `dist/Thoptera.app` bundle | **66.86 MB** | Stripped macOS bundle + `Info.plist` + `AppIcon.icns` |
| `dbx-web` release binary | 61.85 MB | Companion Axum HTTP/SSE binary (no desktop WebView) |
| `dbx-mcp` release binary | 34.34 MB | Standalone MCP stdio/HTTP server |
| `dbx` (`dbx-cli`) release binary | 30.60 MB | Companion CLI binary |

> **Honest Comparison Scope**: Upstream `src-tauri` desktop bundle comparison is omitted because the upstream Node/Vue frontend bundle was not built offline in this workspace; `src-tauri` Rust crate compilation is still verified independently (`cargo check --manifest-path src-tauri/Cargo.toml --offline`).

## Measured Window Startup & Memory (3 Runs Each)

| Fixture Workspace | Cold Launch | Warm Median Launch | Median RSS (incl. children) |
|---|---:|---:|---:|
| SQL Workspace (`--fixture sql`) | 1,040.7 ms | **200.7 ms** | **144.27 MB** |
| Data Grid + Inspector (`--fixture grid`) | **173.0 ms** | **168.4 ms** | **116.62 MB** |

## Measured 1,000,000-Row SQLite & Multi-Engine Integration (`--release`)

Measured via `cargo test --release -p thoptera-desktop --test integration --offline -- --nocapture`:

| Operation | Measured Latency |
|---|---:|
| Deterministic 1,000,000-row SQLite seed (recursive CTE, WAL) | 1.15 s |
| Page 0 (`100` rows, sorted by PK) | **125.33 µs** |
| Page 5,000 (offset `500,000`, `100` rows) | **5.34 ms** |
| Filtered `DESC` query (`WHERE category = 'billing' LIMIT 50`) | **262.42 µs** |
| Combined suite (`1M SQLite` + `PG 18.1` + `Redis` + `Multi-Schema Wide Correctness`) | **1.63 s** |

## Key Architectural Choices

1. **Bounded Streaming / Keyset-Friendly Pagination**: Data Grid (`features/data_grid/mod.rs`) and `fetch_table_page` request strictly `LIMIT <page_size> OFFSET <offset>` pages (`100`/`200`/`500`/`1000`), never materializing full multi-million-row tables in memory.
2. **Non-Blocking Dedicated Runtime**: All DBX I/O runs on `DbRuntime` (`tasks/mod.rs`, dedicated Tokio runtime with `16 MiB` worker stacks) leaving GPUI's UI thread responsive for 120Hz scrolling and cancellation (`CancellationToken`).
3. **Zero WebView / IPC Serialization Tax**: Native GPUI renders direct Rust structs without Tauri JSON-IPC round-trips per cell or Chromium helper processes.

## Reproduce

```bash
cargo build --release -p thoptera-desktop -p dbx-cli -p dbx-mcp -p dbx-web --offline
bash scripts/package-thoptera-macos.sh
python3 scripts/bench-thoptera.py
```
