# Execution ledger

The durable state of the takeover. Update it when something is finished, decided, measured or blocked. Do not restart the audit.

## Baseline and commits

- Upstream: DBX `v0.6.85` (`98d85d34`), merged into the `v0.6.81` baseline. No newer stable release on 2026-12-26.
- `main` is the development branch and the one that is published. Up to `53c768f6b` this repository contained all of DBX; that state and DBX's history are on the branch `archive/before-dbx-split`. `main` has a history of its own since then, with Thoptera's commits only: see [`upstream-baseline.md`](upstream-baseline.md). Commits named below up to `53c768f6b` are those of the archive. The recovery branches of the takeover stay on the owner's Mac and are never pushed.
- Entries below that name `dbx-core` tests, the architecture test, the companion programs or `-p thoptera-desktop` were made in that older layout. The engine is now the branch `thoptera` of `coimstark/dbx`, pinned in `Cargo.toml`.

## Decisions

- Stack is unchanged: DBX, GPUI, PRISM UI. Navicat Premium 18 is the interface reference, Fluent UI System Icons the only icon family.
- DBX crate names, notices and secret-store identifiers stay. Everything the user sees is Thoptera.
- An existing `coimmand` profile folder is renamed to `thoptera`, or used in place if that fails.
- Edits are staged and committed explicitly. Transfers append by default. Structure changes that drop something always ask.
- Backups with the app closed run through a login job the user switches on, as upstream does it.
- Changing an index or a foreign key replaces it. What the form cannot show is kept, and an incomplete change is refused instead of becoming a drop.
- Privileges on columns follow each engine (`src/app/column_privileges.rs`). New ones are granted before others are taken back, and the result is read again and compared. MySQL's grant option is not offered, because it holds for the whole table. Oracle can only take a privilege back for the whole table, so that is refused where the account would lose more than was asked for, or where the login cannot see every grant.
- An aggregation with `$out` or `$merge` counts as a write: it is confirmed, and refused on a read-only connection. Options that would replace the pipeline are refused.
- Changing a trigger must not lose anything the catalog knows about it, and must not leave the table without it (owner, 2026-12-26). The engine does this in `dbx-core/schema/table_triggers.rs`; a change it cannot make safely is refused, not announced with a warning.
  - PostgreSQL: everything runs in one transaction. Definition, firing state, comment and extension dependencies come back. Copies on partitions, and triggers whose partitions differ, are refused.
  - MySQL and MariaDB commit each statement. The table is write-locked, the trigger is compared with what was loaded, the new one is created under a trial name first, and the old one is restored if the last step fails. Definer, SQL mode, character set, collation and order are kept and read back. A lost connection is reported as an unknown outcome with the old definition.
  - SQL Server, Oracle and Dameng: no change of a definition, because no server was available to prove a safe way.
- `tibero-rs` is an independent public SDK on crates.io, and an ordinary dependency of this repository. The driver is part of every build. Earlier notes that called the SDK private were wrong.
- Tibero never uses JDBC. The SDK speaks the server's protocol itself (owner, 2026-12-27), so nothing has to be installed, and since 0.1.4 this is the only way (owner, 2026-12-28). Writing was proven, the vendor's library gave the same results, and the external driver ignored the schema of a query. Its one extra, a client on another computer, is an SSH tunnel. A saved connection with a driver host is refused with that advice. The SDK keeps its vendor backend.
- Saved secrets have one store (owner, 2026-12-27): encrypted in the profile, with a random key of the profile in `.dbx/secret.key`. A master password is an optional layer that seals that key; it is not another store and off by default. The credential store of the system is only read once, to move a profile of 0.1.0 or 0.1.1. This replaces the choice between keychain and master password of 0.1.1. The key beside the data does not protect from programs of the same account; the documents say so. Secrets are still read when they are first used, never at startup. Thoptera is a preview without a user base to protect: no further support for old formats, no fallback, no support for going back to an older version. The one move from 0.1.0 and 0.1.1 stays.
- Commits carry no AI attribution.
- Three public projects, on the owner's instruction of 2026-12-26: this application, a GitHub fork of DBX with our engine changes, and `tibero-rs`. The application uses the fork as a Git dependency pinned to one commit. No vendored engine and no synchronization scripts.
- Verified engine changes that suit DBX are offered in small pull requests, without asking the owner for each one (instruction of 2026-12-26). They are never merged by us, and this application does not wait for them. A security defect is reported privately.
- The mark and wordmark follow the brand board the owner approved on 2026-12-26. The board itself stays on the owner's Mac and is ignored by Git. `app-icon/*.svg` and `brand/*.svg` are the sources; `scripts/build-app-icons.py` renders the rest. The interface keeps its own colours and icons.
- Releases are built once (owner, 2026-12-27). The candidate that was built, started and attested is what gets published; a tag compiles nothing. Files of different runs are never mixed.
- The website leads with workflows, databases and usability; the technology stands under "Under the hood" (owner, 2026-12-27). It is a separate Astro project in `website/` with its own workflow.
- The site and a mirror of the release files run at <https://thoptera.coim.uk>, as one more application of the existing Dokploy server (owner, 2026-12-28). GitHub Releases stays the source. A file that a security product blocked or is still checking is not mirrored before it was cleared.
- `main` cannot be deleted or force-pushed, and a tag `v*` cannot be moved or deleted once it exists, here and in `tibero-rs` (GitHub rulesets, owner, 2026-12-27). Nobody can bypass them; only an administrator can change the rules. No status check is required: the CI has path filters, so a change of documents alone would wait for checks that never run. The promotion job demands a passed CI for the exact commit instead.
- Distribution costs nothing: ad-hoc or no signatures, public runners, attestations. See [`packaging.md`](packaging.md).

## Defects fixed at their source

