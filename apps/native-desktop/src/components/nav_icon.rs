use gpui_kit::{img, prelude::FluentBuilder as _, svg};
use prism_ui::prelude::*;

/// What an icon means in Thoptera. The drawings are Microsoft Fluent UI System Icons,
/// vendored by `scripts/vendor-fluent-icons.py`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NavIconKind {
    // Main Toolbar (FB_)
    Connection,
    NewQuery,
    Table,
    View,
    Function,
    User,
    Others,
    Query,
    Backup,
    Transfer,
    Model,
    Monitor,
    Info,
    Ai,
    // Navigation & Object List (OV_)
    Folder,
    DbOpen,
    DbClosed,
    Schema,
    ObjTable,
    ObjView,
    ObjFunction,
    ObjQuery,
    ObjBackup,
    PrimaryKey,
    ForeignKey,
    RedisKey,
    Collection,
    VectorIndex,
    Topic,
    ObjUser,
    // Action / Bottom Bars (TB_)
    AddRow,
    DeleteRow,
    Refresh,
    Import,
    Export,
    Run,
    Stop,
    GridView,
    FormView,
    Ddl,
    Snippet,
}

impl NavIconKind {
    /// The Fluent UI System Icon for this meaning. Objects use the Color style where
    /// Fluent has one; actions and the remaining objects use a single tint.
    pub const fn art(self) -> NavArt {
        const fn color(path: &'static str) -> NavArt {
            NavArt { path, tint: None }
        }
        const fn tinted(path: &'static str, tint: Tint) -> NavArt {
            NavArt { path, tint: Some(tint) }
        }
        match self {
            NavIconKind::Connection => tinted("icons/fluent/plug_connected_add_20_filled.svg", Tint::Neutral),
            NavIconKind::NewQuery => color("icons/fluent/document_add_24_color.svg"),
            NavIconKind::Table => color("icons/fluent/table_24_color.svg"),
            NavIconKind::View => color("icons/fluent/content_view_24_color.svg"),
            NavIconKind::Function => tinted("icons/fluent/math_formula_24_filled.svg", Tint::Accent),
            NavIconKind::User => color("icons/fluent/person_24_color.svg"),
            NavIconKind::Others => color("icons/fluent/toolbox_24_color.svg"),
            NavIconKind::Query => color("icons/fluent/code_block_24_color.svg"),
            NavIconKind::Backup => color("icons/fluent/history_24_color.svg"),
            NavIconKind::Transfer => color("icons/fluent/arrow_sync_24_color.svg"),
            NavIconKind::Model => color("icons/fluent/org_24_color.svg"),
            NavIconKind::Monitor => color("icons/fluent/gauge_24_color.svg"),
            NavIconKind::Info => tinted("icons/fluent/info_24_regular.svg", Tint::Accent),
            NavIconKind::Ai => tinted("icons/fluent/sparkle_24_filled.svg", Tint::Accent),
            NavIconKind::Folder => tinted("icons/fluent/folder_20_filled.svg", Tint::Warning),
            NavIconKind::DbOpen => tinted("icons/fluent/database_20_filled.svg", Tint::Success),
            NavIconKind::DbClosed => tinted("icons/fluent/database_20_filled.svg", Tint::Neutral),
            NavIconKind::Schema => tinted("icons/fluent/layer_diagonal_20_filled.svg", Tint::Success),
            NavIconKind::ObjTable => color("icons/fluent/table_20_color.svg"),
            NavIconKind::ObjView => color("icons/fluent/content_view_20_color.svg"),
            NavIconKind::ObjFunction => tinted("icons/fluent/math_formula_20_filled.svg", Tint::Accent),
            NavIconKind::ObjQuery => color("icons/fluent/code_block_20_color.svg"),
            NavIconKind::ObjBackup => color("icons/fluent/history_20_color.svg"),
            NavIconKind::PrimaryKey => tinted("icons/fluent/key_20_filled.svg", Tint::Warning),
            NavIconKind::ForeignKey => color("icons/fluent/link_20_color.svg"),
            NavIconKind::RedisKey => tinted("icons/fluent/key_20_filled.svg", Tint::Danger),
            NavIconKind::Collection => tinted("icons/fluent/braces_20_filled.svg", Tint::Success),
            NavIconKind::VectorIndex => color("icons/fluent/data_scatter_20_color.svg"),
            NavIconKind::Topic => tinted("icons/fluent/channel_20_filled.svg", Tint::Accent),
            NavIconKind::ObjUser => color("icons/fluent/person_20_color.svg"),
            NavIconKind::AddRow => tinted("icons/fluent/add_20_regular.svg", Tint::Neutral),
            NavIconKind::DeleteRow => tinted("icons/fluent/subtract_20_regular.svg", Tint::Neutral),
            NavIconKind::Refresh => tinted("icons/fluent/arrow_clockwise_20_regular.svg", Tint::Neutral),
            NavIconKind::Import => tinted("icons/fluent/arrow_import_20_regular.svg", Tint::Success),
            NavIconKind::Export => tinted("icons/fluent/arrow_export_20_regular.svg", Tint::Warning),
            NavIconKind::Run => tinted("icons/fluent/play_20_filled.svg", Tint::Success),
            NavIconKind::Stop => tinted("icons/fluent/stop_20_filled.svg", Tint::Danger),
            NavIconKind::GridView => tinted("icons/fluent/table_20_regular.svg", Tint::Accent),
            NavIconKind::FormView => tinted("icons/fluent/form_20_regular.svg", Tint::Accent),
            NavIconKind::Ddl => tinted("icons/fluent/document_text_20_regular.svg", Tint::Accent),
            NavIconKind::Snippet => tinted("icons/fluent/braces_variable_20_regular.svg", Tint::Accent),
        }
    }
}

