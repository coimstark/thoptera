The first version of Thoptera, a native database manager for macOS, Linux and Windows. It is built on the engine of [DBX](https://github.com/t8y2/dbx) 0.6.85.

## What it does

- Page, sort, filter and edit tables. Edits wait until you commit them together. Foreign keys lead to their row.
- Write queries with completion, plans, manual transactions and cancelling on the server, or build them by dragging tables.
- Change columns, indexes, foreign keys, checks and triggers, with the statements shown first. Compare schemas and data. Draw diagrams.
- Copy tables between databases with column mapping. Import CSV, JSON and XLSX. Back up and restore, also on a schedule.
- Manage users, privileges and sessions. Connect through SSH, TLS and proxies.

## Packages

| System | File |
|---|---|
| macOS 14 or newer | `…-macos-arm64.dmg` for Apple silicon, `…-macos-x86_64.dmg` for Intel |
| Debian 12, Ubuntu 22.04 or newer | `…_amd64.deb`, `…_arm64.deb` |
| Other Linux with glibc 2.35 | `…-linux-x86_64.tar.gz`, `…-linux-aarch64.tar.gz` |
| Windows 10 or newer, x64 | `…-setup.exe`, or `….zip` to run without installing |

**No package is signed with a paid certificate.** macOS refuses the first start until you allow it in System Settings, and Windows may show SmartScreen. [How to verify a download, and what to do then](https://github.com/coimstark/thoptera/blob/main/docs/public/INSTALL.md).

## Know before you use it

- It is a 0.x version. Keep backups, and read the SQL before you save.
- It was used by hand on macOS. On Windows and Linux its tests pass and the packages start, but nobody has worked with it there yet.
- PostgreSQL, MariaDB and SQLite were checked most, then MySQL 8.4, Redis and MongoDB 8. **Tibero was checked for reading only.** SQL Server, Oracle and the other databases in the list come from the engine and were not tried in this app.
- The table designer changes triggers of PostgreSQL, MySQL and MariaDB. An existing trigger of SQL Server or Oracle can only be dropped, enabled and disabled there, untried against a server. Column privileges, MongoDB aggregation and MongoDB index changes have no screen.
- The query builder works on one schema and has no subqueries or unions.
- Scheduled backups while the app is closed use a login job, which was only tested on Linux.
- There is no automatic update.

[Every function, how it was checked and what is missing](https://github.com/coimstark/thoptera/blob/main/docs/feature-parity.md)