| Defect found | Effect |
|---|---|
| Table designer dropped identity, auto-increment, length and default attributes | Opening a table queued DDL that would have altered it |
| Transfer always emptied the target, without asking; source and target defaulted to the same connection | Data loss |
| Drop ignored the object kind and sometimes the schema | Could drop a different table |
| Backup schedules were stored but never run | No backups |
| Restore, connection deletion and key deletion had no confirmation | Data loss |
| Failed or partial transfers were reported as finished | False success |
| Grid edits compared by leading columns when a table had no primary key | Could change several rows |
| Values were converted through floating point or guessed text | Wrong decimals, `NULL` against "NULL", lost leading zeros |
| Table tabs ignored the database name | The same table name in another database showed the wrong data |
| A profile that failed to open was replaced by sample data | Hidden data loss |
| Cells could not be edited in the grid; Escape was captured globally | Core workflow missing |
| Object lists were silently cut at 500 and 120 entries | Missing objects |
| Native Tibero driver did not compile; `read_only` was ignored in it | No connectivity possible |
| No menus on Linux and Windows; no session save on quit | Missing functions |
| Tibero `DATE` values used the server's session format | The time of day was dropped without a warning |
| Tibero results larger than the row limit | The query failed instead of being cut and marked as cut |
| Tibero export without a limit stopped at 10,000 rows | Incomplete file reported as finished |
| The list of MongoDB indexes read a field the engine does not have | Raw JSON instead of the keys |
| Choosing another MongoDB collection left the indexes of the one before on the screen | Wrong indexes under the new name |
| Query history was written to `query_history.json`, which DBX counts as data that was never migrated | **After the first query and a restart no backup ran, without a message** |
| "Save password" off still stored the password, encrypted | Credential kept against the user's choice |
| A failed statement in a batch was logged as a result and stored in the history as a success | False success |
| Refused structure changes, data synchronization, table and schema loading failed without a message | Hidden failures |
| Server administration and SQL completion compared engines by names that do not exist | Every server was sent SQLite's `PRAGMA`s |
| Tibero: a second server could not be reached, because the client caches the DSN file | `IM002` for every connection after the first |
| Tibero: one dead connection closed the whole pool | No further query until the connection was reopened |
| Tibero: one transaction per client, shared by everyone using it | Statements could land in another tab's transaction |
| Import made every column text and had no mapping | Lost types |
| Nothing answered DBX's question whether to trust an SSH server | Every SSH tunnel to a new server was refused |
| The CA file and client certificates in the SSL tab never reached the PostgreSQL driver, and no check was ever requested | **Any certificate was accepted**, also from another authority |
| `sslmode=verify-full` and escaped characters in pasted URIs were lost | Weaker security than asked for; wrong passwords |
| Tunnels needed IPv6 to find a local port (DBX) | No tunnel on computers without IPv6 |
| Double-clicking a connection dismissed its own dialog | No way to connect with a prompt |
| Transfers had no column mapping | A target with other column names could not be filled |
| Results of background tasks were delivered to the window that last drew the workspace. When that was a secondary window and it closed, the result was dropped | **"Connect" in the new-connection window connected and saved, but the main window showed no connection and a task that never ended.** Seen live on macOS |
| No process-wide `rustls` provider was installed | Every Redis and MongoDB connection with TLS would panic |
| The TLS switch replaced `ssl-mode=verify_ca` and `verify_identity` for MySQL (DBX) | Any certificate was accepted although a check was requested |
| Parameters of a pasted URI that the editor does not know were dropped | Settings lost without a message |
| Twelve provider marks were taller than their tile | Clipped icons, seen live for SQLite and Impala |
| Actions used the last clicked connection instead of the one shown (Objects, Design, DDL, administration, backup, ER diagram) | **An action could reach another server than the one on screen** |
| The structure comparison ignored indexes, foreign keys, triggers and views, and treated a table it could not read as empty | Wrong scripts, including drops |
| The comparison result stayed after its target was changed; the script shown was not the one executed; it could be deployed twice and its failure was not shown | Changes to the wrong database, hidden failures |
| A MySQL view was exported with the name of its database (DBX) | **Restoring under another name failed or changed the original database.** Found by the new MariaDB restore test |
| A pasted URI without a password kept the password of the server before it | A credential could be sent to another server |
| Proxy passwords and tunnel tokens were stored although "Save password" was off; a proxy password was reused as a tunnel token | Credential kept against the user's choice |
| An unreadable session file was overwritten | Lost tabs and unsaved SQL |
| Restore did not exist for server databases, and nothing said so | Backups without a way back |
| Errors while loading a table structure or the function list were dropped | Incomplete lists shown as complete |
| Objects said "empty" after a restored tab had connected | False information |
| Inserting a snippet emptied the undo history; the keyboard focus was lost after the cell menu; the active tab was hidden when the tabs did not fit; "Open" in the info pane treated a backup entry as a table | Interface defects |
| Saving a backup schedule gave no sign; its delete button was pushed out of view; times were UTC without saying so | Schedules were saved twice |
| "MySQL…" in the Connection menu opened the type chooser | A choice had to be made twice |
| `b0f85876f` changed a signature and left `dbx-core`'s own tests uncompilable. Nobody noticed, because only the app's tests were run | 4,900 engine tests did not run for several commits. Fixed; the Linux CI job now includes them |
| The MCP catalog did not offer execution plans for Tibero | Missing function |
| In a narrow window the page size and view buttons under the grid were cut off | Controls out of reach. Found by the visual audit |
| Changing the database or schema of a transfer kept the column mapping and table list of the place before; a slow answer could arrive after another connection was chosen | Mapping of another table |
| The macOS and Linux packaging scripts were not executable | The documented command failed |
| MySQL 8 returns check constraints with escaped quotes (DBX) | An unedited table proposed DDL. Found by the MySQL 8.4 container on the first complete CI run |
| In a narrow window the end of the query toolbar was cut off | Commit and Rollback of a manual transaction could be out of reach |
| Starting with a file while the profile could not be opened ended the program, because the notice was requested before its window was ready | A crash in place of the reason |
| The toolbar kept marking Model, Transfer or Monitor after another tab came to the front; the diagram counted views as tables | False information. Both found on the pictures for the README |
| The licence script used the code page of the system for UTF-8 text | No Windows package |
| A statement refused inside a PostgreSQL transaction was reported as "db error" (DBX) | The reason for a refused structure change or save was missing. Found by operating the whole app |
| The information pane kept the value from before an edit in the grid, and its "Stage" button would have written it back | A corrected value could be undone unnoticed |
| Types of SQLite result columns were guessed from the values when the table declares none | Two pages of an export could differ in their types, and the export stopped. Found by the review of our pull request |
| Error messages ended with DBX's advice to switch on a setting that Thoptera does not have | Misleading help |
| Changing a connection that has a saved password kept the old settings, because the form was saved on top of the list entry, which has no secrets (never released) | **Every change was lost without a message**, turning "Save password" off included. Found by operating the packaged 0.1.1 candidate; that candidate was discarded |
| The password in the URL of a MongoDB connection was shown in clear in the properties, and changes to it were ignored | A password could be read over the shoulder, and a new one was not used |
| A password among the URL parameters was stored with "Save password" off | A secret was kept against the choice of the user |
| On Tibero, every user was listed as a database, and opening one replaced the configured database (DBX) | **Tables did not load from the tree in 0.1.2:** the server refuses the name of a schema as `DB_NAME`. The live checks had used the schema of the login with the configured database, and never opened a schema from the tree |
| The list of Tibero schemas was always empty (DBX) | The comparison and the query builder found no schema |
| Statements on Tibero ignored the schema they belong to (DBX) | Names without a schema belonged to the login, also in manual transactions and plans |
| Table definitions on Tibero used the reserved word `DDL` as a column name, and the list of triggers read a column that Tibero does not have (DBX) | Definitions, triggers and the comparison of schemas ended in an error |
| Tibero was missing wherever DBX asks for Oracle: saves in the grid, the designer, dropping an index, copying a table, import, transfer, comparison, export (DBX) | Dates and large objects were refused or stored wrongly, and generated statements failed. Found by the first live writing test |
| The last semicolon of a procedure, function or trigger was cut off on Tibero (DBX) | **A saved object became invalid without a message** |
| Text went into a `CLOB` on Tibero (DBX) | Characters outside the basic plane were replaced without an error |
| `FLOAT`, `NUMBER` and `TIMESTAMP(n)` of Oracle and Tibero became smaller types in MySQL (DBX) | Rounded numbers and lost fractions of a second, without a message |
| The numbering of an identity column started at 1 after a transfer into Tibero (DBX) | The next insert met a copied number |
| The definition of a Tibero table left out its indexes (DBX) | A restored backup had none |
| Text exported from Tibero doubled every backslash (DBX) | Changed text after a restore |
| A failed transfer reported only how many tables failed | The reason was missing |
| An accepted suggestion was inserted beside the typed letters | `selSELECT frFROM`. Reported by the owner for 0.1.4 |
| Suggestions did not know the schema, the aliases or a new table | Wrong or missing names |
| Closing a tab or the app dropped the text of an unsaved query without a question | Lost work |
| The commands of the command palette did nothing | Missing functions |
| A connection that finished opening hid the document in front | The user wrote in, or clicked on, something else |
| Making schemas or tables equal ran deletions without a confirmation | Data loss |
| The differences of two schemas were not a valid patch, and the view stayed empty without a message | Hidden failure |
| Redis: renaming and creating a key sent the name in the wrong form | It never worked, and a name that happens to be valid Base64 would have reached another key |
| Redis: a renamed key stayed open under its old name, and Delete then reported success | False success |
| Redis: a new key replaced the value of an existing one | Data loss; it is refused now |
| Format cleared the undo history of the editor | The text before could not be brought back |
| The split view could show the same document twice | Useless view |
| "Run" had no role or name for the system | Not usable with a screen reader or automation |
| The packaging script for macOS dropped what `hdiutil` said | A failure without a message |
| A transfer from PostgreSQL to MySQL and MariaDB wrote binary values as text, cut microseconds and decimals, and refused tables with ordinary defaults (DBX, `f1e30b7d9`) | Changed values, or no transfer |
| A transfer named the rows of its last table as the rows of all | False report |
| Redis: a command given right after choosing another key went to the key before, while the server was still answering | Another key renamed or deleted |
| Redis: a second save of the same key was refused as somebody else's change | Lost work |
| Redis: an edited value was dropped without a question by choosing another key or closing the tab | Lost work |
| Redis: the open key was kept when the database changed | A command could reach a key of the same name in the other database |
| Redis: scores of sorted sets, a time that is no number, long values shown in part, and keys that somebody deleted were saved wrongly or brought back | Changed or returned data |
| The designer dropped a field that was added while the table was still being read, and its refresh dropped unsaved changes without a question | Lost work |
| A new page of a table kept the scroll position of the one before | The reader began in the middle |
| A new query ignored the database chosen in the tree; "New Query on Table" named the wrong database, left out quotes and used `LIMIT` everywhere | A statement in the wrong place, or one that cannot run |
| Restored tables stayed empty after connecting; a click on the open connection folded its tree; Refresh never showed new databases | Nothing to be seen, or old names |
| MongoDB listed no databases and showed one that does not exist; databases and collections in the tree did not open | Not usable from the tree |
| A dialog for files that fails said nothing; the export of a documentation replaced files without a question | Hidden failure, lost files |
| Errors of scripts gave advice about functions of DBX that Thoptera does not have | Misleading |

