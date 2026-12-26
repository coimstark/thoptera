<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/thoptera-logo-dark.svg">
    <img src="brand/thoptera-logo.svg" width="380" alt="Thoptera">
  </picture>
</p>
<p align="center">A native database manager for macOS, Linux and Windows.<br>
<a href="https://coimstark.github.io/thoptera/">Website</a> · <a href="https://github.com/coimstark/thoptera/discussions">Discussions</a> · <a href="docs/public/INSTALL.md">Install</a> · <a href="docs/architecture.md">Architecture</a></p>
<p align="center">
  <a href="https://github.com/coimstark/thoptera/actions/workflows/thoptera-ci.yml"><img src="https://github.com/coimstark/thoptera/actions/workflows/thoptera-ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-Apache--2.0-blue" alt="Licence: Apache-2.0"></a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/table-dark.png">
  <img src="docs/images/table-light.png" alt="A table of an invented shop, with the fields of one row beside it">
</picture>

Browse and edit tables, write and build queries, design tables, and move data between databases, in one program. It is written in Rust and drawn by the graphics card with [GPUI](https://www.gpui.rs). There is no browser inside.

The engine is **[DBX](https://github.com/t8y2/dbx)**, an open-source database tool. DBX connects to the databases, writes the SQL and moves the data. Thoptera is a separate project that puts a native interface on it.

> [!NOTE]
> Thoptera is a public preview at 0.x. Keep backups, and read the SQL it shows before you save.

## What you can do

- **Tables.** Page, sort and filter; follow a foreign key to its row; edit cells, then look at the changes and commit them together.
- **Queries.** Editor with completion, snippets, plans as a tree, manual transactions, and cancelling on the server. Or build a statement by dragging tables together.
- **Structure.** Change columns, indexes, foreign keys and checks, and see the statements first. Compare two schemas. Draw a schema as a diagram.
- **Moving data.** Copy tables between databases, import CSV, JSON and XLSX, back up and restore, also on a schedule.
- **Servers.** Users and privileges, sessions, locks and settings.
- **Connections.** SSH with host key checks, TLS with certificate checks, HTTP proxies. Passwords are stored encrypted, with the key in the system's keychain.

<table>
  <tr>
    <td width="50%"><picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/images/query-dark.png">
      <img src="docs/images/query-light.png" alt="A query and its result">
    </picture></td>
    <td width="50%"><picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/images/model-dark.png">
      <img src="docs/images/model-light.png" alt="The same shop as a diagram">
    </picture></td>
  </tr>
</table>

<sub>The app on an SQLite file with invented data, drawn by <a href="tests/visual/shop.rs">a test</a>.</sub>

## Databases

| Database | What was checked |
|---|---|
| PostgreSQL, MariaDB, SQLite | Reading, editing, structure, transfer, backup, on real servers |
| MySQL 8.4, Redis, MongoDB 8 | The main functions, on real servers |
| Tibero 7 | Reading only |
| Others in the list | Offered by DBX, not tried in this app |

[`docs/feature-parity.md`](docs/feature-parity.md) says for each function how it was checked and what is missing.

## Systems

| System | Versions | Packages |
|---|---|---|
| macOS | 14 or newer, Apple silicon and Intel | `.dmg` |
| Linux | glibc 2.35 or newer, x86-64 and ARM64, X11 or Wayland, Vulkan | `.deb`, `.tar.gz` |
| Windows | 10 or newer, x64 | installer, `.zip` |

GitHub's runners build the five packages and start each one. The app was used by hand on macOS only. Nothing is signed with a paid certificate, so macOS and Windows ask before the first start: [what they say and why](docs/public/INSTALL.md).

## Build and run

Packages are on the [Releases page](https://github.com/coimstark/thoptera/releases). To build it yourself, you need [Rust](https://rustup.rs) 1.100 or newer.

```bash
git clone --single-branch https://github.com/coimstark/thoptera
cd thoptera
cargo run --release --locked
```

The first build compiles the engine and its drivers, which takes a while. On Debian and Ubuntu, install these first:

```bash
sudo apt install libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libxkbcommon-x11-dev libfontconfig1-dev libwayland-dev libvulkan-dev libssl-dev libdbus-1-dev pkg-config
```

To look around without a server, open an SQLite file:

```bash
cargo run --release --locked -- --open-sqlite FILE
```

[Installing a package and checking where it comes from](docs/public/INSTALL.md) · [Privacy](docs/public/PRIVACY.md) · [Signing](docs/public/CODE_SIGNING.md)

## Tibero

Thoptera reaches [Tibero](https://www.tmaxtibero.com) through [tibero-rs](https://github.com/coimstark/tibero-rs), our Rust client. It uses the client library of the vendor, which you install yourself. The vendor has none for macOS or ARM; there, a small program on a Linux computer does the talking. See [`docs/tibero-integration.md`](docs/tibero-integration.md).

## How it fits together

| Repository | Holds |
|---|---|
| thoptera | The app: windows, editor, grid, packages |
| [t8y2/dbx](https://github.com/t8y2/dbx) | The engine, by its own authors |
| [coimstark/dbx](https://github.com/coimstark/dbx) | A fork with the changes DBX does not have yet. The app uses one fixed commit of it |
| [coimstark/tibero-rs](https://github.com/coimstark/tibero-rs) | The Tibero client, on [crates.io](https://crates.io/crates/tibero) |

[`docs/architecture.md`](docs/architecture.md) goes into the code.

## What is next

- Tibero: writes, once there is a database to test them on.
- SQL Server and Oracle: checks against real servers.
- Column privileges on SQL Server. The definition of an existing SQL Server or Oracle trigger is changed in a query; the table designer only drops, enables and disables it.
- The query builder: subqueries that refer to the row outside, `INTERSECT` and `EXCEPT`.

[`docs/feature-parity.md`](docs/feature-parity.md) has the details. Wishes are welcome in [Discussions](https://github.com/coimstark/thoptera/discussions).

## Contributing

Bug reports and pull requests are welcome: [`CONTRIBUTING.md`](CONTRIBUTING.md). Report security problems [privately](SECURITY.md).

## Licence

[Apache-2.0](LICENSE). [`NOTICE`](NOTICE) names DBX and the others this work builds on. Every package contains the licences of the libraries in it.
