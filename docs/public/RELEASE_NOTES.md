Your databases, one workspace. Thoptera is an open-source database manager for macOS, Windows and Linux, and still a preview. Its engine is [DBX](https://github.com/t8y2/dbx), as of 30 December 2026.

## New in 0.1.5

**Writing SQL is much easier, also for beginners.** The list of suggestions now replaces the letters you typed. Before, accepting one could turn `sel` into `selSELECT`.

- It opens by itself where a name belongs: after `FROM`, `JOIN`, `ON`, `WHERE`, `BY` and `SET`, and as you type anywhere else. Tab accepts, Escape closes, and whoever types everything is not disturbed.
- Beside the list stands what a word or function does, with an example. Columns show their type, their table, whether they are a key, and their comment. Under the editor stand the parameters of the function you are in, or what can follow next.
- After `JOIN`, tables that a foreign key links come first, with the condition written for you. A condition guessed from names says that it is a guess.
- What nobody likes to type is written for you: the columns of a table inside `INSERT INTO table (`, all that `GROUP BY` needs, and with Ctrl+Space the column names in place of a `*`.
- Suggestions know where they are: a query in `FROM` or `WITH` is offered only what it can use, and names are written so that your server accepts them.
- Templates bring whole statements, for the language of your server and with the real columns of a table. Tab goes from field to field. Your own snippets are suggested too.
- One slip, such as `FORM`, is forgiven and corrected with Tab.

All of it works on your computer, without AI.

**Fixed, and worth knowing:**

- *Close Connection* only folded the tree and left the sessions open on the server. It now ends them, and asks first when a transaction is open. *Reconnect* is new; tabs and their text stay.
- Copying PostgreSQL tables to MySQL or MariaDB refused tables with some defaults, stored bytes as text, and lost decimals and fractions of a second.
- A MySQL view restored into a database with another name could read the wrong rows, when it also used a table of the same name from another database or a `WITH` query of that name.
- Changing a MySQL index with a descending column could make the column ascending without a word. It is refused now.
- Memory grew with every list of suggestions that opened, by about 50 KB each time, until you quit.
- On Tibero, Oracle and PostgreSQL some accepted suggestions put quotes around a short name such as `o` in `FROM orders o`, and the server then refused the statement.
- *Stop* ended the statements of every tab, and running twice in a row did the work twice. Closing a tab while a statement runs asks first.
- Opening another connection closed the tree of the first one. New queries could use the wrong database after another one was chosen.
- Redis: a value shown only in part can no longer be saved over the whole one, and saving refuses when another program changed the key.
- MongoDB: databases and collections in the tree did not open.

**Also new:** tree, object list and grid work with the keyboard; several cells can be marked, copied and pasted; Ctrl+Shift+Z redoes on Linux and Windows.

Saved connections, passwords and open tabs stay as they are.

**Updating:** install it over the old version. From 0.1.2 or newer, that is all. From 0.1.3 or older, a Tibero connection that used a driver host has to be edited once: enter host and port of the database.

**From 0.1.0 or 0.1.1**, saved passwords move into your profile, where they are encrypted and no longer depend on the macOS keychain. When you first use a saved password, macOS asks one last time for access to the keychain, or Thoptera asks for the master password you set. This moves your passwords once. If you refuse, nothing is lost and you are asked the next time. Older versions cannot read the saved passwords afterwards, so copy your profile folder first if you may want to go back.

**What the default does not protect against:** the key is in your profile folder, so a program that already runs under your account can read it. Set a master password if you want more. Nobody can recover a forgotten one. [Details](https://github.com/coimstark/thoptera/blob/main/docs/security.md#saved-secrets).

## What it does

- Page, sort, filter and edit tables. Edits wait until you commit them together. Foreign keys lead to their row.
- Write queries with completion, plans, manual transactions and cancelling on the server, or build them by dragging tables, across schemas and with subqueries and unions.
- Change columns, indexes, foreign keys, checks and triggers, with the statements shown first. Compare schemas and data. Draw diagrams.
- Copy tables between databases with column mapping. Import CSV, JSON and XLSX. Back up and restore, also on a schedule.
- Work with MongoDB documents, aggregation pipelines and indexes.
- Manage users, privileges down to single columns, and sessions. Connect through SSH, TLS and proxies.

## Packages

| System | File |
|---|---|
| macOS 14 or newer | `…-macos-arm64.dmg` for Apple silicon, `…-macos-x86_64.dmg` for Intel |
| Debian 12, Ubuntu 22.04 or newer | `…_amd64.deb`, `…_arm64.deb` |
| Other Linux with glibc 2.35 | `…-linux-x86_64.tar.gz`, `…-linux-aarch64.tar.gz` |
| Windows 10 or newer, x64 | `…-setup.exe`, or `….zip` to run without installing |

**No package is signed with a paid certificate.** macOS refuses the first start until you allow it in System Settings, and Windows may show SmartScreen. [How to install it, and what to do then](https://github.com/coimstark/thoptera/blob/main/docs/public/INSTALL.md).

The packages were built by this repository on GitHub. This proves it for the file you downloaded:

```bash
gh attestation verify FILE --repo coimstark/thoptera
```

`SHA256SUMS` holds the checksums, `provenance.sigstore.json` the same proof as a file.

## Know before you use it

- It is a preview, and things will change. Keep backups, and read the SQL before you save.
- It was used by hand on macOS. On Windows and Linux its tests pass and the packages start, but nobody has worked with it there yet.
- PostgreSQL, MariaDB and SQLite were checked most, then MySQL 8.4, Redis and MongoDB 8. Tibero was checked on one Tibero 7 server; [its limits](https://github.com/coimstark/thoptera/blob/main/docs/tibero-integration.md#limits). SQL Server, Oracle and the other databases in the list come from the engine and were not tried in this app.
- The table designer changes triggers of PostgreSQL, MySQL and MariaDB. An existing trigger of SQL Server or Oracle can only be dropped, enabled and disabled there, untried against a server.
- Column privileges are managed on PostgreSQL, MySQL and MariaDB, and on Oracle untried against a server. MySQL and MariaDB have no grant option for a single column, and Oracle takes one back only where nothing else is lost. SQL Server has no screen for them.
- A subquery in the query builder cannot refer to the row of the query around it, and there is no `INTERSECT` or `EXCEPT`. A statement you wrote is not read back into the builder.
- An aggregation shows its first 100 documents and says when there are more.
- Scheduled backups while the app is closed need a login job. Setting that job up was not tried on any system; only the program it starts was, on Linux.
- There is no automatic update.

[Every function, how it was checked and what is missing](https://github.com/coimstark/thoptera/blob/main/docs/feature-parity.md)
