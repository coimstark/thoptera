use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use dbx_core::connection::AppState;
use dbx_core::data_compare::{
    DataCompareFromTablesOptions, DataCompareFromTablesPreparation, DataComparePreparation,
    DataComparePreparationOptions, prepare_data_compare, prepare_data_compare_from_tables,
};
use dbx_core::db;
use dbx_core::docs::annotations::AnnotationFile;
use dbx_core::docs::{CollectOptions, collect_snapshot, to_dbml, to_standalone_html};
use dbx_core::query::SchemaDiffDeployResult;
use dbx_core::schema::table_triggers;
use dbx_core::types::TableTrigger;
use dbx_sql::db_admin_sql::{
    CopyTableDataSqlOptions, DuplicateTableColumnComment, DuplicateTableStructureSqlOptions, build_copy_table_data_sql,
    build_duplicate_table_structure_sql,
};
use dbx_sql::schema_diff::{
    SchemaDiffPreparation, SchemaDiffPreparationOptions, TableSchemaDetail, prepare_schema_diff,
};
use dbx_sql::sql_dialect::DialectKind;
use dbx_sql::table_structure_sql::TriggerChange;
use dbx_types::models::connection::{ConnectionConfig, DatabaseType};
use tokio_util::sync::CancellationToken;

use super::execute_sql;
use crate::features::objects::{ObjectDetailItem, object_schema};

/// A statement that changes one database object.
#[derive(Clone, Debug)]
pub struct ObjectStatement {
    schema: String,
    /// The table it changes, or `None` for other objects.
    table: Option<String>,
    pub sql: String,
}

impl ObjectStatement {
    pub fn new(db_type: DatabaseType, item: &ObjectDetailItem, sql: String) -> Self {
        Self {
            schema: object_schema(db_type, item).unwrap_or_default(),
            table: item.is_table().then(|| item.name.clone()),
            sql,
        }
    }
}

/// Runs the statements together: views and routines first, which may use the tables, then the tables,
/// those that refer to others before those they refer to.
pub async fn change_objects(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    statements: Vec<ObjectStatement>,
) -> Result<(), String> {
    let count = statements.len();
    let mut ordered = Vec::with_capacity(count);
    let mut tables: BTreeMap<String, HashMap<String, String>> = BTreeMap::new();
    for ObjectStatement { schema, table, sql } in statements {
        match table {
            Some(table) => drop(tables.entry(schema).or_default().insert(table, sql)),
            None => ordered.push(sql),
        }
    }
    for (schema, mut by_name) in tables {
        let mut names: Vec<String> = by_name.keys().cloned().collect();
        names.sort();
        let sorted =
            dbx_core::transfer::sort_tables_by_fk_dependency(&state, &connection_id, &database, &schema, &names, false)
                .await?;
        ordered.extend(sorted.iter().filter_map(|name| by_name.remove(name)));
    }
    if ordered.len() != count {
        return Err(format!("Nothing was changed: {count} objects were chosen, but {} were found.", ordered.len()));
    }
    super::apply_dml_statements(state, connection_id, database, ordered).await.map(drop).map_err(|error| {
        if count == 1 {
            return error;
        }
        format!("{error}\n\nOther objects may have been changed before this failure. The list shows what is there now.")
    })
}

pub async fn list_schemas(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
) -> Result<Vec<String>, String> {
    dbx_core::schema::list_schemas_core(&state, &connection_id, &database).await
}

pub async fn list_tables(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: String,
) -> Result<Vec<db::TableInfo>, String> {
    dbx_core::schema::list_tables_core(&state, &connection_id, &database, &schema, None, None, None, None, None).await
}

pub async fn list_objects(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: String,
) -> Result<Vec<db::ObjectInfo>, String> {
    dbx_core::schema::list_objects_core(&state, &connection_id, &database, &schema, None, None, None, None, None).await
}

pub async fn get_columns(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: String,
    table: String,
) -> Result<Vec<db::ColumnInfo>, String> {
    dbx_core::schema::get_columns_core(&state, &connection_id, &database, &schema, &table).await
}

/// The columns of every table, and what could not be read: such a table has no columns here.
pub async fn get_all_columns(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: String,
) -> Result<(HashMap<String, Vec<db::ColumnInfo>>, Vec<String>), String> {
    let tables = dbx_core::schema::get_all_columns_core(&state, &connection_id, &database, &schema).await?;
    let problems =
        tables.iter().filter_map(|t| t.error.as_ref().map(|error| format!("{}: {error}", t.table_name))).collect();
    Ok((tables.into_iter().map(|t| (t.table_name, t.columns)).collect(), problems))
}

