# Upstream Baseline & Attribution

## Exact Locked Versions

| Component | Repository / Crate | Exact Version / Tag | Exact Commit / Artifact | License |
|---|---|---|---|---|
| **DBX Engine** | `https://github.com/t8y2/dbx`, through the branch `thoptera` of `https://github.com/coimstark/dbx` | `main` of 2026-12-30, 279 commits after `v0.6.85` | `a5bc68c07`, and our commit named in `Cargo.toml` | Apache-2.0 |
| **PRISM UI** | `https://github.com/luisfarfan/prism-ui` / crates.io `prism-ui` | `0.4.0` (`v0.4.0`) | crates.io `0.4.0` | MIT OR Apache-2.0 |
| **GPUI Kit** | `gpui-kit` / `gpui-component` / `gpui-base` | `0.13.0` (`=0.13.0`) | crates.io `0.13.0` (`gpui-pre` `0.3.16`) | Apache-2.0 |
| **PRISM Visual** | `prism-visual` | `0.4.0` | crates.io `0.4.0` | MIT OR Apache-2.0 |
| **Rust Toolchain** | `rustc` / `cargo` | `1.100.0` (Edition `2024`) | `0ef1bc386` (2026-11-09) | MIT / Apache-2.0 |

Upstream's `src-tauri/Cargo.toml` is always one release behind its tag: `v0.6.85` still says 0.6.84.

No newer stable release existed on 2026-12-30. `main` was taken because it holds corrections of transfers, backups and data types that the assignment asked for.

## Upstream History, Licensing & Attribution

- Until 2026-12-26 this repository held the whole of DBX. `main` now starts with Thoptera's first commit and contains only Thoptera's files. The commits made before the separation were repeated for those files, with their authors, dates and messages; `Original-commit:` in each names the commit it came from.
- The original commits, with DBX's sources and history, are on the branch `archive/before-dbx-split`. DBX's history is also in its own repository and in our fork.
- `05edb2944`, a correction of the engine, has no counterpart here. It is in the archive and in the fork.
- Upstream `LICENSE` (Apache-2.0) and `NOTICE` (including PL/SQL debugger credits and BSD-3-Clause Valkey SVG notice) are preserved at the repository root and in every package, because the program contains DBX.
- Interface icons are Fluent UI System Icons (MIT), vendored by `scripts/vendor-fluent-icons.py`. The licence is in `assets/icons/fluent/LICENSE`.
- Provider icons in `assets/icons/` come directly from DBX `apps/desktop/public/icons/` and follow all notices recorded in `NOTICE` and `apps/desktop/public/icons/database/sidebar/README.md`.
