# Security

Thoptera enforces credential protection, write isolation, risk classification, and AI/MCP governance at the shared DBX Rust execution boundary (`dbx-core`) rather than relying solely on UI button disabling.

## 1. Credential & Local Storage Encryption

- `AppServices::open_real` (`apps/native-desktop/src/app/mod.rs`) opens `$DBX_DATA_DIR/dbx.db` in the data directory via `Storage::open_with_secret_key_policy(&db_path, SecretKeyPolicy::PlatformDefault)`.
- Database passwords, SSH tunnel passphrases/keys, AI provider API keys (`save_ai_config` / `load_ai_config`), and MCP policies are encrypted using DBX's native keyring/secret codec.
- `ConnectionEditorState` uses masked `InputState` fields (`masked(true)`) for passwords, SSH secrets, and AI API keys (`apps/native-desktop/src/features/connections/mod.rs`, `features/assistant/mod.rs`). Secrets are never persisted into `WorkspaceSession` (`persistence/mod.rs`) or logged in test outputs.

- The secret-store identifiers belong to DBX and do not change with the product name, so existing passwords stay readable. macOS may ask once for permission, because the application identity changed.
- If the profile cannot be opened, Thoptera shows the error. It does not continue with an empty or sample profile.
- TLS without a certificate check only encrypts, and the form says so. A CA file always implies the check. The SSL tab offers what the driver of each engine can do.
- An unknown SSH server key needs the user's consent and is then stored in `known_hosts` in the profile. A changed key asks again, with both fingerprints. A changed key in `~/.ssh/known_hosts` is always refused.
- With "Save password" off, database, SSH, proxy and tunnel secrets are removed before the profile is written. They are asked for when connecting and kept in memory until the app quits.
- Statements that contain a new password are not written to the query history, and the password is masked in error messages.
- A pasted connection URI is cleared after parsing, because it can contain the password.

## 2. Execution-Boundary Policies

- **Read-Only Connections**: Setting `read_only = true` blocks DDL/DML writes inside `dbx-core` even if SQL is submitted through the query editor or assistant (`unlock_connection_writes_core` provides explicit, time-bounded unlock when permitted). Verified in `real_sqlite_end_to_end_and_readonly_safety` and `sqlite_one_million_rows_and_transactions`.
- **Safety Preferences & Confirmation Defaults**: `SafetyPreferences` (`persistence/mod.rs`) enables `confirm_high_risk_sql = true` and `confirm_production_writes = true` by default and synchronizes across **Settings -> Safety & Agents** (`features/settings/mod.rs`). Document-bound `read_only`, `is_production`, and explicit confirmation gating are enforced at the execution boundary across SQL execution, statement runs, staged Data Grid DML applies, Redis mutations, DDL applies, and AI query actions.
- **Production Environment Identification & Guards**: `ConnectionEnv::infer` highlights production targets with `Status::Danger` indicators across Connection Center, Sidebar, and Status Strip (`theme/`), while `is_dangerous_sql_for_database` and `classify_sql_risk_for_database` require explicit native `Dialog` confirmation before executing high-risk/destructive statements (`components/`, `workspace/routing.rs`).
- **Transaction Safety**: Manual transactions (`begin_manual_tx`, `execute_in_manual_tx`, `commit_manual_tx`, `rollback_manual_tx`) and Data Grid staging (`apply_dml_statements` executes batch grid edits atomically inside a single transaction) prevent partial updates.

## 3. AI Assistant & MCP Server Governance

- **AI SQL Permissions**: `run_assistant_turn` (`apps/native-desktop/src/app/ext_ops.rs`) defaults to read-only `AgentSqlPermissions { allow_writes: false, allow_dangerous: false, confirmed_write_sql: None }`.
- **Plugin Tool Approval**: State-changing plugin tool calls emitted via `AgentEvent::ToolApprovalRequired` block until the user clicks **Approve Tool Call** or **Deny** (`resolve_tool_approval` bound to `session_id`).
- **Shared MCP Policy**: **Settings -> MCP Server & Agent Security Policy** (`features/settings/mod.rs`) reads and saves `McpGlobalPolicy` (`read_only`, `allow_dangerous_sql`, `prompt_high_risk_sql`) directly into shared `dbx.db`, enforced by both Thoptera and `dbx-mcp`.

## 4. Destructive Actions

- These ask first and name the target: dropping objects, deleting connections or keys, replacing rows in a transfer, writing a transfer, import or SQL file to production, and restoring a backup.
- Transfers append unless the user chooses to delete existing rows. A transfer onto itself is refused.
- The table designer refuses to alter a table that it cannot reproduce exactly.
- Grid saves identify rows by primary key. Without one, every column is matched and the affected row count is checked before the commit.

## 5. Before Any Public Release

- The recovery history of this repository contains Navicat screenshots and validation files with internal host names. Deleting files does not remove them from history, so the public repository starts from DBX's history and never receives these branches.
- Before each push of new history, check every reachable object, not only the current files.
- Packages are signed ad hoc or not at all; see [`packaging.md`](packaging.md).
