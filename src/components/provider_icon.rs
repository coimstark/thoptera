use dbx_types::models::connection::DatabaseType;
use gpui_kit::{img, prelude::FluentBuilder as _, svg};
use prism_ui::prelude::*;

use crate::assets::{database_icon_asset, provider_tile_color};

/// Renders the official full-color database provider logo (embedded SVG/PNG via
/// `ThopteraAssets` + `gpui_kit::img`) with optional connected indicator dot and
/// `IconTile` fallback when running under headless `AllAssets` test harnesses.
#[derive(IntoElement)]
pub struct ProviderIcon {
    db_type: DatabaseType,
    size: f32,
    monochrome_badge: bool,
    connected: bool,
    show_status_dot: bool,
}

impl ProviderIcon {
    pub fn new(db_type: DatabaseType) -> Self {
        Self { db_type, size: 16.0, monochrome_badge: false, connected: true, show_status_dot: false }
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn connected(mut self, connected: bool) -> Self {
        self.connected = connected;
        self
    }

    pub fn show_status_dot(mut self, show: bool) -> Self {
        self.show_status_dot = show;
        self
    }

    pub fn monochrome_badge(mut self, connected: bool) -> Self {
        self.monochrome_badge = true;
        self.connected = connected;
        self
    }
}

impl RenderOnce for ProviderIcon {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let dark = cx.prism().is_dark();
        let c = cx.prism().colors();
        let path = database_icon_asset(self.db_type, dark, self.monochrome_badge);
        let has_asset = matches!(cx.asset_source().load(path), Ok(Some(_)));

        if self.monochrome_badge {
            let tile_bg = provider_tile_color(self.db_type, self.connected);
            let inner = if has_asset && path.ends_with(".svg") {
                svg().path(path).size(px((self.size * 0.68).round())).text_color(c.on_accent.hsla()).into_any_element()
            } else {
                Icon::new(provider_fallback_icon(self.db_type))
                    .size((self.size * 0.64).round())
                    .color(c.on_accent)
                    .into_any_element()
            };
            return div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .size(px(self.size))
                .rounded(px((self.size * 0.25).round()))
                .bg(tile_bg.hsla())
                .child(inner)
                .into_any_element();
        }

        let core_icon = if has_asset && dark && dark_mark(self.db_type) {
            // Drawn for a white page: without one, most of the mark disappears on a dark window.
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .size(px(self.size))
                .rounded(px((self.size * 0.2).round()))
                .bg(c.on_accent.hsla())
                .when(!self.connected, |d| d.opacity(0.8))
                .child(img(path).size(px(self.size * 0.84)))
                .into_any_element()
        } else if has_asset {
            img(path)
                .flex_shrink_0()
                .size(px(self.size))
                .when(!self.connected, |d| d.opacity(if dark { 0.8 } else { 0.48 }))
                .into_any_element()
        } else {
            IconTile::new(provider_fallback_icon(self.db_type), provider_hue(self.db_type))
                .size(self.size)
                .into_any_element()
        };

        if self.show_status_dot && self.connected {
            let dot = (self.size * 0.34).clamp(5.0, 8.0);
            return div()
                .relative()
                .flex_shrink_0()
                .size(px(self.size))
                .child(core_icon)
                .child(
                    div()
                        .absolute()
                        .right(px(-1.0))
                        .bottom(px(-1.0))
                        .size(px(dot))
                        .rounded_full()
                        .bg(c.success.base.hsla())
                        .border_1()
                        .border_color(c.background.hsla()),
                )
                .into_any_element();
        }

        core_icon
    }
}

/// Provider marks that are hard to see on the dark window background: the main colours have a
/// contrast below 2:1, or below 3:1 in a mark made of thin lines (MySQL).
fn dark_mark(db_type: DatabaseType) -> bool {
    matches!(
        db_type,
        DatabaseType::Sqlite
            | DatabaseType::Mysql
            | DatabaseType::Easysearch
            | DatabaseType::Elasticsearch
            | DatabaseType::H2
            | DatabaseType::Iris
            | DatabaseType::Vastbase
            | DatabaseType::Dameng
    )
}

fn provider_fallback_icon(db_type: DatabaseType) -> IconName {
    match db_type {
        DatabaseType::Redis
        | DatabaseType::Etcd
        | DatabaseType::ZooKeeper
        | DatabaseType::Consul
        | DatabaseType::Nacos => IconName::KeyRound,
        DatabaseType::MongoDb | DatabaseType::CouchDb | DatabaseType::DynamoDb => IconName::Braces,
        DatabaseType::Elasticsearch | DatabaseType::Easysearch | DatabaseType::Meilisearch | DatabaseType::Solr => {
            IconName::Search
        }
        DatabaseType::Mqtt => IconName::Radio,
        DatabaseType::Qdrant | DatabaseType::Milvus | DatabaseType::Weaviate | DatabaseType::ChromaDb => {
            IconName::Sparkles
        }
        DatabaseType::Neo4j | DatabaseType::Nebula => IconName::Network,
        _ => IconName::Database,
    }
}

fn provider_hue(db_type: DatabaseType) -> f32 {
    match db_type {
        DatabaseType::Postgres | DatabaseType::OpenGauss | DatabaseType::Gaussdb => 235.0,
        DatabaseType::Mysql => 145.0,
        DatabaseType::Sqlite | DatabaseType::DuckDb => 205.0,
        DatabaseType::Redis | DatabaseType::Oracle => 18.0,
        DatabaseType::Tibero => 215.0,
        DatabaseType::MongoDb => 155.0,
        DatabaseType::SqlServer => 45.0,
        DatabaseType::ClickHouse | DatabaseType::Snowflake => 210.0,
        _ => 240.0,
    }
}
