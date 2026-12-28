# Product & Interaction Design

## Reference: Navicat Premium 18 for macOS

Thoptera follows the layout, density and multi-document workflow of Navicat Premium 18 and keeps DBX's engines. It uses none of Navicat's assets, code or text. Navicat is a trademark of its owner, who has no part in this project.

## Workspace Modal Sheets & Context Binding

Thoptera keeps the Navicat Main Window toolbar pinned and opens `Connection Manager`, `Connection Properties`, `Preferences`, and `Plugins & Extensions` as compact native macOS modal sheets (`SurfaceRole::Dialog`, dismissible with `Esc` or backdrop click). Inside `Workspace`, every Navigation Pane tree, `Objects` tab filter/listing, document tab, provider-aware toolbar category, SQL execution, staged DML preview, Redis/Document/KV mutation, right Information/AI pane, and bottom Status Strip resolves from the active connection and active document tab (`connection_id`, `database`).

## Navicat Premium 18 Window Composition (`1440×880` Default)

1. **Unified Titlebar & Provider-Aware Main Toolbar (`components/toolbar.rs`, `70 px`)**:
   - `Connection ▾`, `New Query` / `Console` / `Search` / `Publish`, `Table` / `Keys` / `Collections` / `Indexes` / `Prefixes` / `Topics`, `View`, `Function`, `User`, `Others ▾`, `Query`, `Backup`, `Transfer`, `Model`, `Monitor`, and right-aligned `View` (`i | ✦`) Info/AI toggle using multi-color embedded vector assets (`NavIconKind`), automatically disabling unsupported categories per `ProviderCapabilities`.
2. **Flattened Left Multi-Connection Navigation Pane (`features/explorer/mod.rs`, `220 px`)**:
   - Single gap-free `uniform_list` of compact `22px` rows across connection groups, full-color `ProviderIcon` logos (zero letter avatars), expanded databases/schemas/tables/views/functions with right-click context menus, and a pinned `30 px` bottom search & filter strip (`active_only`, `favorites_only`).
3. **Center Document Pane (`28 px` Flat Tab Bar with Pinned Leftmost `Objects` Tab)**:
   - **`Objects` Tab (`features/objects/mod.rs`)**: Action strip (`Open`, `Design`, `New`, `AI`, `Delete`, `Import`, `Export`, `Refresh`, Detail/ER switcher, Search) and dense multi-column object listing (`#1B4D5C` Light / `#0A64D1` Dark selection).
   - **Data Grid (`features/data_grid/mod.rs`)**: Two-line typed column headers (`# INT`, `T TEXT`, `# DEC`, `◷ TIMESTAMPTZ`, `{} JSONB`, PK key icons), Grid/Form display switcher, `30 px` bottom bar (`+`, `-`, `✓`, `✕`, `↻`, `Data | Struct | Index`, SQL preview, paging, `Limit`).
   - **Query Editor (`features/query/mod.rs`)**: `32 px` query bar (`ProviderIcon`, DB scope, green `Run`, `Explain`, `Stop`, `Save`, `Format`, `Tx`, `Limit`), centered Result Pill Bar (`Message`, `Summary / Plan`, `Result 1..N` active `#0A64D1`), and `Data | Info` sub-bar.
   - **ER Diagram (`features/diagrams/mod.rs`)**: Architectural grid canvas, deep Navicat blue card headers (`#2B5EA3` Light / `#275796` Dark), PK/FK icons, Crow's foot cardinality, and bottom zoom/layout/export bar.
4. **Right Shared Information & AI Pane (`features/info_pane/mod.rs` / `features/assistant/`, `276 px`)**:
   - Toggled from toolbar `View` (`i | ✦`): `General`, `DDL` markdown, `Properties` / `Field Details`, `Snippets`, `History`, and docked SQL-aware AI Assistant.
5. **Compact Bottom Status Bar (`components/status_strip.rs`, `24 px`)**:
   - Document-bound connection icon, connection/database/dialect labels, read-only & transaction indicators, selection/row/timing summary, and active background task counter.

## Primary Keyboard Map

| Shortcut | Action |
|---|---|
| `⌘K` / `Ctrl+K` | Command Palette (Navigation, Query, Operations, Connections) |
| `⌘P` / `Ctrl+P` | Quick Open (Database Tables & Views) |
| `⌘T` / `Ctrl+T` | Open Connection Center |
| `⌘N` / `Ctrl+N` | New SQL Query Tab |
| `⌘W` / `Ctrl+W` | Close Active Tab |
| `⌘↵` / `Ctrl+Enter` | Execute SQL / Statements |
| `⌘.` / `Ctrl+.` | Cancel Running Query |
| `⌘S` / `Ctrl+S` | Apply Staged Data Grid Edits / Save Query |
| `⌘B` / `Ctrl+B` | Toggle Explorer Sidebar |
| `⇧⌘E` / `Ctrl+Shift+E` | Go to the Navigation Pane: arrows, Home, End and Page keys move, Left and Right close and open, Enter connects or opens. The Objects list has the same keys, and Shift for ranges |
| `↵` or `F2` in a grid | Edit the current cell |
| `⌘\` / `Ctrl+\` | Toggle Split Pane |
| `⌥⌘I` / `Ctrl+Alt+I` | Toggle Contextual Inspector |
| `⌘J` / `Ctrl+J` | Toggle Docked AI Assistant |
| `⇧⌘L` / `Ctrl+Shift+L` | Format SQL Document |
| `⌘,` / `Ctrl+,` | Open Settings |

## Rules found by working with it

- One click chooses, a double-click opens. A click never folds the connection that is open.
- A new query belongs to the database and schema chosen in the tree.
- Refresh reads databases and schemas again too, and shows what others created.
- What is on the screen belongs to what is chosen. While another key, page or table is read, the one before is gone, so that no command reaches it. An answer that comes late is thrown away.
- Text or changes that are not saved are never dropped without a question: closing, quitting, refreshing a structure, or choosing another key.
- A value of Redis is saved only if it is still what was read. What another program changed is reported and not replaced.
- A new page of a table begins at its first row.
- A saved query has one name and one text. A name that exists is refused, whatever its capital letters.
