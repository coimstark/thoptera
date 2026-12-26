# Upstream Baseline & Attribution

## Exact Locked Versions

| Component | Repository / Crate | Exact Version / Tag | Exact Commit / Artifact | License |
|---|---|---|---|---|
| **DBX Engine** | `https://github.com/t8y2/dbx` | `v0.6.85` | `98d85d34` | Apache-2.0 |
| **PRISM UI** | `https://github.com/luisfarfan/prism-ui` / crates.io `prism-ui` | `0.4.0` (`v0.4.0`) | crates.io `0.4.0` | MIT OR Apache-2.0 |
| **GPUI Kit** | `gpui-kit` / `gpui-component` / `gpui-base` | `0.13.0` (`=0.13.0`) | crates.io `0.13.0` (`gpui-pre` `0.3.16`) | Apache-2.0 |
| **PRISM Visual** | `prism-visual` | `0.4.0` | crates.io `0.4.0` | MIT OR Apache-2.0 |
| **Rust Toolchain** | `rustc` / `cargo` | `1.100.0` (Edition `2024`) | `0ef1bc386` (2026-11-09) | MIT / Apache-2.0 |

Upstream's `src-tauri/Cargo.toml` is always one release behind its tag: `v0.6.85` still says 0.6.84.

No newer stable release existed on 2026-12-26.

## Upstream History, Licensing & Attribution

- `main` is based directly on `v0.6.85`. Every commit before the first Thoptera commit is DBX's own.
- Upstream `LICENSE` (Apache-2.0) and `NOTICE` (including PL/SQL debugger credits and BSD-3-Clause Valkey SVG notice) are preserved unmodified at repository root.
- Interface icons are Fluent UI System Icons (MIT), vendored by `scripts/vendor-fluent-icons.py`. The licence is in `assets/icons/fluent/LICENSE`.
- Provider icons copied into `apps/native-desktop/assets/icons/` come directly from DBX `apps/desktop/public/icons/` and follow all notices recorded in `NOTICE` and `apps/desktop/public/icons/database/sidebar/README.md`.