/// The structure of one table. `problems` names every part that could not be read, so that
/// an empty list is not mistaken for "there are none".
#[derive(Default)]
pub struct TableStructure {
    pub columns: Vec<db::ColumnInfo>,
    pub indexes: Vec<db::IndexInfo>,
    pub foreign_keys: Vec<db::ForeignKeyInfo>,
    pub triggers: Vec<TableTrigger>,
    pub constraints: Vec<db::ConstraintInfo>,
    pub ddl: String,
    pub problems: Vec<String>,
}

pub async fn load_table_structure(
    state: Arc<AppState>,
    conn: String,
    db: String,
    schema: String,
    table: String,
) -> Result<TableStructure, String> {
    fn part<T: Default>(name: &str, result: Result<T, String>, problems: &mut Vec<String>) -> T {
        result.unwrap_or_else(|error| {
            problems.push(format!("{name}: {error}"));
            T::default()
        })
    }
    let mut problems = Vec::new();
    let columns = dbx_core::schema::get_columns_core(&state, &conn, &db, &schema, &table).await?;
    let indexes = dbx_core::schema::list_indexes_core(&state, &conn, &db, &schema, &table).await;
    let indexes = part("indexes", indexes, &mut problems);
    let keys = dbx_core::schema::list_foreign_keys_core(&state, &conn, &db, &schema, &table).await;
    let foreign_keys = part("foreign keys", keys, &mut problems);
    let triggers = table_triggers::list_table_triggers_core(&state, &conn, &db, &schema, &table).await;
    let triggers = part("triggers", triggers, &mut problems);
    let constraints = dbx_core::schema::list_constraints_core(&state, &conn, &db, &schema, &table).await;
    let constraints = part("constraints", constraints, &mut problems);
    let ddl = dbx_core::schema::get_table_ddl_core(&state, &conn, &db, &schema, &table, None).await;
    let ddl = part("DDL", ddl, &mut problems);
    Ok(TableStructure { columns, indexes, foreign_keys, triggers, constraints, ddl, problems })
}

/// What the table designer runs.
#[derive(Clone, Default)]
pub struct StructureChanges {
    /// Run together, in one transaction where the database has one for DDL.
    pub statements: Vec<String>,
    /// Triggers that `statements` drop, change or create again. They must still be as they were loaded.
    pub expected_triggers: Vec<TableTrigger>,
    /// Triggers that the engine replaces one by one, afterwards.
    pub replaced_triggers: Vec<TriggerChange>,
}

pub async fn apply_structure_changes(
    state: Arc<AppState>,
    conn: String,
    db: String,
    schema: String,
    table: String,
    changes: StructureChanges,
) -> Result<(), String> {
    if !changes.expected_triggers.is_empty() {
        let now = table_triggers::list_table_triggers_core(&state, &conn, &db, &schema, &table).await?;
        if let Some(gone) = changes
            .expected_triggers
            .iter()
            .find(|trigger| !now.iter().any(|now| now.is_same_apart_from_order(trigger)))
        {
            return Err(format!(
                "Nothing was changed: trigger \"{}\" is no longer as it was loaded. Load the table again.",
                gone.name
            ));
        }
    }
    super::apply_dml_statements(state.clone(), conn.clone(), db.clone(), changes.statements).await?;
    for change in &changes.replaced_triggers {
        table_triggers::change_table_trigger_core(&state, &conn, &db, &schema, &table, change).await?;
    }
    Ok(())
}

/// Whether a copy of the table can receive the values of this column.
fn takes_copied_values(db_type: DatabaseType, column: &db::ColumnInfo) -> bool {
    let extra = column.extra.as_deref().unwrap_or("").to_lowercase();
    match db_type {
        // DEFAULT_GENERATED marks an ordinary column with an expression as its default.
        DatabaseType::Mysql => {
            let generated = ["virtual generated", "stored generated", "persistent generated", "generated always as"];
            !generated.iter().any(|kind| extra.contains(kind))
        }
        DatabaseType::Postgres => !extra.contains("generated always as ("),
        DatabaseType::SqlServer => {
            let data_type = column.data_type.trim().to_lowercase();
            !extra.contains("computed") && !data_type.starts_with("timestamp") && !data_type.starts_with("rowversion")
        }
        _ => !extra.contains("computed") && (!extra.contains("generated") || extra.contains("identity")),
    }
}

