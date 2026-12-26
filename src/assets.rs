use std::borrow::Cow;

use dbx_types::models::connection::DatabaseType;
use gpui_kit::{AssetSource, Result, SharedString, assets::AllAssets};
use prism_ui::tokens::Rgba;
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "assets"]
#[include = "icons/**"]
pub struct EmbeddedAssets;

/// The application's own icon, the same file that the packages install.
pub const APP_ICON: &str = "thoptera.png";

/// Thoptera's embedded icons over GPUI Kit's catalog.
///
/// PRISM and GPUI components ask for Lucide names. Those that have a Fluent substitute
/// get it here, so built-in controls match the rest of the interface.
#[derive(Clone, Copy, Debug, Default)]
pub struct ThopteraAssets;

impl AssetSource for ThopteraAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == APP_ICON {
            return Ok(Some(Cow::Borrowed(include_bytes!("../app-icon/thoptera-256.png"))));
        }
        if let Some(file) = EmbeddedAssets::get(path) {
            return Ok(Some(file.data));
        }
        if let Some(name) = path.strip_prefix("icons/")
            && let Some(file) = EmbeddedAssets::get(&format!("icons/fluent/lucide/{name}"))
        {
            return Ok(Some(file.data));
        }
        AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut items: Vec<SharedString> = EmbeddedAssets::iter()
            .filter(|name| name.starts_with(path))
            .map(|name| SharedString::from(name.into_owned()))
            .collect();
        if let Ok(mut base) = AllAssets.list(path) {
            items.append(&mut base);
        }
        Ok(items)
    }
}

