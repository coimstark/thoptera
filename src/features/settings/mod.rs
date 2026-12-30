use dbx_core::storage::McpGlobalPolicy;
use dbx_types::database_manifest::{self, DatabaseRuntimeMode};
use gpui_kit::{
    AnyElement, App, InteractiveElement as _, MouseButton, ParentElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use prism_ui::components::diagnostics;
use prism_ui::prelude::*;

use crate::i18n::Locale;
use crate::persistence::SafetyPreferences;
use crate::theme::NavicatPalette;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsSection {
    #[default]
    General,
    EditorGrid,
    SafetyAgents,
    Drivers,
    Advanced,
}

impl SettingsSection {
    pub const ALL: [Self; 5] = [Self::General, Self::EditorGrid, Self::SafetyAgents, Self::Drivers, Self::Advanced];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::EditorGrid => "Editor & Grid",
            Self::SafetyAgents => "Safety & MCP",
            Self::Drivers => "Drivers",
            Self::Advanced => "Diagnostics",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::General => IconName::SlidersHorizontal,
            Self::EditorGrid => IconName::Table,
            Self::SafetyAgents => IconName::ShieldCheck,
            Self::Drivers => IconName::Database,
            Self::Advanced => IconName::Wrench,
        }
    }
}

pub struct SettingsViewProps {
    pub section: SettingsSection,
    pub locale: Locale,
    pub mcp_policy: McpGlobalPolicy,
    pub safety: SafetyPreferences,
    pub uses_master_password: bool,
    pub saved_passwords_locked: bool,
    pub default_page_size: usize,
    pub custom_width_tables: usize,
    pub has_workspace_tabs: bool,
    pub automatic_updates: bool,
}

pub struct SettingsCallbacks {
    pub on_select_section: crate::features::UiFn1<SettingsSection>,
    pub on_theme_changed: crate::features::UiFn1<PrismSettings>,
    pub on_locale_changed: crate::features::UiFn1<Locale>,
    pub on_mcp_changed: crate::features::UiFn1<McpGlobalPolicy>,
    pub on_safety_changed: crate::features::UiFn1<SafetyPreferences>,
    pub on_set_master_password: crate::features::UiFn,
    pub on_remove_master_password: crate::features::UiFn,
    pub on_lock_saved_passwords: crate::features::UiFn,
    pub on_delete_saved_passwords: crate::features::UiFn,
    pub on_page_size_changed: crate::features::UiFn1<usize>,
    pub on_reset_column_widths: crate::features::UiFn,
    pub on_automatic_updates_changed: crate::features::UiFn1<bool>,
    pub on_open_connections: crate::features::UiFn,
    pub on_open_workspace: crate::features::UiFn,
}

