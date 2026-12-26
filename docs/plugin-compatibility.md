# Plugin Compatibility

Thoptera preserves DBX's native Rust plugin runtime (`dbx-plugin-runtime`), manifest schema, permission declarations, trust verification, sidecar lifecycle, and host observation bus while enforcing an explicit **Zero-WebView** desktop boundary.

## What Works Natively in Thoptera

- **Discovery & Trust**: `PluginRegistry::list_installed()` (`crates/dbx-plugin-runtime/src/plugins.rs`) and `PluginMarketplace` (`crates/dbx-plugin-runtime/src/plugins/marketplace.rs`) resolve versioned plugin containers, target compatibility, and signed/trusted repository catalogs.
- **Sidecar Process Lifecycle**: `PluginHost` starts, monitors, invokes RPC/binary channels, and stops native sidecar processes (`activate_plugin`, `stop_plugin`, `uninstall_plugin`, `list_active_plugin_sessions` in `apps/native-desktop/src/app/ext_ops.rs`).
- **Connection Providers & External Agents**: Connection providers, driver runtimes, and MCP tools contributed by compatible plugins participate in `ConnectionConfig`, `DbRuntime`, and `agent_loop`.
- **Interactive Tool Approval**: Non-read-only plugin MCP tools suspend in `dbx_core::tool_approval::register_tool_approval` and surface an explicit `PendingApprovalCard` in Thoptera's AI Assistant (`resolve_tool_approval`).

## Legacy HTML / JavaScript Workbench Handling

Upstream DBX plugins may declare `PluginContribution::Workbench` entries pointing to legacy HTML/JavaScript UI bundles.

- **No Embedded WebView**: Thoptera (`apps/native-desktop`) deliberately has zero dependency on Tauri WebView, Chromium, Electron, or local HTML/CSS UI rendering.
- **Explicit Browser Handoff**: In `Plugins` (`apps/native-desktop/src/features/plugins/mod.rs`), plugins with `PluginContribution::Workbench` contributions are flagged explicitly and provide an **Open DBX Web** / **Web UI** action (`cx.open_url("http://127.0.0.1:3000")`) to open legacy UI workbenches in the user's system browser backed by `dbx-web`.
- **Limitation**: Arbitrary third-party HTML/JS plugin panels do not render inline inside GPUI tabs. To render inline in Thoptera without `dbx-web`, a plugin must be ported to native PRISM/GPUI host contributions or expose backend sidecar/MCP tools consumed by Thoptera's native views.