/// Resolves the database provider asset path under `icons/database/...`.
///
/// Mirrors DBX's `databaseIconAssets.ts` and `icons/database/sidebar/README.md`.
pub fn database_icon_asset(db_type: DatabaseType, dark_mode: bool, monochrome: bool) -> &'static str {
    let key_owned = db_type_slug(db_type);
    let key = key_owned.as_str();
    if monochrome && let Some(path) = sidebar_monochrome_svg(key) {
        return path;
    }
    if key == "uxdb" && dark_mode {
        return "icons/database/uxdb-dark.svg";
    }
    match key {
        "mysql" => "icons/database/mysql.svg",
        "postgres" | "postgresql" => "icons/database/postgres.svg",
        "cloudberry" => "icons/database/cloudberry.svg",
        "opentenbase" => "icons/database/opentenbase.svg",
        "sqlite" | "sqlite_worker" => "icons/database/sqlite.svg",
        "rqlite" => "icons/database/rqlite.png",
        "turso" => "icons/database/turso.png",
        "cloudflare_d1" => "icons/database/cloudflare-d1.svg",
        "redis" => "icons/database/redis.svg",
        "valkey" => "icons/database/valkey.svg",
        "mongodb" | "mongodb_legacy" => "icons/database/mongodb.svg",
        "dynamodb" => "icons/database/dynamodb.svg",
        "clickhouse" => "icons/database/clickhouse.svg",
        "duckdb" => "icons/database/duckdb.svg",
        "mariadb" => "icons/database/mariadb.svg",
        "tidb" => "icons/database/tidb.svg",
        "elasticsearch" => "icons/database/elasticsearch.svg",
        "easysearch" => "icons/database/easysearch.svg",
        "meilisearch" => "icons/database/meilisearch.svg",
        "solr" => "icons/database/solr.svg",
        "couchdb" => "icons/database/couchdb.svg",
        "oracle" | "oracle_10g" | "oracle_legacy" | "oci" => "icons/database/oracle.svg",
        "tibero" => "icons/database/tibero.svg",
        "sqlserver" | "sqlserver_legacy" => "icons/database/sqlserver.svg",
        "access" => "icons/database/access.png",
        "oceanbase" | "oceanbase_oracle" => "icons/database/oceanbase.svg",
        "opengauss" => "icons/database/opengauss.svg",
        "gaussdb" => "icons/database/gaussdb.svg",
        "questdb" => "icons/database/questdb.svg",
        "kwdb" => "icons/database/kwdb.svg",
        "kingbase" => "icons/database/kingbase.svg",
        "highgo" => "icons/database/highgo.png",
        "uxdb" => "icons/database/uxdb.svg",
        "goldendb" => "icons/database/goldendb.png",
        "databend" => "icons/database/databend.svg",
        "vastbase" => "icons/database/vastbase.svg",
        "yashandb" => "icons/database/yashandb.png",
        "snowflake" => "icons/database/snowflake.svg",
        "h2" | "h2_legacy" | "h2_v1" | "h2_v2" | "h2_v3" | "h2_custom" => "icons/database/h2.svg",
        "dm" | "dameng" => "icons/database/dm.svg",
        "presto" | "prestosql" => "icons/database/presto.svg",
        "hive" | "argo" => "icons/database/hive.svg",
        "transwarp" | "transwarp_inceptor" => "icons/database/transwarp-inceptor.png",
        "kyuubi" => "icons/database/kyuubi.png",
        "impala" => "icons/database/impala.svg",
        "hbase" => "icons/database/hbase.svg",
        "phoenix" => "icons/database/phoenix.svg",
        "spark" => "icons/database/spark-logo.png",
        "apache_kylin" | "kylin" => "icons/database/apache_kylin.svg",
        "apache_ignite" | "ignite" | "ignite3" => "icons/database/apache_ignite.svg",
        "sundb" => "icons/database/sundb.svg",
        "trino" => "icons/database/trino.svg",
        "cockroachdb" => "icons/database/cockroachdb.svg",
        "db2" => "icons/database/db2.svg",
        "dremio" => "icons/database/dremio.svg",
        "bigquery" => "icons/database/bigquery.svg",
        "spanner" => "icons/database/spanner.svg",
        "cassandra" => "icons/database/cassandra.svg",
        "doris" => "icons/database/doris.svg",
        "manticoresearch" => "icons/database/manticoresearch.png",
        "selectdb" => "icons/database/selectdb.svg",
        "tdengine" => "icons/database/tdengine.svg",
        "starrocks" => "icons/database/starrocks.svg",
        "redshift" => "icons/database/redshift.svg",
        "neo4j" => "icons/database/neo4j.svg",
        "nebula" | "nebula_v3" => "icons/database/nebula.png",
        "informix" => "icons/database/informix.svg",
        "databricks" => "icons/database/databricks.svg",
        "saphana" => "icons/database/saphana.svg",
        "teradata" => "icons/database/teradata.svg",
        "vertica" => "icons/database/vertica.webp",
        "firebird" => "icons/database/firebird.svg",
        "exasol" => "icons/database/exasol.svg",
        "gbase" | "gbase8a" | "gbase8c" | "gbase8s" => "icons/database/gbase.png",
        "tdsql" => "icons/database/tdsql.svg",
        "polardb" => "icons/database/polardb.webp",
        "greatsql" => "icons/database/greatsql.webp",
        "xugu" => "icons/database/xugu.png",
        "iotdb" => "icons/database/iotdb.svg",
        "etcd" | "etcd2" | "etcd_v2" => "icons/database/etcd.svg",
        "qdrant" => "icons/database/qdrant.svg",
        "milvus" => "icons/database/milvus.png",
        "weaviate" => "icons/database/weaviate.svg",
        "chromadb" => "icons/database/chromadb.svg",
        "mq" | "pulsar" => "icons/database/pulsar.svg",
        "kafka" => "icons/database/kafka.svg",
        "rocketmq" => "icons/database/rocketmq.svg",
        "rabbitmq" => "icons/database/rabbitmq.svg",
        "nacos" => "icons/database/nacos.png",
        "consul" => "icons/database/consul.svg",
        "iris" | "cache" => "icons/database/iris.svg",
        "influxdb" | "influxdb3" => "icons/database/influxdb.svg",
        "victoriametrics" => "icons/database/victoriametrics.png",
        "zookeeper" => "icons/database/zookeeper.svg",
        "oscar" => "icons/database/oscar.png",
        "jdbc" | "jdbcx" => "icons/database/jdbcx.svg",
        "mqtt" => "icons/database/mqtt.svg",
        "dolt" => "icons/database/dolt.svg",
        "salesforce" => "icons/database/salesforce.svg",
        // No mark of its own: `ProviderIcon` draws the general database icon.
        _ => "",
    }
}