## Evidence

### Linux x86_64, Rust 1.100.1, 2026-12-26

After the merge of v0.6.85 and **not repeated since**. All data was synthetic.

| Check | Result |
|---|---|
| `cargo test -p thoptera-desktop --lib` | 53 passed |
| `--test integration -- --include-ignored`: SQLite, PostgreSQL 16, Redis, MariaDB, and PostgreSQL through SSH and with TLS | 8 passed |
| `cargo test -p dbx-driver-tibero` | 9 passed |
| `cargo test -p dbx-sql-core -p dbx-sql-dialect -p dbx-sql-schema` | Passed |
| `RUST_MIN_STACK=33554432 cargo test -p dbx-core --lib query::` | 513 passed, **17 failed**, 4 ignored. All 17 are `query::pl_debug` tests, the number that also fails on untouched `v0.6.81` on this host. They pass on macOS |
| `cargo test -p dbx-core --lib scheduled_backup` | 24 passed, 5 ignored |
| Type check with `tibero-native`, without the vendor library | Compiled. Not linked |
| `cargo check -p dbx-cli -p dbx-mcp -p dbx-web` | Compiled |
| Architecture, connection types, fmt, clippy `-D warnings --no-deps` | 29 passed, current, clean, clean |
| Visual audit | **Skipped** on Linux |

Live in the app window (Xvfb, software rendering, PostgreSQL 16): icons in light and dark, connection type chooser, form and test, password prompt with a wrong and the right password, table picker, CSV import with mapping and DDL preview, paging footer, warning for a missing key, adding and dropping an index, creating an account, failing batch, creating a schedule, SSH tunnel with the question about an unknown server key. With the app closed, the worker process alone ran an overdue backup. The login job itself was not registered: this host has no systemd user session, which the app reported.

### macOS (Apple M4 Max), 2026-12-26

Synthetic data and profile.

| Check | Result |
|---|---|
| Debug build and start of the app | Compiled, started |
| `cargo test -p thoptera-desktop --lib` | 71 passed |
| `--test integration -- --include-ignored` | 10 passed |
| `cargo test -p dbx-core --lib` | 4,880 passed, 26 ignored, including `query::pl_debug` |
| `--test visual` | 80 captures, no findings that count as defects. One allowance, explained in the test. Fluent icons are blank in the captures, because the harness loads only its own assets |
| `cargo test -p dbx-driver-tibero` · `-p dbx-types` | 10 passed · 243 passed, before the last changes, which do not touch these crates |
| Architecture test · clippy `-D warnings --no-deps` · fmt | 29 passed · clean · clean |
| `cargo check -p dbx-cli -p dbx-mcp -p dbx-web` | Compiled |
| `sync-connection-types.mjs --check` | **Not run**: the `yaml` package is not installed |
| Release build with the release workflow's settings (thin LTO) | Compiled, program 114 MB. It needs about 5 GiB of free space: 4.2 GiB of output and room to link. No clean duration was measured, because the disk guard interrupted the first run |
| `package-thoptera-macos.sh --skip-build --dmg` | `dist/thoptera-0.1.0-macos-arm64.dmg`, 47 MB, app 112 MB. Ad-hoc signature valid, disk image valid, licences included, no library outside the system. The app was started from the package with the synthetic profile: 95 MB resident when idle |

The integration tests cover PostgreSQL 18, MariaDB 10.11, Redis 8.6 and SQLite. PostgreSQL also runs behind SSH, an HTTP proxy, and both with TLS. A certificate from another authority or for another host is refused on PostgreSQL, MariaDB and Redis. A MariaDB dump with a view, a trigger, a foreign key and awkward values is restored under another name.