fn pref_row(label: &'static str, desc: &str, control: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap(px(12.0))
        .py(px(4.0))
        .child(
            div()
                .w(px(164.0))
                .flex_shrink_0()
                .pt(px(3.0))
                .flex()
                .justify_end()
                .child(Text::caption(format!("{label}:")).tone(Tone::Secondary)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(div().flex().items_center().gap(px(8.0)).child(control))
                .when(!desc.is_empty(), |d| d.child(Text::caption(desc).tone(Tone::Secondary))),
        )
        .into_any_element()
}

pub fn render_settings_view(props: SettingsViewProps, callbacks: SettingsCallbacks, cx: &App) -> AnyElement {
    let prism = cx.prism().clone();
    let c = *prism.colors();
    let dark = prism.is_dark();
    let pal = NavicatPalette::for_theme(dark, &c);
    let settings = *prism.settings();

    let on_close_done = callbacks.on_open_workspace.clone();

    let tab_bar = div()
        .h(px(58.0))
        .px(px(14.0))
        .border_b_1()
        .border_color(pal.separator.hsla())
        .bg(pal.toolbar_bg.hsla())
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .children(SettingsSection::ALL.into_iter().map(|sec| {
            let active = props.section == sec;
            let on_sel = callbacks.on_select_section.clone();
            div()
                .id(("prefs-tab", sec as usize))
                .cursor_pointer()
                .min_w(px(78.0))
                .h(px(44.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(2.0))
                .bg(if active { pal.toolbar_btn_selected } else { Rgba::TRANSPARENT }.hsla())
                .hover(move |s| s.bg(pal.toolbar_btn_selected.with_alpha(0.7).hsla()))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| on_sel(sec, window, cx))
                .child(Icon::new(sec.icon()).size(16.0).tone(if active { Tone::Accent } else { Tone::Secondary }))
                .child(audited_text(
                    div()
                        .text_size(px(10.5))
                        .line_height(px(12.0))
                        .font_weight(if active { gpui_kit::FontWeight::SEMIBOLD } else { gpui_kit::FontWeight::NORMAL })
                        .text_color(if active { c.text } else { c.text_secondary }.hsla()),
                    sec.label(),
                ))
        }));

    let langs = VisualLanguage::ALL;
    let selected_lang = langs.iter().position(|l| *l == settings.language).unwrap_or(0);
    let selected_mode = match settings.color_mode {
        ColorMode::System => 0,
        ColorMode::Light => 1,
        ColorMode::Dark => 2,
    };
    let selected_density = match settings.density {
        Density::Compact => 0,
        Density::Regular => 1,
        Density::Comfortable => 2,
    };
    let policies = [PerformancePolicy::Balanced, PerformancePolicy::Performance, PerformancePolicy::VisualFidelity];
    let selected_policy = policies.iter().position(|p| *p == settings.performance_policy).unwrap_or(0);

    let page_body: AnyElement = match props.section {
        SettingsSection::General => div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(pref_row(
                "Appearance",
                "Match system Light or Dark appearance, or choose a fixed theme.",
                SegmentedControl::new("set-mode")
                    .option("System")
                    .option("Light")
                    .option("Dark")
                    .selected(selected_mode)
                    .on_select({
                        let on_theme = callbacks.on_theme_changed.clone();
                        move |ix, window, cx| {
                            let mut next = *cx.prism().settings();
                            next.color_mode = match ix {
                                1 => ColorMode::Light,
                                2 => ColorMode::Dark,
                                _ => ColorMode::System,
                            };
                            Prism::update(cx, |s| *s = next);
                            crate::platform::sync_platform_color_mode(next.color_mode);
                            on_theme(next, window, cx);
                        }
                    }),
            ))
            .child(pref_row(
                "Interface Style",
                "Native macOS Liquid Glass chrome or crisp solid desktop framing.",
                Picker::new("set-lang", "Style")
                    .value_only()
                    .options(langs.iter().map(|l| l.name()))
                    .selected(selected_lang)
                    .on_select({
                        let on_theme = callbacks.on_theme_changed.clone();
                        move |ix, window, cx| {
                            let mut next = *cx.prism().settings();
                            next.language = VisualLanguage::ALL[ix];
                            Prism::update(cx, |s| *s = next);
                            crate::platform::sync_platform_color_mode(next.color_mode);
                            on_theme(next, window, cx);
                        }
                    }),
            ))
            .child(pref_row(
                "Information Density",
                "Compact maximizes visible rows and columns across tables and sidebars.",
                SegmentedControl::new("set-density")
                    .option("Compact")
                    .option("Regular")
                    .option("Comfortable")
                    .selected(selected_density)
                    .on_select({
                        let on_theme = callbacks.on_theme_changed.clone();
                        move |ix, window, cx| {
                            let mut next = *cx.prism().settings();
                            next.density = match ix {
                                0 => Density::Compact,
                                1 => Density::Regular,
                                _ => Density::Comfortable,
                            };
                            Prism::update(cx, |s| *s = next);
                            crate::platform::sync_platform_color_mode(next.color_mode);
                            on_theme(next, window, cx);
                        }
                    }),
            ))
            .child(pref_row(
                "Follow System Accent",
                "Use OS accent tint instead of Thoptera cobalt blue.",
                Switch::new("set-sys-accent")
                    .accessibility_label("Follow System Accent")
                    .checked(settings.follow_system_accent)
                    .on_change({
                        let on_theme = callbacks.on_theme_changed.clone();
                        move |on, window, cx| {
                            let mut next = *cx.prism().settings();
                            next.follow_system_accent = on;
                            next.brand = (!on).then_some(crate::theme::THOPTERA_BRAND);
                            Prism::update(cx, |s| *s = next);
                            crate::platform::sync_platform_color_mode(next.color_mode);
                            on_theme(next, window, cx);
                        }
                    }),
            ))
            .child(pref_row(
                "Language",
                "Display language for menus, workspaces, and dialogs.",
                Picker::new("set-locale", "Language")
                    .value_only()
                    .options(Locale::ALL.iter().map(|l| l.label()))
                    .selected(Locale::ALL.iter().position(|l| *l == props.locale).unwrap_or(0))
                    .on_select({
                        let on_locale = callbacks.on_locale_changed.clone();
                        move |ix, window, cx| on_locale(Locale::ALL[ix], window, cx)
                    }),
            ))
            .child(pref_row(
                "Look for Updates",
                "Asks thoptera.coim.uk once a day. Nothing is downloaded or installed without you.",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Switch::new("set-updates")
                            .accessibility_label("Look for Updates")
                            .checked(props.automatic_updates)
                            .on_change({
                                let on_change = callbacks.on_automatic_updates_changed.clone();
                                move |on, window, cx| on_change(on, window, cx)
                            }),
                    )
                    .child(Button::new("set-check-updates", "Check Now").outline().small().on_click(
                        |_, window, cx| window.dispatch_action(Box::new(crate::commands::CheckForUpdates), cx),
                    )),
            ))
            .into_any_element(),
        SettingsSection::EditorGrid => {
            let page_sizes = [100usize, 200, 500, 1000];
            let selected_ps = page_sizes.iter().position(|&s| s == props.default_page_size).unwrap_or(1);
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(pref_row(
                    "Default Page Size",
                    "Rows fetched per page when opening a table or running paginated queries.",
                    Picker::new("set-page-size", "Rows")
                        .value_only()
                        .options(["100 rows", "200 rows", "500 rows", "1,000 rows"])
                        .selected(selected_ps)
                        .on_select({
                            let on_ps = callbacks.on_page_size_changed.clone();
                            move |ix, window, cx| on_ps(page_sizes[ix], window, cx)
                        }),
                ))
                .child(pref_row(
                    "Saved Column Widths",
                    "Reset persisted per-table column resize widths back to automatic sizing.",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Button::new("set-reset-widths", "Reset All Widths")
                                .outline()
                                .small()
                                .disabled(props.custom_width_tables == 0)
                                .on_click({
                                    let on_reset = callbacks.on_reset_column_widths.clone();
                                    move |_, window, cx| on_reset(window, cx)
                                }),
                        )
                        .child(
                            Text::caption(format!("{} customized table(s)", props.custom_width_tables))
                                .tone(Tone::Secondary),
                        ),
                ))
                .into_any_element()
        }
        SettingsSection::SafetyAgents => {
            let safety_hi = props.safety.clone();
            let safety_prod = props.safety.clone();
            let on_s1 = callbacks.on_safety_changed.clone();
            let on_s2 = callbacks.on_safety_changed.clone();

            let mcp_ro = props.mcp_policy.clone();
            let mcp_dang = props.mcp_policy.clone();
            let mcp_prompt = props.mcp_policy.clone();
            let on_m1 = callbacks.on_mcp_changed.clone();
            let on_m2 = callbacks.on_mcp_changed.clone();
            let on_m3 = callbacks.on_mcp_changed.clone();
            let on_set_password = callbacks.on_set_master_password.clone();
            let on_remove_password = callbacks.on_remove_master_password.clone();
            let on_lock = callbacks.on_lock_saved_passwords.clone();
            let on_delete = callbacks.on_delete_saved_passwords.clone();
            let is_locked = props.saved_passwords_locked;
            let has_password = props.uses_master_password;

            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    Text::caption("Execution Guardrails")
                        .weight(prism_ui::tokens::Weight::SEMIBOLD)
                        .tone(Tone::Secondary),
                )
                .child(pref_row(
                    "Confirm High-Risk SQL",
                    "Ask before running DROP, TRUNCATE, ALTER, or unscoped UPDATE/DELETE.",
                    Switch::new("safe-high-risk")
                        .accessibility_label("Confirm High-Risk SQL")
                        .checked(props.safety.confirm_high_risk_sql)
                        .on_change(move |on, window, cx| {
                            let mut next = safety_hi.clone();
                            next.confirm_high_risk_sql = on;
                            on_s1(next, window, cx);
                        }),
                ))
                .child(pref_row(
                    "Production Write Guard",
                    "Require confirmation before modifying data or keys on Production connections.",
                    Switch::new("safe-prod-write")
                        .accessibility_label("Production Write Guard")
                        .checked(props.safety.confirm_production_writes)
                        .on_change(move |on, window, cx| {
                            let mut next = safety_prod.clone();
                            next.confirm_production_writes = on;
                            on_s2(next, window, cx);
                        }),
                ))
                .child(div().h(px(1.0)).my(px(4.0)).bg(pal.separator.hsla()))
                .child(
                    Text::caption("Saved Passwords").weight(prism_ui::tokens::Weight::SEMIBOLD).tone(Tone::Secondary),
                )
                .child(pref_row(
                    "Master Password",
                    if has_password {
                        "On. Thoptera asks for it once, when a saved password is first needed. If you forget it, \
                         the saved passwords cannot be recovered."
                    } else {
                        "Off. Saved passwords are encrypted on this computer and used without a question. With a \
                         master password, nobody can read them from your files without it."
                    },
                    div()
                        .flex()
                        .gap(px(8.0))
                        .child(
                            Button::new(
                                "set-master-password",
                                if has_password { "Change…" } else { "Set Master Password…" },
                            )
                            .outline()
                            .small()
                            .on_click(move |_, window, cx| on_set_password(window, cx)),
                        )
                        .when(has_password, |row| {
                            row.child(
                                Button::new("remove-master-password", "Remove…")
                                    .outline()
                                    .small()
                                    .on_click(move |_, window, cx| on_remove_password(window, cx)),
                            )
                        }),
                ))
                .when(has_password, |list| {
                    list.child(pref_row(
                        "Lock Saved Passwords",
                        "Asks for the master password again when a saved password is next needed. Connections that \
                         are open stay open.",
                        Button::new("lock-saved-passwords", if is_locked { "Locked" } else { "Lock Now" })
                            .outline()
                            .small()
                            .disabled(is_locked)
                            .on_click(move |_, window, cx| on_lock(window, cx)),
                    ))
                    .child(pref_row(
                        "Forgotten Master Password",
                        "Deletes every saved password and starts without a master password. Connections stay.",
                        Button::new("delete-saved-passwords", "Delete Saved Passwords…")
                            .destructive()
                            .small()
                            .on_click(move |_, window, cx| on_delete(window, cx)),
                    ))
                })
                .child(div().h(px(1.0)).my(px(4.0)).bg(pal.separator.hsla()))
                .child(
                    Text::caption("External Agents & MCP Policy")
                        .weight(prism_ui::tokens::Weight::SEMIBOLD)
                        .tone(Tone::Secondary),
                )
                .child(pref_row(
                    "Agent Read-Only Mode",
                    "Block all write and DDL operations initiated by external MCP clients.",
                    Switch::new("mcp-ro")
                        .accessibility_label("Agent Read Only")
                        .checked(props.mcp_policy.read_only)
                        .on_change(move |on, window, cx| {
                            let mut next = mcp_ro.clone();
                            next.read_only = on;
                            if on {
                                next.allow_dangerous_sql = false;
                            }
                            on_m1(next, window, cx);
                        }),
                ))
                .child(pref_row(
                    "Agent Destructive SQL",
                    "Permit schema-altering or destructive SQL from agents when not read-only.",
                    Switch::new("mcp-dang")
                        .accessibility_label("Agent Allow Destructive SQL")
                        .checked(props.mcp_policy.allow_dangerous_sql)
                        .disabled(props.mcp_policy.read_only)
                        .on_change(move |on, window, cx| {
                            let mut next = mcp_dang.clone();
                            next.allow_dangerous_sql = on;
                            on_m2(next, window, cx);
                        }),
                ))
                .child(pref_row(
                    "High-Risk Confirmation",
                    "Prompt before allowing an agent to run high-risk operations.",
                    Switch::new("mcp-prompt")
                        .accessibility_label("Confirm High-Risk Agent Calls")
                        .checked(props.mcp_policy.prompt_high_risk_sql)
                        .on_change(move |on, window, cx| {
                            let mut next = mcp_prompt.clone();
                            next.prompt_high_risk_sql = on;
                            next.call_confirmation = Some(if on {
                                dbx_core::mcp_access::McpConfirmPolicy::HighRisk
                            } else {
                                dbx_core::mcp_access::McpConfirmPolicy::Off
                            });
                            on_m3(next, window, cx);
                        }),
                ))
                .into_any_element()
        }
        SettingsSection::Drivers => {
            let mut rows = Vec::new();
            let mut builtin_count = 0usize;
            let mut external_count = 0usize;
            for entry in database_manifest::entries() {
                match entry.runtime_mode {
                    DatabaseRuntimeMode::Native | DatabaseRuntimeMode::File => {
                        builtin_count += 1;
                        let kind =
                            if entry.runtime_mode == DatabaseRuntimeMode::File { "Local File" } else { "Built-in" };
                        rows.push((entry.label.clone(), kind, Status::Success));
                    }
                    DatabaseRuntimeMode::Agent | DatabaseRuntimeMode::External => {
                        external_count += 1;
                        rows.push((entry.label.clone(), "Helper Process", Status::Info));
                    }
                }
            }
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div().flex().items_center().justify_between().child(
                        Text::caption(format!("{builtin_count} built-in engines · {external_count} helper drivers"))
                            .weight(prism_ui::tokens::Weight::SEMIBOLD)
                            .tone(Tone::Secondary),
                    ),
                )
                .children(rows.into_iter().take(20).enumerate().map(|(ix, (label, badge, st))| {
                    div()
                        .id(("drv-row", ix))
                        .h(px(28.0))
                        .px(px(8.0))
                        .border_b_1()
                        .border_color(pal.separator.with_alpha(0.6).hsla())
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(Text::caption(label).truncate())
                        .child(Badge::new(badge).status(st).plain())
                }))
                .into_any_element()
        }
        SettingsSection::Advanced => {
            let caps = prism.capabilities();
            let surfaces = diagnostics::surfaces();
            let native_count =
                surfaces.iter().filter(|s| matches!(s.rendered, diagnostics::Rendered::Native { .. })).count();

            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(pref_row(
                    "Materials Policy",
                    "Balances native translucency against frame-time efficiency.",
                    Picker::new("set-policy", "Policy")
                        .value_only()
                        .options(["Balanced", "Performance", "Visual Fidelity"])
                        .selected(selected_policy)
                        .on_select({
                            let on_theme = callbacks.on_theme_changed.clone();
                            move |ix, window, cx| {
                                let mut next = *cx.prism().settings();
                                next.performance_policy = policies[ix];
                                Prism::update(cx, |s| *s = next);
                                on_theme(next, window, cx);
                            }
                        }),
                ))
                .child(pref_row(
                    "Native Glass Support",
                    "",
                    Badge::new(if caps.liquid_glass { "Hardware Active" } else { "Standard Vibrancy / Solid" })
                        .status(if caps.liquid_glass { Status::Success } else { Status::Neutral }),
                ))
                .child(pref_row(
                    "Active Native Surfaces",
                    "",
                    Text::caption(format!("{native_count} / {}", surfaces.len())).tone(Tone::Secondary),
                ))
                .child(pref_row(
                    "Reduce Transparency / Motion",
                    "",
                    Text::caption(format!(
                        "Transparency: {} · Motion: {}",
                        if caps.liquid_glass || caps.vibrancy { "Off" } else { "On" },
                        if prism.motion().reduce_motion { "Reduced" } else { "Full" }
                    ))
                    .tone(Tone::Secondary),
                ))
                .child(pref_row(
                    "Version & Attribution",
                    "",
                    Text::caption(format!(
                        "Thoptera {} · Apache-2.0 · COIM · DBX {} · GPUI + PRISM 0.4.0",
                        env!("CARGO_PKG_VERSION"),
                        crate::components::about::ENGINE_VERSION
                    ))
                    .tone(Tone::Secondary),
                ))
                .into_any_element()
        }
    };

    let restore_theme = callbacks.on_theme_changed.clone();
    let restore_locale = callbacks.on_locale_changed.clone();
    let restore_safety = callbacks.on_safety_changed.clone();
    let restore_ps = callbacks.on_page_size_changed.clone();

    let footer = div()
        .h(px(44.0))
        .px(px(16.0))
        .border_t_1()
        .border_color(pal.separator.hsla())
        .bg(pal.toolbar_bg.hsla())
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .child(Button::new("prefs-restore", "Restore Defaults").outline().small().on_click(move |_, window, cx| {
            let mut next = *cx.prism().settings();
            next.color_mode = ColorMode::System;
            next.density = Density::Compact;
            Prism::update(cx, |s| *s = next);
            crate::platform::sync_platform_color_mode(next.color_mode);
            restore_theme(next, window, cx);
            restore_locale(Locale::default(), window, cx);
            restore_safety(SafetyPreferences::default(), window, cx);
            restore_ps(200, window, cx);
        }))
        .child(
            Button::new("prefs-done", "Done")
                .primary()
                .small()
                .on_click(move |_, window, cx| on_close_done(window, cx)),
        );

    div()
        .id("thoptera-preferences-window")
        .size_full()
        .bg(pal.content_bg.hsla())
        .flex()
        .flex_col()
        .child(tab_bar)
        .child(
            div()
                .id("settings-scroll-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(20.0))
                .py(px(16.0))
                .child(page_body),
        )
        .child(footer)
        .into_any_element()
}
