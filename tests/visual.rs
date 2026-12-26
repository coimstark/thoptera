#[path = "visual/server.rs"]
mod server;
#[path = "visual/shop.rs"]
mod shop;

use prism_ui::prelude::*;
use prism_visual::{Rule, Scene, Suite};
use thoptera_desktop::workspace::{FixtureKind, ThopteraWorkspace};

fn main() {
    // First: it must not start with the shared state that the invented screens below leave.
    if cfg!(target_os = "macos") {
        let folder = tempfile::tempdir().expect("temporary folder");
        let key = folder.path().join("key");
        std::fs::write(&key, "invented-key-for-an-invented-shop-0000000000").expect("write the key");
        // SAFETY: nothing else runs yet. The app must never open the profile of whoever runs this.
        unsafe {
            std::env::set_var("THOPTERA_DATA_DIR", folder.path().join("profile"));
            std::env::set_var("DBX_SECRET_KEY_FILE", &key);
        }
        shop::capture(folder.path());
        server::operate(folder.path());
    }

    // The JSON column is the last one, and at 1440 the grid shows all but 3 px of it: the table is
    // scrolled, the text itself ends in an ellipsis. At 1500 the column fits.
    let mut suite = Suite::new("thoptera").allow(Rule::CutText, "{\"plan\"");

    let sizes = [(1440.0, 900.0), (1024.0, 680.0)];
    let languages = [VisualLanguage::LiquidGlass, VisualLanguage::Professional];
    let modes = [ColorMode::Light, ColorMode::Dark];
    let views = [
        ("objects_browser", FixtureKind::Objects),
        ("connection_center", FixtureKind::ConnectionCenter),
        ("connection_editor", FixtureKind::ConnectionEditor),
        ("sql_workspace", FixtureKind::SqlWorkspace),
        ("query_builder", FixtureKind::QueryBuilder),
        ("data_grid_inspector", FixtureKind::DataGridInspector),
        ("table_triggers", FixtureKind::TableTriggers),
        ("er_diagram", FixtureKind::ErDiagram),
        ("redis_workbench", FixtureKind::RedisWorkbench),
        ("accounts", FixtureKind::Accounts),
        ("documents", FixtureKind::Documents),
        ("column_privileges", FixtureKind::ColumnPrivileges),
        ("indexes", FixtureKind::Indexes),
        ("aggregation", FixtureKind::Aggregation),
        ("assistant", FixtureKind::Assistant),
        ("plugins", FixtureKind::Plugins),
        ("settings", FixtureKind::Settings),
    ];

    for (width, height) in sizes {
        for language in languages {
            for mode in modes {
                let scene = Scene::new(language, mode).size(width, height).with(|s| s.density = Density::Compact);
                for (name, kind) in views {
                    suite.check(name, scene, move |window, cx| {
                        cx.new(|cx| ThopteraWorkspace::with_fixture(kind, window, cx))
                    });
                }
            }
        }
    }

    suite.finish();
}