/// Creates `target` with the columns of `source`, and with its rows if `with_data`.
///
/// Engines that commit each DDL statement keep the new table when copying the rows fails.
pub async fn duplicate_table(
    state: Arc<AppState>,
    cfg: ConnectionConfig,
    database: String,
    schema: Option<String>,
    source: String,
    target: String,
    with_data: bool,
) -> Result<(), String> {
    let in_schema = schema.clone().unwrap_or_default();
    let columns = get_columns(state.clone(), cfg.id.clone(), database.clone(), in_schema, source.clone()).await?;
    if columns.is_empty() {
        return Err(format!("The columns of {source} could not be read."));
    }
    let structure = build_duplicate_table_structure_sql(DuplicateTableStructureSqlOptions {
        database_type: Some(cfg.db_type),
        schema: schema.clone(),
        source_name: source.clone(),
        target_name: target.clone(),
        table_comment: None,
        column_comments: columns
            .iter()
            .filter_map(|c| Some(DuplicateTableColumnComment { name: c.name.clone(), comment: c.comment.clone()? }))
            .collect(),
        primary_key_columns: columns.iter().filter(|c| c.is_primary_key).map(|c| c.name.clone()).collect(),
        primary_key_constraint_name: None,
        identifier_quote: None,
    });
    let mut statements = dbx_sql::sql::split_sql_statements(&structure);
    if with_data {
        let copied: Vec<_> = columns.iter().filter(|c| takes_copied_values(cfg.db_type, c)).collect();
        let identity = copied.iter().any(|c| c.extra.as_deref().unwrap_or("").to_lowercase().contains("identity"));
        let data = build_copy_table_data_sql(CopyTableDataSqlOptions {
            database_type: Some(cfg.db_type),
            schema,
            source_name: source,
            target_name: target,
            columns: Some(copied.iter().map(|c| c.name.clone()).collect()),
            postgres_overriding_system_value: identity,
            sqlserver_identity_insert: identity,
            dameng_identity_insert: identity,
            normalize_new_target_name: true,
            identifier_quote: None,
        });
        statements.extend(dbx_sql::sql::split_sql_statements(&data));
    }
    super::apply_dml_statements(state, cfg.id, database, statements).await.map(|_| ())
}

/// The schema that names without one belong to: the chosen one, or on Oracle and Tibero, where a
/// schema is a user, the one of the login. `None` where the engine has no such rule.
pub fn home_schema<'a>(cfg: &ConnectionConfig, schemas: &'a [String]) -> Option<&'a String> {
    let users = matches!(
        cfg.db_type,
        DatabaseType::Oracle | DatabaseType::OceanbaseOracle | DatabaseType::Dameng | DatabaseType::Tibero
    );
    let chosen = cfg.default_schema.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let name = chosen.or(users.then_some(cfg.username.trim()))?;
    schemas.iter().find(|s| *s == name).or_else(|| schemas.iter().find(|s| s.eq_ignore_ascii_case(name)))
}

/// The schema to begin with: the one that names without a schema belong to, as far as that is known.
pub fn first_schema<'a>(cfg: Option<&ConnectionConfig>, schemas: &'a [String]) -> Option<&'a String> {
    let usual = || ["public", "dbo"].iter().find_map(|name| schemas.iter().find(|s| s == name));
    cfg.and_then(|cfg| home_schema(cfg, schemas)).or_else(usual).or(schemas.first())
}

/// The schema that a connection stands for in a comparison.
async fn compared_schema(state: &AppState, cfg: &ConnectionConfig, database: &str) -> Result<String, String> {
    if let Some(schema) = cfg.default_schema.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(schema.to_string());
    }
    let schemas = dbx_core::schema::list_schemas_core(state, &cfg.id, database).await?;
    let usual = ["public", "dbo", database, cfg.username.as_str()];
    let usual = || usual.iter().find_map(|name| schemas.iter().find(|s| s.eq_ignore_ascii_case(name)));
    let found = home_schema(cfg, &schemas).or_else(usual);
    match (found, schemas.as_slice()) {
        (Some(schema), _) => Ok(schema.clone()),
        (None, []) => Ok(String::new()),
        (None, [only]) => Ok(only.clone()),
        _ => Err(format!("{} has several schemas. Set the default schema of the connection to choose one.", cfg.name)),
    }
}