Live in the window: connection chooser and direct engine forms, SSL and Proxy tabs, refusal of an empty proxy host, saving and connecting, object list, transfer tab, execution plan tree, backup schedules with their deletion, provider marks on dark.

Linux package `dist/thoptera-linux-x86_64.tar.gz`: 35 MB, program 99 MB. The unpacked program was started three times on the test profile, 195 to 197 MB resident with software rendering.

### After the publication, 2026-12-26

| Check | Result |
|---|---|
| CI on `fa12a9fe6`: format, clippy, tests on Linux x64, macOS arm64 and Windows x64 | **Passed on all three systems.** Linux also ran 4,876 tests of `dbx-core`, MySQL 8.4 and MongoDB with TLS in containers |
| Packages of `fe06e9026`, built without a release | Built for macOS arm64 and x86_64 and Linux x86_64 and arm64. Windows failed on OpenSSL, corrected afterwards. None of them was downloaded or started |
| Packages of `fa12a9fe6`, built without a release | Built again for Linux x86_64 and arm64 and macOS arm64. On Windows the program was compiled and linked, then the script that collects the licences read UTF-8 as the Windows code page and failed. Corrected; CI now runs that script on all three systems |
| CI on `1eafc3dd5` and `6b0d2ec1f` | Passed on all three systems |
| CI on `afa9429bf`: the above, and documents in a MongoDB 8.0 container | Passed on all three systems. 3 container tests ran on Linux |
| `cargo test -p thoptera-desktop --lib`, macOS | 77 passed. The query builder and dragging out of the tree are driven with mouse and keyboard events in a headless window |
| `--test visual`, macOS | 88 captures, no findings that count as defects |
| `--test integration`, macOS, before the last changes of the interface | 10 passed, 2 need Docker |

### Tibero, live verified on 2026-12-26

`native_tibero_read_only` against the owner's development database from a local `linux/amd64` container on the Mac (OrbStack), with `tibero-rs` 0.4.0. Synthetic `DUAL` queries and dictionary reads only.

| Way | Result |
|---|---|
| Client in the process | 80 of 80 checks passed |
| From macOS over OpenSSH, with a key: `ssh` starts the driver, which runs with the client in a container | 84 of 84, and the DSN file test. The killed process was `ssh`. The SSH server was a private `sshd` on the same Mac |
| Through `thoptera-tibero-driver` as a separate process in the same container | 84 of 84: the same 80, and a driver that is killed: its transaction reports an unknown outcome and the next query starts a new one |

The checks cover repeated column names, 256 and 600 columns, metadata of results, CLOB over 64 KB and over 1 MB, multi-byte CLOB, exact BLOB bytes, empty and `NULL` large values, a read-only transaction, and recovery through a local proxy that cuts the connection. SDK 0.3.0 had passed the first 73 of them.

With SDK 0.4.0 and the external driver, on macOS:

| Check | Result |
|---|---|
| `cargo test -p dbx-driver-tibero` | 15 passed, 3 ignored (they need a client or a server). One starts the driver program |
| Clippy `-D warnings --no-deps`, app and driver, all targets | Clean, so the app is compiled as a type check |
| Architecture test | 29 passed |
| App tests, with the check constraints below | 71 unit and 10 integration tests passed |
| `cargo test -p dbx-sql-schema --lib` | 982 passed, 3 ignored |
| `cargo check -p dbx-cli -p dbx-mcp -p dbx-web` | Compiled |

`tibero-sys` and `tibero` 0.4.0 were published on 2026-12-26 and docs.rs built both. A new project with nothing but the published crates builds on macOS without the vendor's client and gets an ordinary error, not a crash, when it connects. Thoptera uses the published crates since then:

| Check, macOS | Result |
|---|---|
| `cargo test -p dbx-driver-tibero` | 15 passed, 3 ignored |
| Clippy `-D warnings --no-deps`, app and driver, all targets | Clean |
| Architecture test | 29 passed |
| Live checks | Not repeated: the source is the same as in the 84 checks above |

Oracle users, roles and privileges were added afterwards, with the statements DBX uses. 79 unit and 10 integration tests passed on macOS. **No Oracle server was used**: the tests check the text of the statements.

The document screen showed the first 100 documents without a sign that there were more. It now pages with a total, and edits and deletes MongoDB documents.

In the window, on a throwaway PostgreSQL: a role was created, granted `SELECT` and added to another role, each confirmed on the server. That showed two defects, corrected: the last buttons of the account toolbar were out of reach at 1440 px, and User and Backup led to a list with one row. The corrections were checked with the visual suite and a headless test, not in the running app: the window was covered, and macOS does not draw a covered window.

| Check, macOS, after these changes | Result |
|---|---|
| `--lib` and `--test integration` | 81 and 10 passed, 3 need Docker. `mariadb_certificates_are_checked` failed once, when `mariadb-install-db` failed while the visual suite ran beside it. The cause was found later: every server used the same temporary folder, and a MariaDB server that starts deletes the files it finds there. Each has its own since `e500005b9` |
| `--test visual` | 104 captures, now with accounts and documents, no findings |
| Clippy `-D warnings --no-deps`, app, all targets | Clean |

### The separate application, macOS, 2026-12-26

The application was built outside its old repository, with DBX only as the pinned Git dependency.

| Check | Result |
|---|---|
| A new clone of the files, `cargo metadata --locked` | 1,254 packages. The only local path is the application itself |
| `cargo test --lib` · `--test integration`, in that clone | 83 passed · 10 passed, 3 need Docker. The clone was new; the compiled dependencies came from the computer's cache, so the public CI is the proof from nothing |
| `--test visual` | 104 captures, no findings, and the pictures of the README from the whole app on an SQLite file |
| Clippy `-D warnings`, all targets · fmt | Clean · clean |
| Licences of the linked crates | 933 packages; 101 name a licence but contain no text |
| Engine, branch `thoptera` of the fork at `a680a3456`: `dbx-core`, `dbx-types`, `dbx-sql-core`, `dbx-sql-dialect`, `dbx-sql-schema`, `dbx-driver-tibero` | 6,906 passed, 26 ignored |
| Architecture test · connection types, in the fork | 29 passed · current |
| DBX's own programs, in the fork | `make cargo-check-fast` (with the Tauri app), and `cargo check -p dbx-cli -p dbx-mcp -p dbx-web`: compiled |
| Live Tibero checks | Not repeated since the driver's program and its environment variables were renamed |
| The whole app in a headless window on PostgreSQL 18.1, operated with mouse and keyboard events (`tests/visual/server.rs`) | Passed. Checks: add, change, a refused change, drop. Rows: edit, a refused edit, discard, set to NULL with the right-click menu, add, delete. Filter by a value and go along a foreign key with the menu. Query builder: two tables, their join, columns, insert, run. What was stored is read with `psql` |
| The same in the real window | Not verified: the window was covered, and macOS does not draw a covered window |

