// Release builds on Windows are GUI applications and must not open a console.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use prism_ui::prelude::*;
use thoptera_desktop::assets::ThopteraAssets;
use thoptera_desktop::commands::register_keybindings;
use thoptera_desktop::platform::{install_native_menus, main_window_options, sync_platform_color_mode};
use thoptera_desktop::theme::{CliColorModeOverride, default_prism_settings};
use thoptera_desktop::workspace::updates::Updater;
use thoptera_desktop::workspace::{FixtureKind, ThopteraWorkspace};
use tracing_subscriber::EnvFilter;

fn main() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("thoptera_desktop=info,warn"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();

    if thoptera_desktop::update::install::run_helper_if_requested()
        || thoptera_desktop::platform::background_backup::run_if_requested()
    {
        return;
    }
    // Before anything is opened: another process may be replacing this installation.
    let updater = Updater::of_this_program().inspect_err(|e| tracing::warn!("no updates: {e}")).ok();

    let (fixture_kind, open_sqlite, open_table, color_mode_override) = parse_cli_args();
    let mut settings = default_prism_settings();
    if let Some(mode) = color_mode_override {
        settings.color_mode = mode;
    }

    let initial_mode = settings.color_mode;
    prism_ui::run_with_assets(ThopteraAssets, settings, move |cx| {
        cx.set_global(CliColorModeOverride(color_mode_override));
        if let Some(updater) = updater {
            cx.set_global(updater);
        }
        register_keybindings(cx);
        install_native_menus(cx);
        sync_platform_color_mode(initial_mode);
        let sqlite_path = open_sqlite.clone();
        let table_opt = open_table.clone();
        let options = main_window_options("Thoptera", size(1440., 880.), cx);
        prism_ui::open_window_with_options(options, cx, move |window, cx| {
            sync_platform_color_mode(cx.prism().settings().color_mode);
            cx.new(|cx| match (fixture_kind, sqlite_path) {
                (Some(kind), _) => ThopteraWorkspace::with_fixture(kind, window, cx),
                (None, Some(path)) => ThopteraWorkspace::open_sqlite_path(path, table_opt, window, cx),
                (None, None) => ThopteraWorkspace::new(window, cx),
            })
        });
        cx.activate(true);
    });
}

fn parse_cli_args() -> (Option<FixtureKind>, Option<String>, Option<String>, Option<ColorMode>) {
    let mut fixture = None;
    let mut open_sqlite = None;
    let mut open_table = None;
    let mut mode = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--fixture"
            && let Some(val) = args.next()
        {
            fixture = match val.as_str() {
                "objects" => Some(FixtureKind::Objects),
                "connections" => Some(FixtureKind::ConnectionCenter),
                "editor" => Some(FixtureKind::ConnectionEditor),
                "sql" => Some(FixtureKind::SqlWorkspace),
                "grid" => Some(FixtureKind::DataGridInspector),
                "er" => Some(FixtureKind::ErDiagram),
                "redis" => Some(FixtureKind::RedisWorkbench),
                "accounts" => Some(FixtureKind::Accounts),
                "documents" => Some(FixtureKind::Documents),
                "assistant" => Some(FixtureKind::Assistant),
                "plugins" => Some(FixtureKind::Plugins),
                "settings" => Some(FixtureKind::Settings),
                _ => None,
            };
        } else if arg == "--open-sqlite"
            && let Some(val) = args.next()
        {
            open_sqlite = Some(val);
        } else if arg == "--open-table"
            && let Some(val) = args.next()
        {
            open_table = Some(val);
        } else if arg == "--mode"
            && let Some(val) = args.next()
        {
            mode = ColorMode::from_slug(&val);
        }
    }
    (fixture, open_sqlite, open_table, mode)
}