/// Compares two structures: tables, indexes, foreign keys, triggers and views.
///
/// Whatever could not be read would look like a difference and end up in the script, so the
/// first failure ends the comparison.
pub async fn compare_schemas(
    state: Arc<AppState>,
    source: ConnectionConfig,
    target: ConnectionConfig,
) -> Result<SchemaDiffPreparation, String> {
    let is_view = |table: &db::TableInfo| table.table_type.to_uppercase().contains("VIEW");
    let mut sides = Vec::new();
    for cfg in [&source, &target] {
        let database = cfg.database.clone().unwrap_or_else(|| "main".into());
        let schema = compared_schema(&state, cfg, &database).await?;
        let tables = list_tables(state.clone(), cfg.id.clone(), database.clone(), schema.clone()).await?;
        sides.push((cfg, database, schema, tables));
    }
    let mut details = Vec::new();
    for (ix, (cfg, database, schema, tables)) in sides.iter().enumerate() {
        let other = &sides[1 - ix].3;
        let mut side = Vec::new();
        for table in tables {
            let name = &table.name;
            let failed = |error: String| format!("{}, {name}: {error}", cfg.name);
            let mut detail = TableSchemaDetail {
                name: name.clone(),
                columns: Vec::new(),
                indexes: Vec::new(),
                foreign_keys: Vec::new(),
                triggers: Vec::new(),
                ddl: None,
            };
            if !is_view(table) {
                let (state, id) = (state.as_ref(), &cfg.id);
                use dbx_core::schema as s;
                detail.columns = s::get_columns_core(state, id, database, schema, name).await.map_err(failed)?;
                detail.indexes = s::list_indexes_core(state, id, database, schema, name).await.map_err(failed)?;
                detail.foreign_keys =
                    s::list_foreign_keys_core(state, id, database, schema, name).await.map_err(failed)?;
                detail.triggers = s::list_triggers_core(state, id, database, schema, name).await.map_err(failed)?;
            }
            // Views are compared by their text. A table needs it only to be created on the other side.
            if is_view(table) || !other.iter().any(|t| t.name == *name) {
                let kind = is_view(table).then_some(db::ObjectSourceKind::View);
                let ddl = dbx_core::schema::get_table_ddl_core(&state, &cfg.id, database, schema, name, kind).await;
                detail.ddl = Some(ddl.map_err(failed)?);
            }
            side.push(detail);
        }
        details.push(side);
    }
    let target_details = details.pop().unwrap_or_default();
    let source_details = details.pop().unwrap_or_default();
    let (_, _, target_schema, target_tables) = sides.pop().ok_or("no target")?;
    let (_, _, _, source_tables) = sides.pop().ok_or("no source")?;
    // SQLite calls its one schema "main", which its CREATE INDEX does not accept before a table.
    let qualify = !target_schema.is_empty() && target.db_type != DatabaseType::Sqlite;
    Ok(prepare_schema_diff(SchemaDiffPreparationOptions {
        source_tables,
        target_tables,
        source_details,
        target_details,
        database_type: target.db_type,
        target_schema: qualify.then_some(target_schema),
        source_dialect: Some(DialectKind::from_database_type(source.db_type)),
        target_dialect: Some(DialectKind::from_database_type(target.db_type)),
        compare_charset: true,
        enable_rollback: true,
        ..SchemaDiffPreparationOptions::default()
    }))
}

/// Where the names in a statement can belong.
pub struct Places {
    /// Schemas, or databases where a statement reaches those.
    pub schemas: Vec<String>,
    /// The one that names without a schema belong to.
    pub schema: String,
    /// The server is MariaDB and not MySQL.
    pub mariadb: bool,
}

/// Here a statement reaches the tables of every database of the server, and there are no schemas.
fn by_database(db_type: DatabaseType) -> bool {
    matches!(db_type, DatabaseType::Mysql | DatabaseType::Goldendb | DatabaseType::StarRocks | DatabaseType::Doris)
}

/// The database and schema that `schema` of [`Places`] stands for.
pub fn place_of(db_type: DatabaseType, database: String, schema: String) -> (String, String) {
    if by_database(db_type) { (schema, String::new()) } else { (database, schema) }
}

