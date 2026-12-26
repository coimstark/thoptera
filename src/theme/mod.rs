use gpui_kit::{ElementId, Styled as _};
use prism_ui::materials::{Material, SurfaceRole};
use prism_ui::prelude::*;
use prism_ui::tokens::SemanticColors;
use serde::{Deserialize, Serialize};

/// Distinctive Thoptera cobalt accent used when system accent sync is disabled.
pub const THOPTERA_BRAND: Rgba = Rgba::hex(0x2F6FEB);

/// CLI `--mode` override stored globally so async session load does not overwrite it.
#[derive(Clone, Copy, Default)]
pub struct CliColorModeOverride(pub Option<ColorMode>);

impl gpui_kit::Global for CliColorModeOverride {}

/// Persisted user visual preferences mapped directly to PRISM slugs.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ThemePreference {
    pub language: String,
    pub color_mode: String,
    pub density: String,
    pub performance_policy: String,
    pub follow_system_accent: bool,
}

impl Default for ThemePreference {
    fn default() -> Self {
        let language =
            if cfg!(target_os = "macos") { VisualLanguage::LiquidGlass } else { VisualLanguage::Professional };
        Self {
            language: language.slug().to_string(),
            color_mode: ColorMode::System.slug().to_string(),
            density: Density::Compact.slug().to_string(),
            performance_policy: PerformancePolicy::Balanced.slug().to_string(),
            follow_system_accent: false,
        }
    }
}

impl ThemePreference {
    pub fn to_prism_settings(&self) -> PrismSettings {
        let default_lang =
            if cfg!(target_os = "macos") { VisualLanguage::LiquidGlass } else { VisualLanguage::Professional };
        let language = VisualLanguage::from_slug(&self.language).unwrap_or(default_lang);
        let color_mode = ColorMode::from_slug(&self.color_mode).unwrap_or(ColorMode::System);
        let density = Density::from_slug(&self.density).unwrap_or(Density::Compact);
        let performance_policy =
            PerformancePolicy::from_slug(&self.performance_policy).unwrap_or(PerformancePolicy::Balanced);

        PrismSettings {
            language,
            color_mode,
            brand: (!self.follow_system_accent).then_some(THOPTERA_BRAND),
            density,
            performance_policy,
            follow_system_accent: self.follow_system_accent,
            ..PrismSettings::default()
        }
    }

    pub fn from_prism_settings(settings: &PrismSettings) -> Self {
        Self {
            language: settings.language.slug().to_string(),
            color_mode: settings.color_mode.slug().to_string(),
            density: settings.density.slug().to_string(),
            performance_policy: settings.performance_policy.slug().to_string(),
            follow_system_accent: settings.follow_system_accent,
        }
    }
}

pub fn default_prism_settings() -> PrismSettings {
    ThemePreference::default().to_prism_settings()
}

/// Environment classification derived from `ConnectionConfig` safety flags and name hints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionEnv {
    Production,
    Staging,
    Development,
    Local,
}

impl ConnectionEnv {
    pub fn label(self) -> &'static str {
        match self {
            ConnectionEnv::Production => "Prod",
            ConnectionEnv::Staging => "Staging",
            ConnectionEnv::Development => "Dev",
            ConnectionEnv::Local => "Local",
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            ConnectionEnv::Production => "PROD",
            ConnectionEnv::Staging => "STAGING",
            ConnectionEnv::Development => "DEV",
            ConnectionEnv::Local => "LOCAL",
        }
    }

    pub fn status(self) -> Status {
        match self {
            ConnectionEnv::Production => Status::Danger,
            ConnectionEnv::Staging => Status::Warning,
            ConnectionEnv::Development => Status::Success,
            ConnectionEnv::Local => Status::Neutral,
        }
    }

    /// Background & foreground colors for the centered toolbar Environment Context Pill.
    /// Derived directly from PRISM status tokens to guarantee WCAG >= 4.5:1 contrast
    /// in both Light and Dark appearances.
    pub fn pill_colors(self, _dark: bool, c: &SemanticColors) -> (Rgba, Rgba) {
        let st = match self {
            ConnectionEnv::Production => c.danger,
            ConnectionEnv::Staging => c.warning,
            ConnectionEnv::Development | ConnectionEnv::Local => c.success,
        };
        (st.subtle, st.text)
    }

    pub fn pill_border(self, c: &SemanticColors) -> Rgba {
        let st = match self {
            ConnectionEnv::Production => c.danger,
            ConnectionEnv::Staging => c.warning,
            ConnectionEnv::Development | ConnectionEnv::Local => c.success,
        };
        st.base.with_alpha(0.32)
    }

    pub fn infer(is_production: bool, host: &str, name: &str) -> Self {
        if is_production {
            return ConnectionEnv::Production;
        }
        let lower_name = name.to_ascii_lowercase();
        let lower_host = host.to_ascii_lowercase();
        if lower_name.contains("prod") || lower_host.contains("prod") {
            ConnectionEnv::Production
        } else if lower_name.contains("stag") || lower_host.contains("stag") {
            ConnectionEnv::Staging
        } else if lower_host == "localhost"
            || lower_host == "127.0.0.1"
            || lower_host == "::1"
            || lower_host.ends_with(".db")
            || lower_host.ends_with(".sqlite")
            || lower_host.ends_with(".sqlite3")
            || lower_host.ends_with(".duckdb")
            || lower_host == ":memory:"
        {
            ConnectionEnv::Local
        } else {
            ConnectionEnv::Development
        }
    }
}

