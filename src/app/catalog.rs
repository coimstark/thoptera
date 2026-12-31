//! What a database consists of, for the tools that look at more than one object: the search,
//! dependencies, the data dictionary and the diagnostics.

use std::sync::Arc;

use dbx_core::connection::AppState;
use dbx_core::db::{self, ObjectSourceKind};
use dbx_core::models::connection::{ConnectionConfig, DatabaseType};

use super::{list_foreign_keys, list_indexes, list_objects, list_places, list_tables, place_of};

/// Schemas that belong to the server and not to its users.
fn is_of_the_server(schema: &str) -> bool {
    let schema = schema.to_ascii_lowercase();
    matches!(
        schema.as_str(),
        "information_schema"
            | "pg_catalog"
            | "pg_toast"
            | "mysql"
            | "performance_schema"
            | "sys"
            | "system"
            | "syscat"
            | "sysibm"
            | "sysstat"
            | "ctxsys"
            | "mdsys"
            | "xdb"
            | "outln"
            | "dbsnmp"
            | "syspublic"
            | "syscad"
            | "guest"
            | "tibero"
            | "tibero1"
    ) || schema.starts_with("pg_temp")
        || schema.starts_with("db_")
}

/// A database and a schema in it, as the engine's functions want them.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    pub database: String,
    pub schema: String,
}

/// `place` with the schema that names without one belong to, if it has none.
pub async fn home_place(state: &Arc<AppState>, cfg: &ConnectionConfig, place: Place) -> Result<Place, String> {
    if !place.schema.is_empty() || matches!(cfg.db_type, DatabaseType::Sqlite | DatabaseType::Mysql) {
        return Ok(place);
    }
    let home = list_places(state, &cfg.id, cfg.db_type, &place.database, "").await?;
    Ok(Place { schema: home.schema, ..place })
}

/// The schema called `schema`, or every one that belongs to users when it is empty.
pub async fn places_to_read(
    state: &Arc<AppState>,
    cfg: &ConnectionConfig,
    database: &str,
    schema: &str,
) -> Result<Vec<Place>, String> {
    let place = |schema: String| {
        let (database, schema) = place_of(cfg.db_type, database.to_string(), schema);
        Place { database, schema }
    };
    let known = list_places(state, &cfg.id, cfg.db_type, database, schema).await?.schemas;
    if cfg.db_type == DatabaseType::Sqlite {
        return Ok(vec![Place { database: database.to_string(), schema: String::new() }]);
    }
    let schema = schema.trim();
    if !schema.is_empty() {
        let found = known.iter().find(|name| *name == schema);
        let found = found.or_else(|| known.iter().find(|name| name.eq_ignore_ascii_case(schema)));
        // Some servers list no schemas for accounts with few privileges.
        if found.is_none() && !known.is_empty() {
            return Err(format!("There is no schema {schema}."));
        }
        return Ok(vec![place(found.cloned().unwrap_or_else(|| schema.to_string()))]);
    }
    if known.is_empty() {
        return Ok(vec![place(String::new())]);
    }
    Ok(known.into_iter().filter(|name| !is_of_the_server(name)).map(place).collect())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogObject {
    pub name: String,
    /// As the server calls it, in capitals: `TABLE`, `VIEW`, `FUNCTION`, …
    pub kind: String,
    pub comment: String,
    pub signature: Option<String>,
    /// The table of a trigger.
    pub parent: Option<String>,
}

impl CatalogObject {
    pub fn is_table(&self) -> bool {
        self.kind.contains("TABLE")
    }

    pub fn is_relation(&self) -> bool {
        self.is_table() || self.kind.contains("VIEW")
    }

    /// The kind under which the engine gives the source, if this has one.
    pub fn source_kind(&self) -> Option<ObjectSourceKind> {
        Some(match self.kind.replace(' ', "_").as_str() {
            "VIEW" => ObjectSourceKind::View,
            "MATERIALIZED_VIEW" => ObjectSourceKind::MaterializedView,
            "PROCEDURE" => ObjectSourceKind::Procedure,
            "FUNCTION" => ObjectSourceKind::Function,
            "TRIGGER" => ObjectSourceKind::Trigger,
            "EVENT" => ObjectSourceKind::Event,
            "SEQUENCE" => ObjectSourceKind::Sequence,
            "SYNONYM" => ObjectSourceKind::Synonym,
            "PACKAGE" => ObjectSourceKind::Package,
            "PACKAGE_BODY" => ObjectSourceKind::PackageBody,
            "TYPE" => ObjectSourceKind::Type,
            "TYPE_BODY" => ObjectSourceKind::TypeBody,
            _ => return None,
        })
    }
}

/// Everything in a schema, tables first.
pub async fn read_objects(
    state: &Arc<AppState>,
    connection_id: &str,
    place: &Place,
) -> Result<Vec<CatalogObject>, String> {
    let (id, database, schema) = (connection_id.to_string(), place.database.clone(), place.schema.clone());
    let tables = list_tables(state.clone(), id.clone(), database.clone(), schema.clone()).await?;
    let mut objects: Vec<_> = tables
        .into_iter()
        .map(|table| CatalogObject {
            name: table.name,
            kind: table.table_type.to_uppercase(),
            comment: table.comment.unwrap_or_default(),
            ..Default::default()
        })
        .collect();
    let others = match list_objects(state.clone(), id, database, schema).await {
        Ok(others) => others,
        // An engine that only has tables says that it does not support this.
        Err(error) => {
            tracing::info!(%error, "only tables and views could be listed");
            Vec::new()
        }
    };
    for other in others {
        let other = CatalogObject {
            name: other.name,
            kind: other.object_type.to_uppercase(),
            comment: other.comment.unwrap_or_default(),
            signature: other.signature,
            parent: other.parent_name,
        };
        if !(other.is_relation() && objects.iter().any(|known| known.name == other.name)) {
            objects.push(other);
        }
    }
    Ok(objects)
}

/// The text of a view, routine, trigger, …
pub async fn read_source(
    state: &Arc<AppState>,
    connection_id: &str,
    place: &Place,
    object: &CatalogObject,
) -> Result<String, String> {
    let kind = object.source_kind().ok_or_else(|| format!("{} has no source text.", object.name))?;
    let source = dbx_core::schema::get_object_source_core(
        state,
        connection_id,
        &place.database,
        &place.schema,
        &object.name,
        kind,
        object.signature.as_deref(),
        object.parent.as_deref(),
    );
    Ok(source.await?.source)
}

/// The indexes and foreign keys of a table. What a server cannot tell is left out and named.
pub async fn read_keys(
    state: &Arc<AppState>,
    connection_id: &str,
    place: &Place,
    table: &str,
) -> (Vec<db::IndexInfo>, Vec<db::ForeignKeyInfo>, Vec<String>) {
    let args = || (state.clone(), connection_id.to_string(), place.database.clone(), place.schema.clone());
    let mut problems = Vec::new();
    let (state, id, database, schema) = args();
    let indexes = list_indexes(state, id, database, schema, table.into()).await.unwrap_or_else(|error| {
        problems.push(format!("Indexes of {table}: {error}"));
        Vec::new()
    });
    let (state, id, database, schema) = args();
    let keys = list_foreign_keys(state, id, database, schema, table.into()).await.unwrap_or_else(|error| {
        problems.push(format!("Foreign keys of {table}: {error}"));
        Vec::new()
    });
    (indexes, keys, problems)
}