fn sidebar_monochrome_svg(key: &str) -> Option<&'static str> {
    Some(match key {
        "access" => "icons/database/sidebar/access.svg",
        "bigquery" => "icons/database/sidebar/bigquery.svg",
        "cassandra" => "icons/database/sidebar/cassandra.svg",
        "chromadb" => "icons/database/sidebar/chromadb.svg",
        "clickhouse" => "icons/database/sidebar/clickhouse.svg",
        "cockroachdb" => "icons/database/sidebar/cockroachdb.svg",
        "couchdb" => "icons/database/sidebar/couchdb.svg",
        "databricks" => "icons/database/sidebar/databricks.svg",
        "db2" => "icons/database/sidebar/db2.svg",
        "dm" | "dameng" => "icons/database/sidebar/dm.svg",
        "doris" => "icons/database/sidebar/doris.svg",
        "duckdb" => "icons/database/sidebar/duckdb.svg",
        "dynamodb" => "icons/database/sidebar/dynamodb.svg",
        "elasticsearch" => "icons/database/sidebar/elasticsearch.svg",
        "gaussdb" => "icons/database/sidebar/gaussdb.svg",
        "gbase" | "gbase8a" | "gbase8c" | "gbase8s" => "icons/database/sidebar/gbase.svg",
        "h2" => "icons/database/sidebar/h2.svg",
        "highgo" => "icons/database/sidebar/highgo.svg",
        "hive" | "argo" => "icons/database/sidebar/hive.svg",
        "influxdb" | "influxdb3" => "icons/database/sidebar/influxdb.svg",
        "kafka" => "icons/database/sidebar/kafka.svg",
        "kingbase" => "icons/database/sidebar/kingbase.svg",
        "mariadb" => "icons/database/sidebar/mariadb.svg",
        "meilisearch" => "icons/database/sidebar/meilisearch.svg",
        "mongodb" | "mongodb_legacy" => "icons/database/sidebar/mongodb.svg",
        "mysql" => "icons/database/sidebar/mysql.svg",
        "nebula" | "nebula_v3" => "icons/database/sidebar/nebula.svg",
        "neo4j" => "icons/database/sidebar/neo4j.svg",
        "oceanbase" | "oceanbase_oracle" => "icons/database/sidebar/oceanbase.svg",
        "opengauss" => "icons/database/sidebar/opengauss.svg",
        "oracle" | "oracle_10g" | "oracle_legacy" | "oci" => "icons/database/sidebar/oracle.svg",
        "tibero" => "icons/database/sidebar/tibero.svg",
        "postgres" | "postgresql" => "icons/database/sidebar/postgres.svg",
        "mq" | "pulsar" => "icons/database/sidebar/pulsar.svg",
        "qdrant" => "icons/database/sidebar/qdrant.svg",
        "rabbitmq" => "icons/database/sidebar/rabbitmq.svg",
        "redis" => "icons/database/sidebar/redis.svg",
        "redshift" => "icons/database/sidebar/redshift.svg",
        "rocketmq" => "icons/database/sidebar/rocketmq.svg",
        "snowflake" => "icons/database/sidebar/snowflake.svg",
        "spanner" => "icons/database/sidebar/spanner.svg",
        "sqlite" | "sqlite_worker" => "icons/database/sidebar/sqlite.svg",
        "sqlserver" | "sqlserver_legacy" => "icons/database/sidebar/sqlserver.svg",
        "starrocks" => "icons/database/sidebar/starrocks.svg",
        "tdengine" => "icons/database/sidebar/tdengine.svg",
        "tidb" => "icons/database/sidebar/tidb.svg",
        "trino" => "icons/database/sidebar/trino.svg",
        "valkey" => "icons/database/sidebar/valkey.svg",
        "vertica" => "icons/database/sidebar/vertica.svg",
        _ => return None,
    })
}

/// Brand tile tint for connected sidebar badges (from DBX `sidebar/README.md`).
pub fn provider_tile_color(db_type: DatabaseType, connected: bool) -> Rgba {
    if !connected {
        return Rgba::hex(0x525760);
    }
    let key_owned = db_type_slug(db_type);
    match key_owned.as_str() {
        "mysql" => Rgba::hex(0x167D35),
        "postgres" | "postgresql" => Rgba::hex(0x3D6087),
        "sqlite" | "sqlite_worker" => Rgba::hex(0x24566B),
        "redis" | "valkey" => Rgba::hex(0x983D48),
        "mongodb" | "mongodb_legacy" => Rgba::hex(0x286746),
        "mariadb" => Rgba::hex(0x6B617C),
        "oracle" | "oracle_10g" | "oracle_legacy" | "oci" => Rgba::hex(0xC92A42),
        "tibero" => Rgba::hex(0x1D63D8),
        "sqlserver" | "sqlserver_legacy" => Rgba::hex(0x9A5B0B),
        "snowflake" => Rgba::hex(0x1E6985),
        "clickhouse" => Rgba::hex(0x8E6404),
        "duckdb" => Rgba::hex(0x8A6300),
        "elasticsearch" | "easysearch" => Rgba::hex(0x186978),
        "kafka" | "pulsar" | "mq" | "rabbitmq" | "rocketmq" | "mqtt" => Rgba::hex(0x4A5568),
        "qdrant" | "milvus" | "weaviate" | "chromadb" => Rgba::hex(0x6D48A5),
        _ => Rgba::hex(0x35649B),
    }
}

pub fn db_type_slug(db_type: DatabaseType) -> String {
    db_type.as_str().to_ascii_lowercase().replace('-', "_")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GPUI draws an SVG as wide as its box and lets the height follow, so a mark that is
    /// taller than wide would leave its tile.
    #[test]
    fn provider_marks_fit_their_tile() {
        let marks = EmbeddedAssets::iter().filter(|path| path.starts_with("icons/database/") && path.ends_with(".svg"));
        let mut checked = 0;
        for path in marks {
            let file = EmbeddedAssets::get(&path).expect("listed asset");
            let text = String::from_utf8_lossy(&file.data).into_owned();
            let Some((view_box, _)) = text.split_once("viewBox=\"").and_then(|(_, rest)| rest.split_once('"')) else {
                continue;
            };
            let numbers: Vec<f32> = view_box.split([' ', ',']).filter_map(|n| n.parse().ok()).collect();
            assert!(numbers[3] <= numbers[2] * 1.02, "{path}: {view_box}");
            checked += 1;
        }
        assert!(checked > 40, "{checked}");
    }
}