/// Finds the schema `wanted`, or the usual one if there is none of that name.
pub async fn list_places(
    state: &Arc<AppState>,
    connection_id: &str,
    db_type: DatabaseType,
    database: &str,
    wanted: &str,
) -> Result<Places, String> {
    let by_database = by_database(db_type);
    let schemas: Vec<String> = if db_type == DatabaseType::Sqlite {
        // The engine lists none, but a statement can name it.
        vec!["main".into()]
    } else if by_database {
        let databases = dbx_core::schema::list_databases_core(state, connection_id).await?;
        databases.into_iter().map(|database| database.name).collect()
    } else {
        list_schemas(state.clone(), connection_id.into(), database.into()).await?
    };
    let known = |name: &str| schemas.iter().find(|schema| *schema == name);
    let cfg = state.configs.read().await.get(connection_id).cloned();
    let schema = known(wanted)
        .or_else(|| if by_database { known(database) } else { first_schema(cfg.as_ref(), &schemas) })
        .or(schemas.first())
        .cloned();
    let mariadb = db_type == DatabaseType::Mysql && {
        let (state, id, database) = (state.clone(), connection_id.to_string(), database.to_string());
        let version = execute_sql(state, id, database, None, "SELECT VERSION()".into(), None, CancellationToken::new());
        // Without an answer it is what it was connected as.
        let version =
            version.await.ok().and_then(|version| version.rows.first()?.first()?.as_str().map(str::to_lowercase));
        version.is_some_and(|version| version.contains("mariadb"))
    };
    Ok(Places { schemas, schema: schema.unwrap_or_else(|| wanted.into()), mariadb })
}

/// Something that a statement can name, for the suggestions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NamedObject {
    pub name: String,
    pub kind: String,
    pub comment: String,
}

/// A column, for the suggestions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NamedColumn {
    pub name: String,
    pub kind: String,
    pub primary: bool,
    /// It takes no `NULL`.
    pub required: bool,
    /// The database gives the value itself.
    pub generated: bool,
    pub comment: String,
}

impl From<db::ColumnInfo> for NamedColumn {
    fn from(column: db::ColumnInfo) -> Self {
        let extra = column.extra.unwrap_or_default().to_lowercase();
        let default = column.column_default.unwrap_or_default().to_lowercase();
        let generated = ["auto_increment", "autoincrement", "identity", "generated", "computed", "virtual", "stored"]
            .iter()
            .any(|word| extra.contains(word))
            || default.starts_with("nextval(");
        Self {
            name: column.name,
            kind: column.data_type,
            primary: column.is_primary_key,
            required: !column.is_nullable,
            generated,
            comment: column.comment.unwrap_or_default(),
        }
    }
}

/// Everything in a schema that a statement can name.
pub async fn list_completion_names(
    state: Arc<AppState>,
    connection_id: String,
    db_type: DatabaseType,
    database: String,
    schema: String,
) -> Result<Vec<NamedObject>, String> {
    let (database, schema) = place_of(db_type, database, schema);
    let tables = list_tables(state.clone(), connection_id.clone(), database.clone(), schema.clone()).await?;
    let table = |table: db::TableInfo| NamedObject {
        name: table.name,
        kind: table.table_type,
        comment: table.comment.unwrap_or_default(),
    };
    let mut names: Vec<_> = tables.into_iter().map(table).collect();
    // Tables matter most, and not every server tells about the others.
    match dbx_core::schema::list_completion_objects_core(&state, &connection_id, &database, &schema).await {
        Ok(others) => names.extend(others.into_iter().map(|object| NamedObject {
            name: object.name,
            kind: object.object_type,
            comment: String::new(),
        })),
        Err(error) => tracing::warn!("no functions for the suggestions: {error}"),
    }
    Ok(names)
}

/// The columns of a table and its foreign keys.
pub async fn list_completion_columns(
    state: Arc<AppState>,
    connection_id: String,
    db_type: DatabaseType,
    database: String,
    schema: String,
    table: String,
) -> Result<(Vec<NamedColumn>, Vec<db::ForeignKeyInfo>), String> {
    let (database, schema) = place_of(db_type, database, schema);
    let columns =
        get_columns(state.clone(), connection_id.clone(), database.clone(), schema.clone(), table.clone()).await?;
    // Views have none, and not every server has such keys.
    let keys = list_foreign_keys(state, connection_id, database, schema, table).await.unwrap_or_else(|error| {
        tracing::warn!("no foreign keys for the suggestions: {error}");
        Vec::new()
    });
    Ok((columns.into_iter().map(NamedColumn::from).collect(), keys))
}