### The public runners, 2026-12-26

| Check | Result |
|---|---|
| CI with empty caches, run 51960776836 | Passed on all three systems in 24 min 15 s |
| CI with caches after an engine change, run 51967249892 | Passed on all three systems in 12 min 24 s |
| CI on `4deb5725c`, run 51971221832 | Format, clippy, Linux and Windows passed, Windows last after 6 min. macOS did not run: GitHub had no arm64 runner |
| CI on `2181c69ce`, run 51973861046 | Passed on all three systems; the slowest job took 4 min 28 s, macOS waited 5 min for a runner |
| Packages, run 51972365122 | Built and started for Windows x64, macOS Intel, Linux x64 and Linux ARM64. macOS ARM64 was not built: GitHub had no runner. It started in run 51967268216 |
| Triggers on `4a6af1398` of the engine, 2026-12-27 | Automatically tested on PostgreSQL 18 and MariaDB 10.11: definer, SQL mode, order, firing state and comment kept; refused, late-refused and stale changes leave the old trigger. In the headless whole app on PostgreSQL: added, refused, dropped. Engine: 42 planner tests and 3 driver tests passed. App: 84 unit tests passed, 112 captures without findings |
| CI and packages before the last three functions, 2026-12-27 | CI 51988055917 on `2cffd5817`: passed on all three systems. Packages 51981786208 on `7a49a125f`: all five built and started; the macOS ARM64 image was checked for checksum, attestation, signature and icon. Not the release candidate |
| Column privileges, MongoDB aggregation and indexes, query builder over schemas with subqueries and unions, 2026-12-27 | No engine change: DBX has every MongoDB call. On the owner's Mac: 92 unit tests; the PostgreSQL 18 and MariaDB 10.11 tests, which grant, read back, use and revoke column privileges and run the combined queries; a union and a column privilege in the headless whole app. MongoDB 8.0 and MySQL 8.4 run in the CI only and passed on Linux in run 51994759761 |
| CI on the release commit `8996c805a`, run 51996472613, 2026-12-27 | Passed on all three systems, after macOS had waited for a runner; the slowest job took 5 min 22 s |
| Release candidate, run 52001228319 on `8996c805a` | Five packages built, each started on another runner, start pictures looked at. The Intel macOS package was built in a second attempt: the first found no runner. 8 checksums and the attestations of 9 files match the commit, the run and the workflow. macOS ARM64 image: signature valid (ad hoc), icon identical to `app-icon/thoptera.icns` |
| [0.1.0](https://github.com/coimstark/thoptera/releases/tag/v0.1.0), published 2026-12-27 | Tag `v0.1.0` is `8996c805a`. The files are those of run 52001228319; GitHub's digests of all 10 equal the verified ones. All 10 links answer without a login, with the right sizes. The Windows installer was not downloaded in full from its public link: a virus scanner in the test network holds back its last kilobyte. What arrived was identical. The second build that the tag had started was cancelled and used for nothing |
| Promotion of a candidate by a tag | Implemented. Its lookup and verification steps were run by hand against run 52001228319 and refuse a wrong commit. Its first use on GitHub was 0.1.1, below |
| Website, run 52033779447 | Built and deployed; no other workflow started. On the live page: no accessibility findings (axe, light and dark, 1440 and 390 pixels), no sideways scrolling at 320, no console errors, usable without JavaScript, first load 214 KB |

### Offered to DBX

Four pull requests against `t8y2/dbx@c6ff16de0`, opened on 2026-12-26. The review bot's points are answered in each. DBX's own CI waits until a maintainer allows it for a new contributor, so it **has not run**. No maintainer has reviewed them yet.

| Pull request | Tests of the change | After the review |
|---|---|---|
| [View export without the database name](https://github.com/t8y2/dbx/pull/17975) | 252 passed. The defect was reproduced on MariaDB 10.11.6 | Names in double quotes (`ANSI_QUOTES`) as well |
| [Tunnels without IPv6](https://github.com/t8y2/dbx/pull/17976) | 28 and 116 passed, all again with IPv6 refused by a sandbox | The port must be free on every IPv4 address |
| [Column types of SQLite results](https://github.com/t8y2/dbx/pull/17977) | 64 passed, 1 ignored | Declared types only. Types guessed from values could have stopped a paged export |
| [Error text in PostgreSQL transactions](https://github.com/t8y2/dbx/pull/17978) | 105 passed, and 2 live on PostgreSQL 18.1 | `BEGIN`, `COMMIT` and `ROLLBACK` of manual transactions as well |

`make check` and `make cargo-check-fast` passed on the first commit of each; they were not repeated after the review. The trigger service (`4a6af1398`) is in our branch only: DBX has no screen that calls it. Our branch `thoptera` has the reviewed versions since `6eb5280c5`; there 118 and 507 tests of `dbx-driver-support` and `dbx-drivers` passed, 3 ignored.

`scheduled_backup::…draining_transfers_leadership…`, a test of DBX, failed once and passed when repeated.

Kept in our branch: column mapping in transfers (another contributor has claimed the request), check constraints (DBX has no screen for them), the Tibero driver (needs the maintainer's agreement first), and the public parser for SQL Server parameters.

### Built-in Tibero client and saved secrets, 2026-12-27

- `tibero` 0.5.0 is on crates.io, built from `8a65ba5` of `tibero-rs`. `tibero-sys` did not change and stays at 0.4.0. Reads live verified without the vendor's library on macOS ARM64 and Linux x86_64. The same checks gave the same results with the vendor's library on Linux x86_64. The SDK's CI passed on Linux (both architectures), Windows and macOS, without a real server.
- Engine `86ffd5e8d`: 497 storage tests of `dbx-core` passed, 1 ignored; all 4879 library tests passed before the last change to the master password. `dbx-driver-tibero`: 13 unit tests and the driver process test; 80 live checks on macOS ARM64 with ordinary connection parameters only, among them cut connections, cancelling and a result of 1.1 million rows. `dbx-cli`, `dbx-mcp`, `dbx-web` and the desktop app of DBX compile.
- Application: 97 unit tests, 7 integration tests and the window tests passed on macOS ARM64. `tibero_from_a_saved_connection` passed live: save, restart, connect with the saved password, query, no network, reconnect by itself.
- Found on the way: edits staged while a commit was still under way were dropped when it returned. The grid now waits for the answer.

### 0.1.1, 2026-12-27

| Check | Result |
|---|---|
| CI on `5b30d8e04`, run 52077758310 | Passed on all three systems |
| Candidate, run 52077758180 | Five packages built and started; the start pictures were looked at. Checksums and attestations match the commit. A first candidate, run 52070117482, was discarded because of the lost connection settings |
| Packaged macOS ARM64 program, new profile, own keychain, PostgreSQL 18 | Live verified: starts without a question; a connection from a URI is saved encrypted and connects; restarts without a question; turning "Save password" off in the properties removes the stored password; after the next restart the app asks for it |
| The same program on a profile of 0.1.0 | Live verified: starts without a question and lists the connection; on first use Thoptera explains the keychain; declining is reported and leaves the stored data identical. The dialog of macOS itself was not answered |
| The same program with the owner's Tibero server | Live verified, reading only, with a saved password and no library outside macOS: object list; a synthetic query with a 29-digit number, a date and `NULL`; a clear error without a network; reconnected by itself afterwards |
| [0.1.1](https://github.com/coimstark/thoptera/releases/tag/v0.1.1) | Published by the promotion job, run 52100224950, in 56 s and without compiling. The digests of all 10 files equal those that were tested. 0.1.0 is unchanged |

### 0.1.2, 2026-12-27

| Check | Result |
|---|---|
| Engine `879239381` | Automatically tested: 93 tests of saved secrets, 509 storage tests, 1 ignored. `dbx-cli`, `dbx-mcp`, `dbx-web` and the desktop app of DBX compile |
| Application, macOS ARM64 | 102 unit tests and 7 integration tests passed, 8 ignored; 136 window captures without a failure |
| CI on `4d07da4e9`, run 52110746733 | Passed on all three systems, among them the move out of the Keychain, the Credential Manager and the Secret Service, each on its own system |
| Candidate, run 52110746698 | Five packages built and started; the start pictures were looked at. Checksums and attestations match the commit. The Apple silicon job found no free runner at first and was repeated in the same run |
| Profiles of the published 0.1.0 and 0.1.1 packages, macOS ARM64 | Live verified with invented data and a keychain of the test: starts without a question; the explanation appears at the first use; declining changes nothing; the retry moves the passwords and connects. After the old keychain item was deleted, the original password is still shown |
| A new profile made by a local ARM64 build, then used by the candidate packages for Intel (under Rosetta) and Apple silicon | Live verified: different programs and different ad-hoc signatures, no question, no keychain item, the original password is shown and connects to PostgreSQL 18 |
| The app deleted, installed again in another folder, same profile | Live verified: the same result |
| A profile with a master password from 0.1.1, moved, then opened by the Intel candidate | Partially verified in the app: starts without a question and asks only for the master password, at first use. Unlocking with the right password and refusing a wrong one are automatically tested |
| Showing and removing a password, turning "Save Password" off | Live verified. Copying is automatically tested only, because it would overwrite the owner's clipboard |
| [0.1.2](https://github.com/coimstark/thoptera/releases/tag/v0.1.2) | Published by the promotion job, run 52150086864, in 76 s and without compiling. The digests of all 10 files equal those that were tested. 0.1.0 and 0.1.1 are unchanged |

### 0.1.3, 2026-12-28

Tibero: database and schemas. All live checks were read-only, on the authorized instance.

| Check | Result |
|---|---|
| The cause | Live verified: the server refuses the name of a schema as `DB_NAME`, with the reported error |
| Engine `e28039b48`, built-in client | Live verified: the configured database is the only one listed; queries, streams and transactions run in three other schemas; 16 statements at the same time keep their schemas; a lost connection is replaced; definitions of 12 kinds of objects; triggers with their text. 14 unit tests passed. The filtered tests of `dbx-core` passed at `80c69c7d6` |
| Application, `tibero_from_a_saved_connection` | Live verified: 8 of 8 tables in 4 schemas with columns and a page; queries, manual transactions, query builder, comparison of a schema with itself; reconnection after a cut |
| CI on `36734cf7a`, run 52157120057 | Passed on all three systems |
| Candidate, run 52157120330 | Five packages built and started. The disk image for Intel failed once without a message while it was written, most likely in `hdiutil`, and was repeated in the same run |
| The Apple silicon package on a separate profile | Live verified: connects with the saved password and without a question; shows the configured database with its schemas; opens two schemas, a table with its structure, indexes and definition; runs a query; reconnects after a cut; loads a restored table tab after a restart |
| [0.1.3](https://github.com/coimstark/thoptera/releases/tag/v0.1.3) | Published by the promotion job, run 52239664266, in 67 s and without compiling. The digests of all 10 files equal those that were tested |

### 0.1.4, 2026-12-28

Writing to Tibero, on the authorized instance: only objects the tests created, with synthetic data.

| Check | Result |
|---|---|
| SDK `tibero` 0.5.1, its writing test | Live verified: 54 of 54 checks, among them locks, a deadlock and connections cut inside transactions. Published on crates.io |
| Application, `tibero::tibero_writes` | Live verified on macOS ARM64: 13 of 13 checks, 89 s. Grid with and without a key, transactions with a savepoint and a refused statement, editor, read-only connection, designer, objects, CSV, SQL file, transfers there and back with PostgreSQL and MariaDB, statements in other schemas, a connection lost before a commit and while a statement waited for a lock |
| In the running app, `tibero::tibero_in_the_window` | Live verified on macOS ARM64, in the separate test app built from the commit of the release: connected with the saved password, changed a value and deleted a row in the grid, applied both, and ran an `INSERT` in the editor. A separate connection read back exactly these rows. The table was removed, 0 left |
| Cleaning up | Live verified: 24 names created, 0 left, and no new object in the catalog. After a run was killed on purpose, a new run was refused, and `tibero_cleans_up_an_interrupted_run` removed the 2 objects of its inventory |

Website and mirror:

| Check | Result |
|---|---|
| <https://thoptera.coim.uk> | Live verified: the pages on a wide and a narrow window, no console errors, HTTP leads to HTTPS, Cloudflare accepts the certificate of the server. One new Dokploy application and one volume; every other service there kept its state |
| Mirror of 0.1.3 | Live verified: 10 of 10 files in place, a full download equal to the release byte for byte, a download continued from 1 MB equal too |
| Windows installers and Zscaler | The owner reported an "ML Block" for an earlier installer. On 2026-12-28 the installers of 0.1.1 and 0.1.2 were answered with a page that they are still being checked; those of 0.1.0 and 0.1.3 arrived with the right checksums. Only 0.1.3 is mirrored. The older releases are unchanged on GitHub |

Release:

| Check | Result |
|---|---|
| CI 52280808236 and candidate 52280807790, on `d32e53b46` | Both passed, after the macOS jobs that got no runner were started again. No package was built twice |
| [0.1.4](https://github.com/coimstark/thoptera/releases/tag/v0.1.4), published 2026-12-28 | Tag `v0.1.4` is `d32e53b46`. GitHub's digests of all 10 files equal the candidate, `SHA256SUMS` and the attestations agree, and the files of 0.1.0 to 0.1.3 are unchanged |
| The packages | Every one started on a runner that did not build it. The Apple silicon program was also started on macOS 27 with an empty profile. It was not connected to a database |
| Installer of 0.1.4 and Zscaler | For about 25 minutes after publication it was held back as "being analyzed", with downloads cut off near their end. Then it arrived complete, with the right checksum, and only after that was it put on the mirror. The installers of 0.1.1 and 0.1.2 were still cut off |

Workflows, for the builds after 0.1.4: reuse of dependencies between candidates, smaller CI caches, a separate chain for each platform, automatic restart of jobs without a runner. Implemented; syntax checked with actionlint, the queries tried against past runs. What a candidate gains is not measured yet: [`packaging.md`](packaging.md).

### 0.1.5, 2026-12-28 to 30

Completion in the editor was rewritten: it replaces the word under the cursor, knows schemas, tables, views, columns, aliases and functions with their place in the statement, and loads names in the background. No release candidate was built.

| Check | Result |
|---|---|
| Behaviour scenarios, `tests/behavior` | Automatically tested on macOS ARM64, simulated input, real SQLite, PostgreSQL and Redis: 78 of 78 in 38 s. 17 of them are about completion, and one reproduces the owner's `selSELECT frFROM` |
| Unit tests and `tests/integration.rs` | Automatically tested on macOS ARM64: 116 of 116, and 10 of 10. The test of the system's credential store runs in the CI only |
| Pictures, `tests/visual` | 136 of 136 on macOS |
| The 0.1.4 package for Linux arm64, operated natively in a container | The journey fails there, as it has to: the accepted suggestion does not replace the typed letters |
| Completion for Tibero | Automatically tested in unit tests only: keywords, functions, `DUAL`, upper-case names. Not tried on a server |

Decisions:

- Native journeys use [xa11y](https://github.com/xa11y/xa11y) 0.17.1. It reads the accessibility tree that Thoptera publishes, finds controls by role and name, and sends real input on Linux, Windows and macOS. `lindoelio/computer-use` was not chosen: it is made for agents and pictures of the screen, and much of it exists only for macOS.
- On macOS no native journey runs (blocked): a person has to allow it for each computer.
- nextest runs the behaviour scenarios only. For the unit tests it was not faster (5.2 s against 5.0 s).

Later, 2026-12-29:

| Check | Result |
|---|---|
| Behaviour scenarios | Automatically tested on macOS ARM64: 107 of 107 in 36 s, on SQLite, PostgreSQL, MariaDB and Redis. Among them five working days and four sessions of 100 steps in an unplanned order that are compared with a model |
| The same with MySQL 8.4 and MongoDB 8.0 in containers | 5 of 5 in 20 s, on macOS with the engine before `f1e30b7d9`. With the present one: the CI below |
| `--profile long` | 4 of 4. Measured values in [`performance.md`](performance.md) |
| Unit tests; pictures | 118 of 118; 136 of 136 |
| Transfer, in the fork | 683 of 683. The whole `dbx-core`: 4,896 passed; one test of the backup queue failed once (known, see above) and passes alone |
| CI 52356679461 on `ba46dea05` | Failed on Linux and Windows, where the new days and sessions ran for the first time. One defect: Ctrl+Shift+Z did not redo there, only Ctrl+Y. Corrected. The rest were tests: the title is drawn by the system there, a backup was picked before it was complete, and a PostgreSQL scenario was in the profile for files. The containers and the native journeys were skipped, and macOS got no runner |
| CI 52360611910 on `747793547` | Passed on all three systems. Behaviour scenarios: Linux 107 of 107 in 147 s, macOS and Windows 52 of 52 each, the part that needs only files. MySQL 8.4 and MongoDB 8.0 in containers, with the engine `f1e30b7d9`: 5 scenarios and 3 integration tests. Native journeys: 4 of 4 on Linux and on Windows. Unit tests 118 on each, integration 10 on Linux |
| Completion for Tibero | Live verified, read-only: the schemas and the tables of the login are suggested, in 4.3 s with connecting |
| Tree, Objects list and grid with the keyboard; notices beside Commit and Discard | Automatically tested |

Later, 2026-12-30. The work was taken up again from the repositories, the pull requests and the CI: `96f4bf56a` was the last commit, everything was pushed, nothing was published after 0.1.4.

A prospective user asked for more completion "so that SQL beginners like me can use it". The rewritten completion was in no release then, so most likely they saw 0.1.4 with its doubled letters; nobody asked them. What was really missing: explanations, key marks, joins from foreign keys, templates, parameters. All of it is implemented, in the ordinary editor and without a separate mode.

| Check | Result |
|---|---|
| Completion | Automatically tested: 27 scenarios and the unit tests. The regressions `selSELECT frFROM` and alias to `BY` stay |
| DBX `main` of 2026-12-30 (`a5bc68c07`, 279 commits), merged into the fork as `599b8d68b` | `dbx-core` 5,205 of 5,205; the smaller crates passed; `dbx-cli`, `dbx-mcp`, `dbx-web` and the desktop app compile. What each of our commits was worth: [`upstream-sync.md`](upstream-sync.md) |
| Thoptera on that engine | Automatically tested on macOS ARM64: unit 129 of 129, integration 7 passed and 11 ignored, behaviour 117 of 117 with PostgreSQL, MariaDB, Redis and SQLite, 136 pictures without a difference |
| Foreign keys of a schema at once | PostgreSQL automatically tested. Tibero live verified in the driver, read-only: 132 tables in 1.7 s, the same as table by table; 120 of 120 checks of the driver. Table by table 153 tables took 48.8 s. A first version with one large join did not finish on the server, which only the live check showed |
| Tibero in the application | Live verified, read-only, with the engine before the merge: names in 0.01 to 0.8 s, the template for a page of rows runs. `tibero_writes` was **not** repeated with the merged engine: the disk had no room for its build. In the afternoon the server closed every connection for some hours, also those of the SDK alone |
| Views of MySQL, restored into another database after the source was dropped | Live verified on MySQL 8.4.13 and MariaDB 10.11.6: five views give the same rows |
| PostgreSQL to MariaDB with bytes, decimals, microseconds and defaults | Live verified. DBX's own `main` refuses the same table |
| *Close Connection* | Defect: it only folded the tree, and no caller of `disconnect_connection` existed. Corrected, with *Reconnect* as in t8y2/dbx#17855; `connections::one_is_closed_and_opened_again` counts the sessions on the server |

Offered to DBX: [17976](https://github.com/t8y2/dbx/pull/17976), [17977](https://github.com/t8y2/dbx/pull/17977) and [17978](https://github.com/t8y2/dbx/pull/17978) are merged. The review of [17975](https://github.com/t8y2/dbx/pull/17975) found three real cases; answered on 2026-12-30 with a correction, and waiting. New: [18361](https://github.com/t8y2/dbx/pull/18361), PostgreSQL's bytes, digits and defaults in MySQL; 761 tests of transfers passed there.

Later on 2026-12-30, after the owner's yes to a corrected copy of gpui-component and before a release:

| Check | Result |
|---|---|
| The memory of the list of suggestions | Corrected. No PRISM release accepts a corrected gpui-kit (0.5.0 still requires 0.13.0), and the correction upstream is on version 1.0.0, so `vendor/gpui-component` holds the published 0.13.0 with the three files of [pull request 4877](https://github.com/longbridge/gpui-kit/pull/4877). It goes when PRISM accepts gpui-kit 1.1.0 or newer. Automatically tested: 160 closed tabs leave the memory where it was, and in a build that counts handles nothing of a tab or a list stays. Values in [`performance.md`](performance.md) |
| `tibero::tibero_writes` with the merged engine, built in the CI and run here | Live verified on macOS ARM64: 13 of 13; 24 names created, 0 left, no new object in the catalog |
| Suggestions for each kind of server | `tests/support/suggestions.rs` accepts suggestions with the catalog of a real server, runs each statement and every template there, and asks for every function we suggest. Automatically tested on SQLite, PostgreSQL and MariaDB; MySQL 8.4 in the CI's container. It found 12 functions of MySQL that MariaDB does not have, and `EXTRACT`, `GREATEST` and `LEAST` for SQLite; they are no longer suggested there. On Tibero every statement and template ran, and five functions were unknown: `APPROX_COUNT_DISTINCT`, `CEILING`, `NTH_VALUE`, `STANDARD_HASH` and `WIDTH_BUCKET`, not suggested there any more |
| Compared with DBeaver, DataGrip and DBX | [`navicat-lessons.md`](navicat-lessons.md). Taken over: scopes of subqueries and `WITH`, columns instead of `*`, everything not aggregated for `GROUP BY`, the columns of an `INSERT` |
| Two corrections of DBX that concerned us too | Typing in the editor opened a connection that the user had closed. In SQLite a row whose key is text and one whose key is the same bytes were taken for each other. Both corrected and automatically tested |
| The review of 18361 | A robot found three cases, all real, and the same code was in our engine: bytes of PostgreSQL arrived in Kingbase as text; Doris, StarRocks, GoldenDB and SUNDB lost their defaults; a constant default of `timestamp(3)` was left out. Corrected in the pull request (`38d9e3cb9`: 761 tests of transfers, and PostgreSQL to MariaDB live verified) and with the same commit in our engine, `ba037be8f` |

Release:

| Check | Result |
|---|---|
| CI 52768600627 on `f2231d7ec` | Passed on all three systems, macOS in the second attempt: the first got no runner |
| Long runs 52768592438 on the same commit | Passed: the memory of long sessions, and the build that counts what is still held |
| `tibero::tibero_writes` on the same commit, built in the CI and run here | Live verified on macOS ARM64: 14 of 14, now with the suggestions; 26 names created, 0 left, no new object in the catalog |
| Candidate 52768600052 on the same commit | Passed in the sixth attempt; only macOS jobs without a runner were started again. All five packages started on a runner that did not build them, and their pictures were looked at. The native journeys passed 4 of 4 on Windows, Linux x64 and Linux ARM64 |
| [0.1.5](https://github.com/coimstark/thoptera/releases/tag/v0.1.5), published 2026-12-30 | Tag `v0.1.5` is `f2231d7ec`. Promoted by run 52804435550 without compiling. GitHub's digests of all 10 files equal the candidate. Downloaded again, all 10 agree with them and with `SHA256SUMS`, and the attestations hold |
| Installer of 0.1.5 and Zscaler | Cut off near its end for about 14 minutes after publication, then complete with the right checksum. Only after that was it approved for the mirror |
| Mirror of 0.1.5 | Live verified: 10 of 10 files in place about 5 minutes after the push, every link of the README answers, and the Apple silicon image and the Windows installer downloaded whole have the checksums of the release |

- On the Windows runner, whose screen is 1024 by 768, the window is taller than the screen: its title bar and status bar are cut. Seen in the start picture, not corrected.

- **Decided:** while the server does not tell all keys at once, they are read only for schemas of up to 40 tables.
- **Disk:** a build of the engine's tests needs 4 to 5 GB. Two builds at a time left 237 MB on the owner's Mac on 2026-12-30; one build failed, no container was harmed. Build one thing at a time there.

- `timestamptz` of PostgreSQL becomes `DATETIME` in MySQL and MariaDB with the clock time of the session. The zone is lost: the target has no type for it.
- What runs for whom, on which engine, stands under "Working days" and "Engines" in [`feature-parity.md`](feature-parity.md).

Workflows: CI 52296804875 on `0cf5a48c9` passed, macOS after three attempts without a runner. Times and cache sizes are in [`packaging.md`](packaging.md).

## Not verified

- **Behaviour:** what no scenario covers is listed for each feature in [`feature-parity.md`](feature-parity.md). The largest gaps: choosing in the dialogs of the system for files, SQL Server, Oracle and the other engines without a server, native journeys on macOS, and an answer of a live AI provider.
- **Tibero:** TLS against a real server; databases that are not UTF-8; Tibero 6; transfers with Oracle; the client from Windows and from Intel Macs; writing from Linux.
- **macOS, tested but never operated in the running app:** column moves, locks, schema fields in the structure comparison, restore of a server backup, cancelling a backup. In the window, also copy and paste in the grid and picking a tab from the list.
- **Saved secrets:** typing into the master password and password questions of the running app, because the automation refuses password fields; both are automatically tested. The Copy button. Allowing access in the dialog of macOS, which appears once for a profile of 0.1.0 or 0.1.1. Updating the running app on Windows and Linux; the storage itself is tested there.
- **Linux and Windows:** compiled and automatically tested on the public runners. The app was not operated there since the changes made on macOS, and never on Windows.
- **Dragging** tables and columns, tested in a headless window only, and editing MongoDB documents, tested in the engine only: neither was done in the whole app.
- TLS and roles on SQL Server, and accounts on Oracle (implemented, no server), SSH agent and HTTP tunnels. AI providers, marketplace plugins, document stores other than MongoDB, vector, KV and messaging services.
- Administration and lock statements for SQL Server, Oracle, Tibero and DuckDB.
- The login job on macOS (launchd), Linux (systemd) and Windows (Task Scheduler).

## Blockers

| Blocker | Needed from the owner |
|---|---|
| SQL Server in the CI: TLS, accounts, locks | Consent to Microsoft's licence terms for its container image (`ACCEPT_EULA=Y`) |

## State of 0.1.5

What is open, sorted on 2026-12-30.

| Class | Items |
|---|---|
| Defects that block a release | None known |
| Required, not finished | None since 2026-12-27. Decided limits: column privileges on SQL Server have no screen; subqueries of the builder do not refer to the row outside |
| Implemented, not verified enough | The list under "Not verified" |
| Blocked from outside | SQL Server and Oracle against a server (licence terms) |
| Later, not required | The DBX commands without a screen, listed at the end of [`feature-parity.md`](feature-parity.md); automatic updates; a paid signature |

## Next work

1. Watch the first reports about 0.1.5, and the reuse of dependencies between candidates.
2. Remove `vendor/gpui-component` when PRISM accepts gpui-kit 1.1.0 or newer.
3. Tibero from Windows.
4. Operate in the window what is listed above as tested without it.
5. Fit the first window to a small screen, as on the Windows runner.
6. TLS, roles, accounts and locks against a SQL Server; Oracle accounts and roles.
