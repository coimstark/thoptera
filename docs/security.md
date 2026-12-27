# Security

Thoptera enforces credential protection, write isolation, risk classification, and AI/MCP governance at the shared DBX Rust execution boundary (`dbx-core`) rather than relying solely on UI button disabling.

## 1. Credential & Local Storage Encryption

- `AppServices::open_real` (`src/app/mod.rs`) opens `$DBX_DATA_DIR/dbx.db` without reading the key of the saved secrets. See [When the key is read](#when-the-key-is-read).
- Database passwords, SSH tunnel passphrases/keys, AI provider API keys (`save_ai_config` / `load_ai_config`), and MCP policies are encrypted using DBX's native keyring/secret codec.
- `ConnectionEditorState` uses masked `InputState` fields (`masked(true)`) for passwords, SSH secrets, and AI API keys (`src/features/connections/mod.rs`, `features/assistant/mod.rs`). Secrets are never persisted into `WorkspaceSession` (`persistence/mod.rs`) or logged in test outputs.

- The secret-store identifiers belong to DBX and do not change with the product name, so existing passwords stay readable.
- If the profile cannot be opened, Thoptera shows the error. It does not continue with an empty or sample profile.
- TLS without a certificate check only encrypts, and the form says so. A CA file always implies the check. The SSL tab offers what the driver of each engine can do.
- An unknown SSH server key needs the user's consent and is then stored in `known_hosts` in the profile. A changed key asks again, with both fingerprints. A changed key in `~/.ssh/known_hosts` is always refused.
- With "Save password" off, every secret of the connection is removed before the profile is written: database, SSH, proxy and tunnel, and passwords inside a connection URL or provider settings. They are asked for when connecting and kept in memory until the app quits.
- Statements that contain a new password are not written to the query history, and the password is masked in error messages.
- A pasted connection URI is cleared after parsing, because it can contain the password.

### When the key is read

Saved secrets are encrypted in `dbx.db` with one key. By default that key is in the credential store of the system.

- Starting the app, listing connections and saving a connection without a password never read the key. Connections are listed without their secrets (`src/app/saved_secrets.rs`); the first action that needs one opens the store. The key then stays in memory until the app quits.
- macOS ties the permission to read a keychain item to the signature of the app. Ours is ad hoc and differs in every build, so macOS asks once after each update. This cannot be avoided without a certificate. The engine first tries a read that is not allowed to show a dialog. Only if macOS would ask does Thoptera explain why, and only if the user continues does the system's dialog appear. A refusal leaves everything as it was, and the next attempt asks again.
- The background backup never asks. It reports that access is missing.
- **Master password** (Preferences, Safety & Agents): the alternative to the system's store. The key is then kept in `master-key.json` in the profile, encrypted with AES-256-GCM under a key that Argon2id (64 MiB, 3 passes, random salt) derives from the password. The saved data is not rewritten. Without the password nobody can read the saved secrets, and nobody can recover it. A copy that was already in the system's store stays there, because other DBX programs may use it. DBX's own programs cannot open the saved secrets of such a profile once that copy is gone.
- We do not loosen access lists in the keychain, and we never store the key unprotected beside the data.

## 2. Execution-Boundary Policies

- **Read-Only Connections**: Setting `read_only = true` blocks DDL/DML writes inside `dbx-core` even if SQL is submitted through the query editor or assistant (`unlock_connection_writes_core` provides explicit, time-bounded unlock when permitted). Verified in `real_sqlite_end_to_end_and_readonly_safety` and `sqlite_one_million_rows_and_transactions`.
- **Safety Preferences & Confirmation Defaults**: `SafetyPreferences` (`persistence/mod.rs`) enables `confirm_high_risk_sql = true` and `confirm_production_writes = true` by default and synchronizes across **Settings -> Safety & Agents** (`features/settings/mod.rs`). Document-bound `read_only`, `is_production`, and explicit confirmation gating are enforced at the execution boundary across SQL execution, statement runs, staged Data Grid DML applies, Redis mutations, DDL applies, and AI query actions.
- **Production Environment Identification & Guards**: `ConnectionEnv::infer` highlights production targets with `Status::Danger` indicators across Connection Center, Sidebar, and Status Strip (`theme/`), while `is_dangerous_sql_for_database` and `classify_sql_risk_for_database` require explicit native `Dialog` confirmation before executing high-risk/destructive statements (`components/`, `workspace/routing.rs`).
- **Transaction Safety**: Manual transactions (`begin_manual_tx`, `execute_in_manual_tx`, `commit_manual_tx`, `rollback_manual_tx`) and Data Grid staging (`apply_dml_statements` executes batch grid edits atomically inside a single transaction) prevent partial updates.

## 3. AI Assistant & MCP Server Governance

- **AI SQL Permissions**: `run_assistant_turn` (`src/app/ext_ops.rs`) defaults to read-only `AgentSqlPermissions { allow_writes: false, allow_dangerous: false, confirmed_write_sql: None }`.
- **Plugin Tool Approval**: State-changing plugin tool calls emitted via `AgentEvent::ToolApprovalRequired` block until the user clicks **Approve Tool Call** or **Deny** (`resolve_tool_approval` bound to `session_id`).
- **Shared MCP Policy**: **Settings -> MCP Server & Agent Security Policy** (`features/settings/mod.rs`) reads and saves `McpGlobalPolicy` (`read_only`, `allow_dangerous_sql`, `prompt_high_risk_sql`) directly into shared `dbx.db`, enforced by both Thoptera and `dbx-mcp`.

## 4. Destructive Actions

- These ask first and name the target: dropping objects, deleting connections or keys, replacing rows in a transfer, writing a transfer, import or SQL file to production, and restoring a backup.
- Transfers append unless the user chooses to delete existing rows. A transfer onto itself is refused.
- The table designer refuses to alter a table that it cannot reproduce exactly.
- Grid saves identify rows by primary key. Without one, every column is matched and the affected row count is checked before the commit.

## 5. Before Any Public Release

- The recovery history of this repository contains Navicat screenshots and validation files with internal host names. Deleting files does not remove them from history, so those branches are never pushed.
- Before each push of new history, check every reachable object, not only the current files.
- Packages are signed ad hoc or not at all; see [`packaging.md`](packaging.md).