/// Most servers tell the foreign keys of one table at a time. With more tables than this only the
/// keys of the tables in the statement are known.
const TABLES_READ_FOR_KEYS: usize = 40;

/// The foreign keys of a schema, by table: they tell which tables refer to the one in a statement.
pub async fn list_completion_keys(
    state: Arc<AppState>,
    connection_id: String,
    db_type: DatabaseType,
    database: String,
    schema: String,
    tables: usize,
) -> Result<HashMap<String, Vec<db::ForeignKeyInfo>>, String> {
    let (database, schema) = place_of(db_type, database, schema);
    if tables > TABLES_READ_FOR_KEYS {
        let all = dbx_core::schema::list_foreign_keys_for_database_core(&state, &connection_id, &database, &schema);
        return Ok(all.await.unwrap_or_default());
    }
    let (keys, unread) = list_foreign_keys_for_database(state, connection_id, database, schema).await?;
    if !unread.is_empty() {
        tracing::warn!("no foreign keys of {} tables for the suggestions", unread.len());
    }
    Ok(keys)
}

pub async fn get_table_ddl(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: String,
    table: String,
) -> Result<String, String> {
    dbx_core::schema::get_table_ddl_core(&state, &connection_id, &database, &schema, &table, None).await
}

pub async fn list_indexes(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: String,
    table: String,
) -> Result<Vec<db::IndexInfo>, String> {
    dbx_core::schema::list_indexes_core(&state, &connection_id, &database, &schema, &table).await
}

pub async fn list_foreign_keys(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: String,
    table: String,
) -> Result<Vec<db::ForeignKeyInfo>, String> {
    dbx_core::schema::list_foreign_keys_core(&state, &connection_id, &database, &schema, &table).await
}

/// The foreign keys of every table, and which tables could not be read.
pub async fn list_foreign_keys_for_database(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: String,
) -> Result<(HashMap<String, Vec<db::ForeignKeyInfo>>, Vec<String>), String> {
    if let Ok(map) =
        dbx_core::schema::list_foreign_keys_for_database_core(&state, &connection_id, &database, &schema).await
    {
        return Ok((map, Vec::new()));
    }
    let tables = list_tables(state.clone(), connection_id.clone(), database.clone(), schema.clone()).await?;
    let (mut map, mut problems) = (HashMap::new(), Vec::new());
    for table in tables {
        match dbx_core::schema::list_foreign_keys_core(&state, &connection_id, &database, &schema, &table.name).await {
            Ok(keys) if keys.is_empty() => {}
            Ok(keys) => _ = map.insert(table.name, keys),
            Err(error) => problems.push(format!("{}: {error}", table.name)),
        }
    }
    Ok((map, problems))
}

/// What the query builder offers: the tables of one schema, and the names of the others.
pub struct BuilderCatalog {
    pub schemas: Vec<String>,
    pub schema: String,
    pub columns: HashMap<String, Vec<db::ColumnInfo>>,
    pub keys: HashMap<String, Vec<db::ForeignKeyInfo>>,
    /// Parts that could not be read.
    pub problems: Vec<String>,
}

/// Reads the schema `wanted`, or the usual one if there is none of that name.
pub async fn load_builder_catalog(
    state: Arc<AppState>,
    connection_id: String,
    db_type: DatabaseType,
    database: String,
    wanted: String,
) -> Result<BuilderCatalog, String> {
    let Places { schemas, schema, .. } = list_places(&state, &connection_id, db_type, &database, &wanted).await?;
    let place = place_of(db_type, database, schema.clone());
    let (columns, mut problems) =
        get_all_columns(state.clone(), connection_id.clone(), place.0.clone(), place.1.clone()).await?;
    // Without them the tables can still be joined by hand.
    let keys = match list_foreign_keys_for_database(state, connection_id, place.0, place.1).await {
        Ok((keys, unread)) => {
            problems.extend(unread);
            keys
        }
        Err(error) => {
            problems.push(format!("foreign keys: {error}"));
            HashMap::new()
        }
    };
    Ok(BuilderCatalog { schemas, schema, columns, keys, problems })
}

pub async fn list_triggers(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: String,
    table: String,
) -> Result<Vec<db::TriggerInfo>, String> {
    dbx_core::schema::list_triggers_core(&state, &connection_id, &database, &schema, &table).await
}

