# Performance

> The macOS figures below were recorded by an earlier agent on an earlier build. They were not reproduced during the takeover and `benchmarks/latest.json` is that agent's output. Linux figures measured since are in [`ledger.md`](ledger.md).

All numbers below were measured on `Darwin 27.2.0` (`arm64`) from release builds generated with `cargo build --release` and collected reproducibly via [`scripts/bench-thoptera.py`](../scripts/bench-thoptera.py) (raw output: [`benchmarks/latest.json`](benchmarks/latest.json)).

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

## Working for hours, 2026-12-29

`cargo nextest run --test behavior --profile long` on an Apple M4 Max with SQLite files. A development build that draws without a display: the numbers show what grows and what is slower than the rest, not the speed of the released app. Every time includes the simulated input, drawing, and waiting until the result is on the screen.

| What | Median | 95 % | Most |
|---|---:|---:|---:|
| A table of 1,000,000 rows opens (1,000 rows a page) | 52 ms | | |
| Its last page, which counts the rows | 97 ms | | |
| Sorted by a column without an index | 192 ms | | |
| Scrolling by ten rows | 21 ms | 22 ms | 22 ms |
| 2,000 rows of a query over a million | 27 ms | | |
| One letter typed above a result of 2,000 rows | 13 ms | 16 ms | 20 ms |
| A table opens beside others | 46 ms | 55 ms | 57 ms |
| A query tab opens, runs and closes | 237 ms | 252 ms | 258 ms |
| In a session of 1,500 steps: writing | 16 ms | 140 ms | 148 ms |
| running | 13 ms | 17 ms | 19 ms |
| changing the tab | 33 ms | 42 ms | 53 ms |

Memory of the process:

| What | Megabytes |
|---|---|
| Empty, then with a page of 1,000 rows, then after sorting | 115, 120, 125 |
| The same query of 2,000 rows five times | 152 before, then 156, 159, 159, 159, 159 |
| A session of 1,500 steps, at every tenth | 112, 165, 169, 170, 170, 171, 171, 171, 171, 171 |
| Four tables opened 40 times | 121 to 122 |
| 240 empty query tabs opened and closed | Levels off at 157 |
| 240 query tabs with typing, before 2026-12-30 | 219 and still growing |

The last line was a defect of gpui-component 0.13.0: the list of suggestions and its menu held each other, and about 50 KB stayed each time it opened. Corrected with [`vendor/gpui-component`](../vendor/gpui-component/THOPTERA.md). Measured again on 2026-12-30 on a public runner (macOS 15, arm64), where times are not comparable with the table above:

| What | Megabytes |
|---|---|
| Query tabs opened, typed in, completed, run and closed: after 80, then 120, 160, 200 and 240 | 152.1, then 152.8, 152.9, 153.0, 153.2 |
| A session of 1,500 steps, at every tenth | 97, 153, 155, 156, 156, 157, 157, 158, 158, 158 |

`long::closed_tabs_are_given_back` also runs in a build in which GPUI counts every handle (`GPUI_LEAK_DETECTION=1`). After 160 closed tabs only 37 handles are new, all of the screen that is still open, and none belongs to a list of suggestions, an editor or a tab.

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
