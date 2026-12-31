pub mod background_backup;
pub mod files;

use gpui_kit::component::input::{GoToDefinition, ToggleCodeActions};
use gpui_kit::{
    App, Bounds, Menu, MenuItem, Size, TitlebarOptions, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, point, px, size,
};
use prism_ui::prelude::ActivePrism as _;

use crate::commands::{
    CancelQuery, CheckForUpdates, CloseTab, ExplainQuery, FindUsages, FocusNavigation, FormatSql, NewConnection,
    NewQueryTab, NextTab, OpenAbout, OpenAdministration, OpenAssistant, OpenBackup, OpenCommandPalette,
    OpenConnectionCenter, OpenDataCompare, OpenErDiagram, OpenMonitoring, OpenPlugins, OpenQuickOpen, OpenSchemaDiff,
    OpenSettings, OpenTransfer, PrevTab, Quit, RefreshExplorer, RunAllStatements, RunQuery, SaveOrApply,
    ToggleAssistant, ToggleInspector, ToggleSidebar, ToggleSplitPane,
};
use crate::features::tools::{OpenTool, ToolKind};

/// Reverse-DNS application identity: macOS bundle identifier, Wayland/X11 window
/// class (which must match the `.desktop` file name) and installer identity.
pub const APP_ID: &str = "uk.coim.thoptera";

/// Whether the operating system shows the application menu itself. Windows and
/// Linux have no such place, so the main window draws the same menus.
pub const HAS_SYSTEM_MENU_BAR: bool = cfg!(target_os = "macos");

/// Installs the application menus: the system menu bar on macOS, and the source of
/// the in-window menu bar elsewhere.
pub fn install_native_menus(cx: &mut App) {
    let menus = application_menus().into_iter().map(Menu::owned).collect();
    gpui_kit::component::GlobalState::global_mut(cx).set_app_menus(menus);
    cx.set_menus(application_menus());
}