/// An embedded icon. Without a tint it is drawn with its own colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavArt {
    pub path: &'static str,
    pub tint: Option<Tint>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tint {
    Accent,
    Success,
    Warning,
    Danger,
    Neutral,
}

#[derive(IntoElement)]
pub struct NavIcon {
    kind: NavIconKind,
    size: f32,
    dimmed: bool,
}

impl NavIcon {
    pub fn new(kind: NavIconKind) -> Self {
        Self { kind, size: 16.0, dimmed: false }
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn dimmed(mut self, dimmed: bool) -> Self {
        self.dimmed = dimmed;
        self
    }
}

impl RenderOnce for NavIcon {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let NavArt { path, tint } = self.kind.art();
        let frame = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .size(px(self.size))
            .when(self.dimmed, |d| d.opacity(0.45));
        let Some(tint) = tint else {
            // `img` keeps gradients; `svg` would flatten the icon to one colour.
            return frame.child(img(path).size(px(self.size)));
        };
        let c = cx.prism().colors();
        let ink = match tint {
            Tint::Accent => c.accent,
            Tint::Success => c.success.base,
            Tint::Warning => c.warning.base,
            Tint::Danger => c.danger.base,
            Tint::Neutral => c.text_secondary,
        };
        frame.child(svg().path(path).size(px(self.size)).text_color(ink.hsla()))
    }
}

#[cfg(test)]
mod tests {
    use super::NavIconKind;
    use crate::assets::{ThopteraAssets, database_icon_asset};
    use dbx_types::models::connection::DatabaseType;
    use gpui_kit::AssetSource;

    #[test]
    fn all_icons_and_core_db_logos_are_embedded() {
        let kinds = [
            NavIconKind::Connection,
            NavIconKind::NewQuery,
            NavIconKind::Table,
            NavIconKind::View,
            NavIconKind::Function,
            NavIconKind::User,
            NavIconKind::Others,
            NavIconKind::Query,
            NavIconKind::Backup,
            NavIconKind::Transfer,
            NavIconKind::Model,
            NavIconKind::Monitor,
            NavIconKind::Info,
            NavIconKind::Ai,
            NavIconKind::Folder,
            NavIconKind::DbOpen,
            NavIconKind::DbClosed,
            NavIconKind::Schema,
            NavIconKind::ObjTable,
            NavIconKind::ObjView,
            NavIconKind::ObjFunction,
            NavIconKind::ObjQuery,
            NavIconKind::ObjBackup,
            NavIconKind::PrimaryKey,
            NavIconKind::ForeignKey,
            NavIconKind::RedisKey,
            NavIconKind::Collection,
            NavIconKind::VectorIndex,
            NavIconKind::Topic,
            NavIconKind::ObjUser,
            NavIconKind::AddRow,
            NavIconKind::DeleteRow,
            NavIconKind::Refresh,
            NavIconKind::Import,
            NavIconKind::Export,
            NavIconKind::Run,
            NavIconKind::Stop,
            NavIconKind::GridView,
            NavIconKind::FormView,
            NavIconKind::Ddl,
            NavIconKind::Snippet,
        ];
        for kind in kinds {
            let path = kind.art().path;
            let loaded = ThopteraAssets.load(path).expect("asset read");
            assert!(loaded.is_some(), "missing embedded icon: {path}");
        }
        for db in [
            DatabaseType::Postgres,
            DatabaseType::Mysql,
            DatabaseType::Sqlite,
            DatabaseType::Redis,
            DatabaseType::MongoDb,
        ] {
            let path = database_icon_asset(db, false, false);
            let loaded = ThopteraAssets.load(path).expect("db icon read");
            assert!(loaded.is_some(), "missing embedded db logo: {path}");
        }
    }
}
