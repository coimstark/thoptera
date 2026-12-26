# Design System & Material Specification

## Sole UI System: PRISM UI v0.4.0

Thoptera uses `prism-ui = "0.4"` + `gpui-kit = "=0.13.0"` (`gpui-pre` backend) exclusively.

### Visual Language & Defaults

| Platform | Default `VisualLanguage` | Color Mode | Density | Performance Policy |
|---|---|---|---|---|
| **macOS** | `VisualLanguage::LiquidGlass` | `ColorMode::System` | `Density::Compact` | `PerformancePolicy::Balanced` |
| **Windows / Linux** | `VisualLanguage::Professional` | `ColorMode::System` | `Density::Compact` | `PerformancePolicy::Balanced` |

### Material Surface Policy

- **Chrome Only (`Material::Vibrant` / `SurfaceRole`)**: Navigation sidebar (`SurfaceRole::Sidebar`) and main toolbar (`SurfaceRole::Toolbar`) declare `Material::Vibrant` with semantic tints (`NavicatPalette`), while native modal dialogs (`Connection Manager`, `Connection Properties`, `Preferences`, `Plugins`) declare `SurfaceRole::Dialog` (`Material::Solid`) centered over the workspace stage.
- **Dense Content (`Material::Solid`)**: SQL `CodeEditor`, `DataTable`, Structure Designer, `DiffView`, ER Diagram canvas, Redis/Document/Vector/KV/Messaging consoles, AI Assistant transcript, and Inspector always render on opaque semantic surfaces (`c.background`, `c.surface`, `c.surface_sunken`, `c.code_background`) for crisp legibility and contrast.
- Respects `Reduce Transparency`, `Reduce Motion`, and system light/dark mode automatically via PRISM, and synchronizes `NSApplication.appearance` on macOS (`platform::sync_macos_color_mode`) when overriding `ColorMode::Light` / `Dark` / `System`.
- Uses Thoptera's cobalt accent (`THOPTERA_BRAND = #2F6FEB`) when OS accent sync is disabled.

### Tokens, `NavicatPalette`, Iconography & Visual Gate

- **Semantic & Navicat Tokens**: All spacing, radii, typography roles, motion curves, and colors combine `cx.prism().tokens()` / `cx.prism().colors()` with `NavicatPalette::for_theme(dark, &c)` (`src/theme/mod.rs`), preserving WCAG `>= 4.5:1` contrast across Light and Dark surfaces.
- **Full-Color Vector Iconography**: Database logos (`assets/icons/database/*.svg`, 113+ entries via `ProviderIcon`) render through `gpui_kit::img(...)` (`resvg` full-color pipeline). Zero emoji icons and zero letter-based avatars (`Pg`/`My`/`Sl`) are used.
- **Interface icons**: Fluent UI System Icons only, through `NavIcon`. Color variants for toolbar and object icons (`img`, never flattened), Regular and Filled for actions (`svg` with a semantic tint). PRISM's built-in icon names are mapped to Fluent files in `src/assets.rs`. Update with `scripts/vendor-fluent-icons.py`.
- **Automated Visual Audit**: `cargo test -p thoptera-desktop --test visual --offline` evaluates **80 deterministic captures** (10 representative views: `objects_browser`, `connection_center`, `connection_editor`, `sql_workspace`, `data_grid_inspector`, `er_diagram`, `redis_workbench`, `assistant`, `plugins`, `settings` × `1440×900` & `1024×680` × `LiquidGlass` & `Professional` × `Light` & `Dark`) with **0 failures** and **0 `Suite::allow` suppressions**.
