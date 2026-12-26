# Thoptera

A native desktop client for databases, for macOS, Linux and Windows. It is written in Rust with
GPUI and uses the engine of [DBX](https://github.com/t8y2/dbx) for connections, SQL generation and
data handling. It contains no browser and no JavaScript.

Checked against real servers: PostgreSQL, MariaDB, SQLite, Redis and, only reading, Tibero. The engine supports many more
databases, which have not been tried in this app. Thoptera is version 0.x: keep backups, and look at
the SQL it shows before you save.

There is no release yet. CI keeps its test packages for a few days.

- [Install and verify a download](../docs/thoptera/public/INSTALL.md)
- [How packages are signed](../docs/thoptera/public/CODE_SIGNING.md)
- [Privacy](../docs/thoptera/public/PRIVACY.md)

## Build

Rust 1.100 or newer.

```bash
cargo run --locked -p thoptera-desktop
cargo test --locked -p thoptera-desktop --lib
```

On Debian or Ubuntu, first install `libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev
libxkbcommon-x11-dev libfontconfig1-dev libwayland-dev libvulkan-dev libssl-dev libdbus-1-dev
pkg-config`.

## Tibero

Tibero needs the vendor's client library, which is not included. The app loads the one installed on
your computer. The vendor has none for macOS or ARM: run `thoptera-tibero-driver` on a Linux x86-64
computer that has the client, and name that computer as Driver Host in the connection.

```bash
cargo install --locked --path crates/dbx-driver-tibero --bin thoptera-tibero-driver
thoptera-tibero-driver --check
```

## Relation to DBX

Thoptera is an independent project built on DBX, not a part of it. This repository continues DBX's
history: everything before the first Thoptera commit is DBX's own work, and files changed since are
visible with `git diff v0.6.85`.
DBX's web, Tauri, command-line and MCP programs are kept and still build here.

Pull requests are welcome.

## Licence

Apache-2.0, see [LICENSE](../LICENSE) and [NOTICE](../NOTICE). Every package lists the licences of the
libraries it contains in `THIRD-PARTY-LICENSES.txt`.