pub async fn list_constraints(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: String,
    table: String,
) -> Result<Vec<db::ConstraintInfo>, String> {
    dbx_core::schema::list_constraints_core(&state, &connection_id, &database, &schema, &table).await
}

pub async fn list_functions(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: String,
) -> Result<Vec<db::FunctionInfo>, String> {
    dbx_core::schema::list_functions_core(&state, &connection_id, &database, &schema).await
}

pub async fn deploy_schema_diff(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    statements: Vec<String>,
    schema: Option<String>,
    destructive_confirmed: bool,
) -> SchemaDiffDeployResult {
    Box::pin(dbx_core::query::execute_schema_diff_deploy(
        &state,
        &connection_id,
        &database,
        &statements,
        schema.as_deref(),
        destructive_confirmed,
    ))
    .await
}

pub async fn compare_data_tables_live(
    state: Arc<AppState>,
    options: DataCompareFromTablesOptions,
) -> Result<DataCompareFromTablesPreparation, String> {
    Box::pin(prepare_data_compare_from_tables(&state, options)).await
}

pub fn compare_data_in_memory(options: DataComparePreparationOptions) -> Result<DataComparePreparation, String> {
    prepare_data_compare(options)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocsExportFormat {
    Html,
    Dbml,
    Markdown,
}

pub async fn export_database_docs(
    state: Arc<AppState>,
    connection_id: String,
    database: String,
    schema: Option<String>,
    output_path: PathBuf,
    format: DocsExportFormat,
) -> Result<usize, String> {
    let config = {
        let configs = state.configs.read().await;
        configs.get(&connection_id).cloned().ok_or_else(|| format!("Connection not found: {connection_id}"))?
    };
    let options = CollectOptions {
        database: database.clone(),
        schemas: schema.into_iter().filter(|s| !s.is_empty()).collect(),
        tables: Vec::new(),
        project_name: config.name.clone(),
    };
    let cancel = AtomicBool::new(false);
    let snapshot = Box::pin(collect_snapshot(&state, &config, &options, &|_| {}, &cancel)).await?;
    let table_count = snapshot.tables.len();
    let annotations = AnnotationFile { format_version: 1, project: None, groups: Vec::new(), tables: BTreeMap::new() };
    let content = match format {
        DocsExportFormat::Html => to_standalone_html(&snapshot, &annotations, "en")?,
        DocsExportFormat::Dbml => to_dbml(&snapshot).text,
        DocsExportFormat::Markdown => render_markdown_snapshot(&snapshot),
    };
    tokio::fs::write(&output_path, content).await.map_err(|e| format!("Failed writing documentation: {e}"))?;
    Ok(table_count)
}

fn render_markdown_snapshot(snapshot: &dbx_core::docs::SchemaSnapshot) -> String {
    let out = format!("# Database Documentation: {}\n\n", snapshot.project.database.as_deref().unwrap_or("database"));
    let mut out = out;
    for t in &snapshot.tables {
        out.push_str(&format!("## `{}`\n\n", t.name));
        out.push_str("| Column | Type | Nullable | PK | Default | Comment |\n");
        out.push_str("|---|---|---|---|---|---|\n");
        for col in &t.columns {
            out.push_str(&format!(
                "| `{}` | `{}` | {} | {} | {} | {} |\n",
                col.name,
                col.data_type,
                if col.is_nullable { "YES" } else { "NO" },
                if col.is_primary_key { "PK" } else { "" },
                col.column_default.as_deref().unwrap_or(""),
                col.comment.as_deref().unwrap_or("")
            ));
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_finds_its_own_schema_where_a_schema_is_a_user() {
        let schemas = ["APP", "Reports", "SYS"].map(String::from);
        let home = |db_type, username: &str, chosen: Option<&str>| {
            let mut cfg = crate::app::default_connection_config(db_type, "c");
            (cfg.username, cfg.default_schema) = (username.into(), chosen.map(String::from));
            home_schema(&cfg, &schemas).map(String::as_str)
        };
        assert_eq!(home(DatabaseType::Tibero, "sys", None), Some("SYS"));
        assert_eq!(home(DatabaseType::Oracle, "sys", Some("reports")), Some("Reports"));
        assert_eq!(home(DatabaseType::Tibero, "guest", None), None);
        assert_eq!(home(DatabaseType::Postgres, "sys", None), None);
    }
}
