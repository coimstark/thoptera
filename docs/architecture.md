# Architecture

## Repository Layout

```text
Cargo.toml                   # One package, thoptera-desktop; the engine as a pinned Git dependency
assets/icons/              # Thoptera mark + DBX database & AI provider SVGs
src/
  main.rs                  # PRISM bootstrap, assets, menus, optional --fixture launch
  lib.rs                   # Crate exports
  assets.rs                # ThopteraAssets SVG/icon AssetSource
  i18n/mod.rs              # Locale::{EnUs, ZhCn, JaJp} translations
  persistence/mod.rs       # WorkspaceSession & SavedTab persistence
  platform/mod.rs          # Native OS menus & platform integration
  tasks/mod.rs             # Dedicated Tokio DbRuntime (16 MiB worker stacks) + TaskTracker
  theme/mod.rs             # PRISM theme & ConnectionEnv semantic helpers
  commands/mod.rs          # GPUI actions & macOS/Linux/Win keybindings
  components/              # Reusable PRISM chrome (ProviderIcon, TabStrip, StatusStrip, Confirm)
  app/
    mod.rs                 # AppServices ($DBX_DATA_DIR/dbx.db Storage), Connections, Tests
    query_ops.rs           # SQL execution, multi-stmt, EXPLAIN, manual Tx, history, saved SQL
    schema_ops.rs          # Schemas, tables, columns, FKs, DDL, Schema Diff, Data Compare, Docs
    multi_model_ops.rs     # Redis, Document/MongoDB, Vector, MQ/Broker, Consul KV
    admin_ops.rs           # Driver runtimes, CSV export, table/SQL import, Transfer, Backup/Restore
    ext_ops.rs             # AI agent_loop, tool approval, PluginRegistry/Host/Marketplace, MCP policy
  features/
    connections/ explorer/ query/ data_grid/ schema/ diagrams/
    nosql/ messaging/ administration/ monitoring/ transfer/ backup/
    assistant/ plugins/ settings/
  workspace/
    mod.rs                 # ThopteraWorkspace shell, tabs, splits, inspector, action dispatch
    commands.rs            # Command Palette & Quick Open modals
    fixtures.rs            # Deterministic visual/live fixture builders (9 views)
    routing.rs             # Connection lifecycle, SQL/Grid/Schema routing, session persistence
    routing_multi_model.rs # Capability-driven workbench routing & Redis/Doc/Vector/KV/MQ callbacks
    routing_ops.rs         # Admin, Monitoring, Transfer/Import/Export, Backup/Restore callbacks
    routing_ext.rs         # AI Assistant streaming, Plugins host/marketplace, MCP policy callbacks
tests/
  visual.rs                # PRISM headless visual audit suite
  integration.rs           # 1M-row SQLite + disposable PostgreSQL, MariaDB and Redis
```

The engine (`dbx-*`) comes from our fork of DBX, and the Tibero SDK from crates.io: [`upstream-sync.md`](upstream-sync.md). Nothing is built from a neighbouring folder.

## Threading, Stack & Direct DBX Coupling

- **GPUI UI Thread**: Owns window state, rendering, input, and layout; never runs blocking I/O or SQL execution.
- **Dedicated Tokio `DbRuntime` (`tasks/mod.rs`)**: Uses a multi-threaded Tokio runtime with `WORKER_STACK_SIZE = 16 MiB` (`dbx_core::scheduled_backup::WORKER_STACK_SIZE`) and `Box::pin(...)` on deep async DBX futures (`run_agent_loop`, `run_transfer`, `import_table_file_core`, `execute_multi_core...`) so nested async state machines remain fast and stack-safe.
- **Platform Boundary (`platform/mod.rs`)**: Isolates macOS AppKit `NSAppearance` synchronization, transparent titlebars, traffic-light insets, and `⌘` shortcut formatting behind `cfg!(target_os = "macos")`, while Windows and Linux use native OS window frames and `Ctrl+` shortcuts.
- **Zero IPC Overhead**: Calls `dbx_core`, `dbx_types`, `dbx_sql`, `dbx_drivers`, `dbx_driver_tibero`, `dbx_formats`, `dbx_plugin_runtime`, `dbx_ai_provider`, and `dbx_platform` directly in-process.
- **Interoperability**: uses the `dbx.db` format of `dbx`, `dbx-mcp` and `dbx-web`. They see the same profile when `DBX_DATA_DIR` points to it.