/// Creates an opaque solid full-height sidebar/inspector surface so text remains
/// crisp in Light and Dark mode without behind-window desktop bleed.
pub fn sidebar_surface(id: impl Into<ElementId>, c: &SemanticColors) -> Surface {
    Surface::new(id, SurfaceRole::Sidebar).material(Material::Solid).bg(c.sidebar.hsla())
}

/// Color tokens derived from Navicat Premium 18.0.7 (`Assets.car`) unified with
/// PRISM semantic contrast rules for crisp Light & Dark rendering.
#[derive(Clone, Copy, Debug)]
pub struct NavicatPalette {
    pub toolbar_bg: Rgba,
    pub nav_pane_bg: Rgba,
    pub info_pane_bg: Rgba,
    pub content_bg: Rgba,
    pub tab_bar_bg: Rgba,
    pub status_bar_bg: Rgba,
    pub separator: Rgba,
    pub split_separator: Rgba,
    pub toolbar_btn_selected: Rgba,
    pub hover_bg: Rgba,
    pub grid_header_bg: Rgba,
    pub grid_header_type: Rgba,
    pub grid_zebra: Rgba,
    pub grid_selection_bg: Rgba,
    pub grid_active_cell: Rgba,
    pub object_row_selected: Rgba,
    pub object_row_selected_fg: Rgba,
    pub result_pill_active_bg: Rgba,
    pub result_pill_active_fg: Rgba,
    pub model_card_header: Rgba,
    pub null_text: Rgba,
}

impl NavicatPalette {
    pub fn for_theme(dark: bool, _c: &SemanticColors) -> Self {
        Self::palette(dark)
    }

    pub fn palette(dark: bool) -> Self {
        if dark {
            Self {
                // Dark enough for the accent text of a selected tab to stay readable.
                toolbar_bg: Rgba::hex(0x29292B),
                nav_pane_bg: Rgba::hex(0x252526),
                info_pane_bg: Rgba::hex(0x313131),
                content_bg: Rgba::hex(0x1E1E1E),
                tab_bar_bg: Rgba::hex(0x2A2A2C),
                status_bar_bg: Rgba::hex(0x242426),
                separator: Rgba::hex(0x3D3D40),
                split_separator: Rgba::hex(0x141416),
                toolbar_btn_selected: Rgba::hex(0x3B3B3F),
                hover_bg: Rgba::hex(0x2A4E6C),
                grid_header_bg: Rgba::hex(0x2A2A2D),
                grid_header_type: Rgba::hex(0x7AB0E8),
                grid_zebra: Rgba::hex(0x252527),
                grid_selection_bg: Rgba::hex(0x0859CB).with_alpha(0.28),
                grid_active_cell: Rgba::hex(0x0859CB),
                object_row_selected: Rgba::hex(0x0A64D1),
                object_row_selected_fg: Rgba::WHITE,
                result_pill_active_bg: Rgba::hex(0x0A64D1),
                result_pill_active_fg: Rgba::WHITE,
                model_card_header: Rgba::hex(0x275796),
                null_text: Rgba::hex(0x9A9AA0),
            }
        } else {
            Self {
                toolbar_bg: Rgba::hex(0xF5F5F7),
                nav_pane_bg: Rgba::hex(0xECECEC),
                info_pane_bg: Rgba::hex(0xECECEC),
                content_bg: Rgba::WHITE,
                tab_bar_bg: Rgba::hex(0xE6E6E6),
                status_bar_bg: Rgba::hex(0xF0F0F2),
                separator: Rgba::hex(0xDFDFDF),
                split_separator: Rgba::hex(0xDCDCDC),
                toolbar_btn_selected: Rgba::hex(0xE1E1E1),
                hover_bg: Rgba::hex(0xD6EDFF),
                grid_header_bg: Rgba::hex(0xF8F8FA),
                grid_header_type: Rgba::hex(0x335C88),
                grid_zebra: Rgba::hex(0xF9F9F9),
                grid_selection_bg: Rgba::hex(0x0A64DB).with_alpha(0.20),
                grid_active_cell: Rgba::hex(0x0A64D1),
                object_row_selected: Rgba::hex(0x1B4D5C),
                object_row_selected_fg: Rgba::WHITE,
                result_pill_active_bg: Rgba::hex(0x0A64D1),
                result_pill_active_fg: Rgba::WHITE,
                model_card_header: Rgba::hex(0x2B5EA3),
                null_text: Rgba::hex(0x6E6E73),
            }
        }
    }
}

/// Creates a PRISM `CodeEditor` state with gutter folding disabled so JSON/SQL blocks
/// don't expose unlabeled fold buttons in compact panels.
pub fn code_editor_no_fold(
    language: &str,
    content: impl Into<String>,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
) -> gpui_kit::Entity<gpui_kit::component::input::EditorState> {
    let content = content.into();
    let ed = code_editor_state(language, content, window, cx);
    ed.update(cx, |s, cx| s.set_folding(false, window, cx));
    ed
}

#[cfg(test)]
mod tests {
    use super::NavicatPalette;
    use prism_ui::prelude::Rgba;

    #[test]
    fn navicat_palette_distinguishes_light_and_dark_themes() {
        let light = NavicatPalette::palette(false);
        let dark = NavicatPalette::palette(true);

        assert_ne!(light.content_bg, dark.content_bg);
        assert_ne!(light.toolbar_bg, dark.toolbar_bg);
        assert_ne!(light.nav_pane_bg, dark.nav_pane_bg);
        assert_ne!(light.object_row_selected, dark.object_row_selected);
        assert_eq!(light.content_bg, Rgba::WHITE);
    }
}