fn application_menus() -> Vec<Menu> {
    vec![
        Menu::new("Thoptera").items([
            MenuItem::action("About Thoptera", OpenAbout),
            MenuItem::action("Check for Updates…", CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action("Preferences…", OpenSettings),
            MenuItem::action("Plugins & Extensions…", OpenPlugins),
            MenuItem::separator(),
            MenuItem::action("Command Palette…", OpenCommandPalette),
            MenuItem::separator(),
            MenuItem::action("Quit Thoptera", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Query Tab", NewQueryTab),
            MenuItem::action("New Connection…", NewConnection),
            MenuItem::action("Connection Manager…", OpenConnectionCenter),
            MenuItem::separator(),
            MenuItem::action("Apply / Save", SaveOrApply),
            MenuItem::action("Refresh", RefreshExplorer),
            MenuItem::action("Close Tab / Window", CloseTab),
        ]),
        Menu::new("Query").items([
            MenuItem::action("Run Current Statement", RunQuery),
            MenuItem::action("Run All Statements", RunAllStatements),
            MenuItem::action("Explain Execution Plan", ExplainQuery),
            MenuItem::action("Format SQL", FormatSql),
            MenuItem::separator(),
            MenuItem::action("Go to Definition", GoToDefinition),
            MenuItem::action("Find Usages", FindUsages),
            MenuItem::action("Quick Fixes", ToggleCodeActions),
            MenuItem::separator(),
            MenuItem::action("Cancel Running Query", CancelQuery),
        ]),
        Menu::new("Tools").items([
            MenuItem::action("Find in Database…", OpenTool(ToolKind::Search)),
            MenuItem::action("Dependencies", OpenTool(ToolKind::Dependencies)),
            MenuItem::action("Data Dictionary…", OpenTool(ToolKind::Dictionary)),
            MenuItem::action("Data Profile", OpenTool(ToolKind::Profile)),
            MenuItem::action("Compare Rows", OpenTool(ToolKind::Compare)),
            MenuItem::action("Export…", OpenTool(ToolKind::Export)),
            MenuItem::action("Import…", OpenTool(ToolKind::Import)),
            MenuItem::action("Generate Data…", OpenTool(ToolKind::Generate)),
            MenuItem::separator(),
            MenuItem::action("Structure Synchronization", OpenSchemaDiff),
            MenuItem::action("Data Synchronization", OpenDataCompare),
            MenuItem::action("ER Diagram", OpenErDiagram),
            MenuItem::action("Data Transfer…", OpenTransfer),
            MenuItem::separator(),
            MenuItem::action("Users & Administration", OpenAdministration),
            MenuItem::action("Server Monitor", OpenMonitoring),
            MenuItem::action("Backup & Restore", OpenBackup),
            MenuItem::separator(),
            MenuItem::action("AI Assistant", OpenAssistant),
        ]),
        Menu::new("View").items([
            MenuItem::action("Quick Open…", OpenQuickOpen),
            MenuItem::action("Command Palette…", OpenCommandPalette),
            MenuItem::separator(),
            MenuItem::action("Go to Navigation Pane", FocusNavigation),
            MenuItem::action("Toggle Navigation Pane", ToggleSidebar),
            MenuItem::action("Toggle Information Pane", ToggleInspector),
            MenuItem::action("Toggle AI Assistant", ToggleAssistant),
            MenuItem::action("Toggle Split Pane", ToggleSplitPane),
            MenuItem::separator(),
            MenuItem::action("Next Tab", NextTab),
            MenuItem::action("Previous Tab", PrevTab),
        ]),
    ]
}

pub const MAIN_TITLE_ROW_HEIGHT: f32 = 28.0;
pub const MACOS_TRAFFIC_LIGHT_X: f32 = 12.0;
pub const MACOS_TRAFFIC_LIGHT_Y: f32 = 8.0;

/// Platform modifier symbol for keyboard hints in UI labels and tooltips.
pub const fn mod_key_symbol() -> &'static str {
    if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" }
}

/// Formats a primary-modifier keyboard shortcut string for the current OS.
pub fn shortcut_text(key: &str) -> String {
    if cfg!(target_os = "macos") { format!("⌘{key}") } else { format!("Ctrl+{key}") }
}

/// Formats a primary+option/alt keyboard shortcut string for the current OS.
pub fn alt_mod_shortcut_text(key: &str) -> String {
    if cfg!(target_os = "macos") { format!("⌘⌥{key}") } else { format!("Ctrl+Alt+{key}") }
}

/// Main application window options: transparent title bar on macOS with traffic
/// lights vertically centered inside the 28pt title row (12pt button at y=8..20).
/// Windows and Linux use their native OS window frames.
pub fn main_window_options(title: &str, window_size: Size<f32>, cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(window_size.width), px(window_size.height)), cx);
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(title.to_string().into()),
            appears_transparent: cfg!(target_os = "macos"),
            traffic_light_position: cfg!(target_os = "macos")
                .then_some(point(px(MACOS_TRAFFIC_LIGHT_X), px(MACOS_TRAFFIC_LIGHT_Y))),
        }),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_background: cx.prism().window_background(),
        window_min_size: Some(size(px(900.0), px(560.0))),
        app_owns_titlebar_drag: cfg!(target_os = "macos"),
        app_id: Some(APP_ID.to_string()),
        ..Default::default()
    }
}

/// Secondary native window options for Preferences, Connection Manager,
/// Connection Properties, and Plugins: real AppKit/OS window frame, native
/// title bar, native rounded corners, and native drop shadow.
pub fn secondary_window_options(
    title: &str,
    window_size: Size<f32>,
    min_size: Size<f32>,
    resizable: bool,
    cx: &App,
) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(window_size.width), px(window_size.height)), cx);
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(title.to_string().into()),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        kind: WindowKind::Normal,
        window_background: WindowBackgroundAppearance::Opaque,
        is_resizable: resizable,
        is_minimizable: true,
        window_min_size: Some(size(px(min_size.width), px(min_size.height))),
        app_id: Some(APP_ID.to_string()),
        ..Default::default()
    }
}

