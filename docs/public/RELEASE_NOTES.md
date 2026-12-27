Your databases, one workspace. Thoptera is an open-source database manager for macOS, Windows and Linux, and still a preview. Its engine is [DBX](https://github.com/t8y2/dbx) 0.6.85.

## New in 0.1.2

- **Saved passwords stay available after every update, without a question.** They are encrypted in your profile with a key of its own, and no longer depend on the macOS keychain or on the signature of the app.
- **See, copy and remove a saved password** in the properties of a connection. It is hidden until you press the eye. The same buttons are on SSH, proxy and tunnel secrets.
- **The master password is an extra now, not another place.** It is off by default. Set, change or remove it in Preferences, Safety & MCP, and every saved password stays. "Lock Now" asks for it again.
- Fixed: a connection stored as a MongoDB URL showed its password in the form, and kept the old server and password after you changed them.
- Fixed: with "Save password" off, a password among the URL parameters was still stored.

**Updating from 0.1.0 or 0.1.1:** install it over the old version. When you first use a saved password, macOS asks one last time for access to the keychain, or Thoptera asks for the master password you set. This moves your passwords once. If you refuse, nothing is lost and you are asked the next time. Older versions cannot read the saved passwords afterwards, so copy your profile folder first if you may want to go back.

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
- PostgreSQL, MariaDB and SQLite were checked most, then MySQL 8.4, Redis and MongoDB 8. **Tibero was checked for reading only.** SQL Server, Oracle and the other databases in the list come from the engine and were not tried in this app.
- The table designer changes triggers of PostgreSQL, MySQL and MariaDB. An existing trigger of SQL Server or Oracle can only be dropped, enabled and disabled there, untried against a server.
- Column privileges are managed on PostgreSQL, MySQL and MariaDB, and on Oracle untried against a server. MySQL and MariaDB have no grant option for a single column, and Oracle takes one back only where nothing else is lost. SQL Server has no screen for them.
- A subquery in the query builder cannot refer to the row of the query around it, and there is no `INTERSECT` or `EXCEPT`. A statement you wrote is not read back into the builder.
- An aggregation shows its first 100 documents and says when there are more.
- Scheduled backups while the app is closed need a login job. Setting that job up was not tried on any system; only the program it starts was, on Linux.
- There is no automatic update.

[Every function, how it was checked and what is missing](https://github.com/coimstark/thoptera/blob/main/docs/feature-parity.md)
