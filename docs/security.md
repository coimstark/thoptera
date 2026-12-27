# Security

Thoptera enforces credential protection, write isolation, risk classification, and AI/MCP governance at the shared DBX Rust execution boundary (`dbx-core`) rather than relying solely on UI button disabling.

## 1. Credential & Local Storage Encryption

- `AppServices::open_real` (`src/app/mod.rs`) opens `$DBX_DATA_DIR/dbx.db` without reading the key of the saved secrets. See [When the key is read](#when-the-key-is-read).
- Database passwords, SSH tunnel passphrases/keys, AI provider API keys (`save_ai_config` / `load_ai_config`), and MCP policies are encrypted with DBX's secret codec (AES-256-GCM).
- `ConnectionEditorState` uses masked `InputState` fields (`masked(true)`) for passwords, SSH secrets, and AI API keys (`src/features/connections/mod.rs`, `features/assistant/mod.rs`). Secrets are never persisted into `WorkspaceSession` (`persistence/mod.rs`) or logged in test outputs.

- The identifiers of the keychain item belong to DBX and do not change with the product name, so passwords saved by 0.1.0 and 0.1.1 can still be read and moved.
- If the profile cannot be opened, Thoptera shows the error. It does not continue with an empty or sample profile.
- TLS without a certificate check only encrypts, and the form says so. A CA file always implies the check. The SSL tab offers what the driver of each engine can do.
- An unknown SSH server key needs the user's consent and is then stored in `known_hosts` in the profile. A changed key asks again, with both fingerprints. A changed key in `~/.ssh/known_hosts` is always refused.
- With "Save password" off, every secret of the connection is removed before the profile is written: database, SSH, proxy and tunnel, and passwords inside a connection URL, URL parameters or provider settings. They are asked for when connecting and kept in memory until the app quits.
- Statements that contain a new password are not written to the query history, and the password is masked in error messages.
- A pasted connection URI is cleared after parsing, because it can contain the password.

### Saved secrets

There is one store. Saved secrets are encrypted in `dbx.db` with a random 256-bit key that belongs to this profile only. The key is in the profile as well, in one of two forms:

| | Where the key is | What opens it |
|---|---|---|
| Default | `.dbx/secret.key`, readable for the owner's account only (on Windows by the access rights of the user's profile folder) | Nothing to enter |
| With a master password | `master-key.json`, encrypted with AES-256-GCM under a key that Argon2id (64 MiB, 3 passes, random salt) derives from the password. `.dbx/secret.key` does not exist | The master password, once after each start or lock |

Neither form depends on the program: not on its signature, version, place or content. An update, a reinstallation or a move of the app therefore changes nothing, as long as the profile folder stays.

**What this protects, and what it does not.**

- The default protects a copy of `dbx.db` on its own: a synchronized file, an attachment, a backup without the key. It does **not** protect against a program that already runs under your account, or a person who can read your files: they can read the key like Thoptera does. The same is true of a copy of the whole profile folder. Full-disk encryption protects a computer that is switched off.
- With a master password, the files alone are not enough. While the store is locked, nobody can read the saved secrets without the password. While it is open, the key is in the memory of Thoptera, and a program that can read that memory can read the key.
- Backups and copies of the profile made before the master password was set still contain the key. Setting it does not change them.
- The names, addresses and user names of connections are not encrypted, and neither is what you type into URL parameters. The form warns about a password there.

**How it behaves.**

- Starting the app and listing connections read no secret (`src/app/saved_secrets.rs`). The first action that needs one opens the store.
- Connection properties hide a secret until you press the eye. Showing and copying work with the value that was saved. While the store is locked, both ask for the master password first. A copied password is on the clipboard like any other text, and other programs can read it there.
- Removing a password, or switching "Save password" off, deletes the stored secret when the connection is saved. SQLite is told to overwrite deleted content (`secure_delete`), and its log is emptied.
- Setting, changing or removing the master password encrypts the key again, not the secrets. Every saved password stays.
- "Lock Now" forgets the key and the saved passwords in memory. Connections that are open stay open. An open properties window hides its passwords again.
- **A forgotten master password cannot be recovered.** There is no second key and no way around it. "Delete Saved Passwords" in Preferences deletes them and starts again without a master password; the connections stay.
- If the key is missing or does not fit, Thoptera says so and changes nothing. It never makes a new key for data that an old one encrypted. Restore `.dbx/secret.key` from a backup of the profile, or delete the saved passwords.
- Several processes can use one profile. Changes of the key hold a file lock, and new files are written beside the old ones and renamed.
- The background backup never asks. With a master password it cannot read the saved passwords, so backups run only while Thoptera is open and unlocked.
- Exports, the query history and error messages contain no saved secret. DBX's MCP server hands out no passwords, and showing them in the window did not change that. A `dbx-mcp` or `dbx-cli` that is pointed at this profile uses its key as before; with a master password it reports that one is required.

**Moving from 0.1.0 and 0.1.1.** Those versions kept one key in the credential store of the system: macOS Keychain, Windows Credential Manager or the Secret Service of Linux. 0.1.1 could also use a master password.

- The move happens once, when a saved password is first needed. On macOS the system asks for permission a last time, because the item was created by a program with another signature. Thoptera explains this first. A profile with a master password asks for that password.
- The new key is written first. Then all secrets are encrypted again in one transaction, and read back before the old way in is given up. If you refuse, or the move is interrupted or fails, the profile opens as before and the next attempt starts again. A secret that could not be read is left as it is.
- The old key in the credential store is neither changed nor deleted, because DBX and other profiles may use it. It no longer opens anything in the moved profile.
- 0.1.0 and 0.1.1 cannot read the saved passwords of a profile that was moved, and they do not damage it: 0.1.0 refuses to open the profile and names a key that does not fit; 0.1.1 lists the connections and asks for a master password, although none was set. Going back to them is not supported. To be able to, copy the profile folder before updating.

## 2. Execution-Boundary Policies

- **Read-Only Connections**: Setting `read_only = true` blocks DDL/DML writes inside `dbx-core` even if SQL is submitted through the query editor or assistant (`unlock_connection_writes_core` provides explicit, time-bounded unlock when permitted). Verified in `real_sqlite_end_to_end_and_readonly_safety` and `sqlite_one_million_rows_and_transactions`.
- **Safety Preferences & Confirmation Defaults**: `SafetyPreferences` (`persistence/mod.rs`) enables `confirm_high_risk_sql = true` and `confirm_production_writes = true` by default and synchronizes across **Settings -> Safety & MCP** (`features/settings/mod.rs`). Document-bound `read_only`, `is_production`, and explicit confirmation gating are enforced at the execution boundary across SQL execution, statement runs, staged Data Grid DML applies, Redis mutations, DDL applies, and AI query actions.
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