/// Synchronizes the host desktop window appearance with Thoptera's selected
/// `ColorMode` (macOS AppKit `NSApplication.appearance`; no-op on Windows/Linux).
pub fn sync_platform_color_mode(mode: prism_ui::prelude::ColorMode) {
    #[cfg(target_os = "macos")]
    {
        use core::ffi::{c_char, c_void};
        use prism_ui::prelude::ColorMode;

        unsafe extern "C" {
            fn objc_getClass(name: *const c_char) -> *mut c_void;
            fn sel_registerName(name: *const c_char) -> *mut c_void;
            fn objc_msgSend();
        }

        // SAFETY: Standard AppKit main-thread ObjC calls for setting `NSApp.appearance`
        // to `NSAppearanceNameAqua`, `NSAppearanceNameDarkAqua`, or `nil` (System).
        unsafe {
            let msg0: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
                core::mem::transmute(objc_msgSend as *const ());
            let msg1: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void =
                core::mem::transmute(objc_msgSend as *const ());
            let msg1_str: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_char) -> *mut c_void =
                core::mem::transmute(objc_msgSend as *const ());
            let msg1_void: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) =
                core::mem::transmute(objc_msgSend as *const ());

            let ns_app_cls = objc_getClass(c"NSApplication".as_ptr());
            let shared_sel = sel_registerName(c"sharedApplication".as_ptr());
            let ns_app = msg0(ns_app_cls, shared_sel);
            if ns_app.is_null() {
                return;
            }

            let name_cstr = match mode {
                ColorMode::Light => Some(c"NSAppearanceNameAqua".as_ptr()),
                ColorMode::Dark => Some(c"NSAppearanceNameDarkAqua".as_ptr()),
                ColorMode::System => None,
            };

            let appearance = if let Some(cstr) = name_cstr {
                let ns_str_cls = objc_getClass(c"NSString".as_ptr());
                let str_sel = sel_registerName(c"stringWithUTF8String:".as_ptr());
                let ns_str = msg1_str(ns_str_cls, str_sel, cstr);
                let ns_appearance_cls = objc_getClass(c"NSAppearance".as_ptr());
                let named_sel = sel_registerName(c"appearanceNamed:".as_ptr());
                msg1(ns_appearance_cls, named_sel, ns_str)
            } else {
                core::ptr::null_mut()
            };

            let set_app_sel = sel_registerName(c"setAppearance:".as_ptr());
            msg1_void(ns_app, set_app_sel, appearance);
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = mode;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_traffic_lights_center_inside_main_title_row() {
        const {
            let bottom = MACOS_TRAFFIC_LIGHT_Y + 12.0;
            assert!((MACOS_TRAFFIC_LIGHT_Y - (MAIN_TITLE_ROW_HEIGHT - bottom)).abs() < f32::EPSILON);
            assert!(bottom <= MAIN_TITLE_ROW_HEIGHT);
            assert!(MACOS_TRAFFIC_LIGHT_X >= 10.0);
        }
    }

    #[test]
    fn shortcut_labels_follow_target_platform() {
        let s = shortcut_text("S");
        let i = alt_mod_shortcut_text("I");
        if cfg!(target_os = "macos") {
            assert_eq!(s, "⌘S");
            assert_eq!(i, "⌘⌥I");
        } else {
            assert_eq!(s, "Ctrl+S");
            assert_eq!(i, "Ctrl+Alt+I");
        }
    }

    #[gpui_kit::test]
    fn window_options_separate_main_and_secondary_chrome(cx: &mut App) {
        prism_ui::init(Default::default(), cx);
        let main = main_window_options("Thoptera", size(1440.0, 880.0), cx);
        let main_tb = main.titlebar.expect("main window has titlebar");
        assert_eq!(main_tb.appears_transparent, cfg!(target_os = "macos"));
        assert_eq!(main.app_owns_titlebar_drag, cfg!(target_os = "macos"));
        if cfg!(target_os = "macos") {
            assert_eq!(main_tb.traffic_light_position, Some(point(px(12.0), px(8.0))));
        } else {
            assert!(main_tb.traffic_light_position.is_none());
        }

        let sec = secondary_window_options("Preferences", size(660.0, 490.0), size(580.0, 420.0), false, cx);
        let sec_tb = sec.titlebar.expect("secondary window has native titlebar");
        assert!(!sec_tb.appears_transparent);
        assert!(sec_tb.traffic_light_position.is_none());
        assert_eq!(sec.kind, WindowKind::Normal);
        assert_eq!(sec.window_background, WindowBackgroundAppearance::Opaque);
    }
}
