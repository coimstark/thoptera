//! Finds a text in the structure of databases, in saved queries and, where that was asked for, in values.

use std::sync::Arc;

use dbx_core::connection::AppState;
use dbx_core::models::connection::ConnectionConfig;
use dbx_sql::database_search_sql::{
    DatabaseSearchColumn, DatabaseSearchSqlOptions, SearchResultWhereOptions, build_database_search_sql,
    build_search_result_where,
};
use futures::channel::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use super::catalog::{CatalogObject, Place, places_to_read, read_keys, read_objects, read_source};
use super::{execute_sql, get_all_columns, load_saved_sql};

/// Where a text can be found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Names,
    Columns,
    Comments,
    Keys,
    Definitions,
    SavedQueries,
    Values,
}

impl Part {
    pub const ALL: [(Self, &'static str); 7] = [
        (Self::Names, "Object Names"),
        (Self::Columns, "Columns"),
        (Self::Comments, "Comments"),
        (Self::Keys, "Indexes and Keys"),
        (Self::Definitions, "Definitions"),
        (Self::SavedQueries, "Saved Queries"),
        (Self::Values, "Values"),
    ];
}

#[derive(Clone, Debug)]
pub struct SearchRequest {
    pub text: String,
    pub parts: Vec<Part>,
    /// The connections to look into, with the database of each.
    pub connections: Vec<(ConnectionConfig, String)>,
    /// Empty for every schema of the users.
    pub schema: String,
    /// The tables whose values are read, by name or with `*`.
    pub tables: String,
    /// How many rows of one table are shown.
    pub rows_per_table: usize,
}

/// One place where the text was found, and what it takes to go there.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub connection_id: String,
    pub connection: String,
    pub place: Place,
    pub object: CatalogObject,
    pub found_in: &'static str,
    pub detail: String,
    /// The condition that finds the row again.
    pub filter: Option<String>,
    /// The text of a saved query.
    pub sql: Option<String>,
}

#[derive(Clone, Debug)]
pub enum SearchEvent {
    Hit(Box<Hit>),
    /// What is being read now.
    At(String),
    /// Something could not be read. The search goes on.
    Problem(String),
}

fn has(text: &str, wanted: &str) -> bool {
    text.to_lowercase().contains(wanted)
}

/// Whether `name` is meant by a list such as `orders, log_*`.
pub fn is_meant(name: &str, list: &str) -> bool {
    let name = name.to_lowercase();
    list.split([',', ';', '\n']).map(|part| part.trim().to_lowercase()).filter(|part| !part.is_empty()).any(|part| {
        let mut rest = name.as_str();
        let pieces: Vec<_> = part.split('*').collect();
        for (ix, piece) in pieces.iter().enumerate() {
            let found = if ix == 0 { rest.starts_with(piece).then_some(0) } else { rest.find(piece) };
            let Some(at) = found else { return false };
            if ix + 1 == pieces.len() && !piece.is_empty() {
                return rest[at..].len() == piece.len() || (ix > 0 && rest.ends_with(piece));
            }
            rest = &rest[at + piece.len()..];
        }
        true
    })
}

/// The line that holds the text, without the space around it, and its number.
fn line_with(source: &str, wanted: &str) -> Option<String> {
    let (number, line) = source.lines().enumerate().find(|(_, line)| has(line, wanted))?;
    let line: String = line.trim().chars().take(160).collect();
    Some(format!("Line {}: {line}", number + 1))
}

pub async fn search(
    state: Arc<AppState>,
    request: SearchRequest,
    events: UnboundedSender<SearchEvent>,
    cancel: CancellationToken,
) -> Result<(), String> {
    let wanted = request.text.trim().to_lowercase();
    if wanted.is_empty() {
        return Err("Enter the text to find.".into());
    }
    let send = |event| drop(events.unbounded_send(event));
    if request.parts.contains(&Part::SavedQueries) {
        let library = load_saved_sql(state.clone()).await?;
        for file in library.files {
            let Some((cfg, _)) = request.connections.iter().find(|(cfg, _)| cfg.id == file.connection_id) else {
                continue;
            };
            let detail = if has(&file.name, &wanted) {
                file.name.clone()
            } else {
                let Some(line) = line_with(&file.sql, &wanted) else { continue };
                line
            };
            send(SearchEvent::Hit(Box::new(Hit {
                connection_id: cfg.id.clone(),
                connection: cfg.name.clone(),
                place: Place { database: file.database.clone(), schema: file.schema.clone().unwrap_or_default() },
                object: CatalogObject { name: file.name.clone(), kind: "QUERY".into(), ..Default::default() },
                found_in: "Saved query",
                detail,
                filter: None,
                sql: Some(file.sql),
            })));
        }
    }
    let structure = request.parts.iter().any(|part| *part != Part::SavedQueries);
    for (cfg, database) in request.connections.iter().filter(|_| structure) {
        send(SearchEvent::At(cfg.name.clone()));
        let places = match places_to_read(&state, cfg, database, &request.schema).await {
            Ok(places) => places,
            Err(error) => {
                send(SearchEvent::Problem(format!("{}: {error}", cfg.name)));
                continue;
            }
        };
        for place in places {
            if cancel.is_cancelled() {
                return Err("Cancelled".into());
            }
            if let Err(error) = search_place(&state, cfg, &place, &request, &wanted, &events, &cancel).await {
                if cancel.is_cancelled() {
                    return Err(error);
                }
                send(SearchEvent::Problem(format!("{}: {error}", cfg.name)));
            }
        }
    }
    Ok(())
}

async fn search_place(
    state: &Arc<AppState>,
    cfg: &ConnectionConfig,
    place: &Place,
    request: &SearchRequest,
    wanted: &str,
    events: &UnboundedSender<SearchEvent>,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let send = |event| drop(events.unbounded_send(event));
    let looks_in = |part| request.parts.contains(&part);
    let names = [place.database.as_str(), place.schema.as_str()];
    let name = names.into_iter().filter(|name| !name.is_empty()).collect::<Vec<_>>().join(".");
    send(SearchEvent::At(format!("{} · {name}", cfg.name)));
    let hit = |object: &CatalogObject, found_in, detail: String| Hit {
        connection_id: cfg.id.clone(),
        connection: cfg.name.clone(),
        place: place.clone(),
        object: object.clone(),
        found_in,
        detail,
        filter: None,
        sql: None,
    };
    if looks_in(Part::Names) && has(&name, wanted) {
        let object = CatalogObject { name: name.clone(), kind: "SCHEMA".into(), ..Default::default() };
        send(SearchEvent::Hit(Box::new(hit(&object, "Name", String::new()))));
    }
    let objects = read_objects(state, &cfg.id, place).await?;
    for object in &objects {
        if looks_in(Part::Names) && has(&object.name, wanted) {
            send(SearchEvent::Hit(Box::new(hit(object, "Name", object.signature.clone().unwrap_or_default()))));
        }
        if looks_in(Part::Comments) && has(&object.comment, wanted) {
            send(SearchEvent::Hit(Box::new(hit(object, "Comment", object.comment.clone()))));
        }
    }
    let relation = |name: &str| {
        let known = objects.iter().find(|object| object.is_relation() && object.name == name);
        known.cloned().unwrap_or(CatalogObject { name: name.into(), kind: "TABLE".into(), ..Default::default() })
    };

    let mut columns = Default::default();
    if looks_in(Part::Columns) || looks_in(Part::Comments) || looks_in(Part::Values) {
        let (id, database, schema) = (cfg.id.clone(), place.database.clone(), place.schema.clone());
        let (read, problems) = get_all_columns(state.clone(), id, database, schema).await?;
        problems.into_iter().for_each(|problem| send(SearchEvent::Problem(problem)));
        for (table, found) in &read {
            for column in found {
                if looks_in(Part::Columns) && has(&column.name, wanted) {
                    let detail = format!("{} {}", column.name, column.data_type);
                    send(SearchEvent::Hit(Box::new(hit(&relation(table), "Column", detail))));
                }
                let comment = column.comment.as_deref().unwrap_or_default();
                if looks_in(Part::Comments) && has(comment, wanted) {
                    let detail = format!("{}: {comment}", column.name);
                    send(SearchEvent::Hit(Box::new(hit(&relation(table), "Column comment", detail))));
                }
            }
        }
        columns = read;
    }

    if looks_in(Part::Keys) {
        for table in objects.iter().filter(|object| object.is_table()) {
            if cancel.is_cancelled() {
                return Err("Cancelled".into());
            }
            let (indexes, keys, problems) = read_keys(state, &cfg.id, place, &table.name).await;
            problems.into_iter().for_each(|problem| send(SearchEvent::Problem(problem)));
            for index in indexes.iter().filter(|index| has(&index.name, wanted)) {
                let detail = format!("{} ({})", index.name, index.columns.join(", "));
                send(SearchEvent::Hit(Box::new(hit(table, "Index", detail))));
            }
            for key in keys.iter().filter(|key| has(&key.name, wanted) || has(&key.ref_table, wanted)) {
                let detail = format!("{}: {} → {}.{}", key.name, key.column, key.ref_table, key.ref_column);
                send(SearchEvent::Hit(Box::new(hit(table, "Foreign key", detail))));
            }
        }
    }

    if looks_in(Part::Definitions) {
        for object in objects.iter().filter(|object| object.source_kind().is_some()) {
            if cancel.is_cancelled() {
                return Err("Cancelled".into());
            }
            send(SearchEvent::At(format!("{} · {name} · {}", cfg.name, object.name)));
            match read_source(state, &cfg.id, place, object).await {
                Ok(source) => {
                    if let Some(line) = line_with(&source, wanted) {
                        send(SearchEvent::Hit(Box::new(hit(object, "Definition", line))));
                    }
                }
                Err(error) => send(SearchEvent::Problem(format!("{}: {error}", object.name))),
            }
        }
    }

    if looks_in(Part::Values) {
        for table in objects.iter().filter(|object| object.is_table() && is_meant(&object.name, &request.tables)) {
            if cancel.is_cancelled() {
                return Err("Cancelled".into());
            }
            send(SearchEvent::At(format!("{} · {name} · values of {}", cfg.name, table.name)));
            let described: Vec<_> = columns
                .get(&table.name)
                .into_iter()
                .flatten()
                .map(|column| DatabaseSearchColumn {
                    name: column.name.clone(),
                    data_type: column.data_type.clone(),
                    is_primary_key: column.is_primary_key,
                })
                .collect();
            let schema = Some(place.schema.clone()).filter(|schema| !schema.is_empty());
            let options = DatabaseSearchSqlOptions {
                database_type: Some(cfg.db_type),
                driver_profile: cfg.driver_profile.clone(),
                schema: schema.clone(),
                table_name: table.name.clone(),
                columns: described.clone(),
                term: request.text.trim().to_string(),
                limit: Some(request.rows_per_table),
            };
            // `None` where no column can hold the text.
            let Some(query) = build_database_search_sql(options) else { continue };
            let (id, database) = (cfg.id.clone(), place.database.clone());
            let limit = Some(request.rows_per_table);
            let found = execute_sql(state.clone(), id, database, schema, query.sql, limit, cancel.clone()).await;
            let found = match found {
                Ok(found) => found,
                Err(_) if cancel.is_cancelled() => return Err("Cancelled".into()),
                Err(error) => {
                    send(SearchEvent::Problem(format!("{}: {error}", table.name)));
                    continue;
                }
            };
            let full = found.rows.len() >= request.rows_per_table;
            for row in found.rows {
                let matched: Vec<_> = found
                    .columns
                    .iter()
                    .zip(&row)
                    .filter(|(_, value)| has(&crate::features::data_grid::format_cell_preview(value), wanted))
                    .map(|(column, value)| (column.clone(), crate::features::data_grid::format_cell_preview(value)))
                    .collect();
                let shown = matched.iter().map(|(column, value)| {
                    format!("{column} = {}", value.replace('\n', " ").chars().take(120).collect::<String>())
                });
                let mut found_here = hit(table, "Value", shown.collect::<Vec<_>>().join(", "));
                let filter = build_search_result_where(SearchResultWhereOptions {
                    database_type: Some(cfg.db_type),
                    columns: described.clone(),
                    result_columns: found.columns.clone(),
                    row,
                    matched_columns: matched.into_iter().map(|(column, _)| column).collect(),
                });
                found_here.filter = Some(filter).filter(|filter| !filter.is_empty());
                send(SearchEvent::Hit(Box::new(found_here)));
            }
            if full {
                let problem =
                    format!("{}: only the first {} rows with the text are listed.", table.name, request.rows_per_table);
                send(SearchEvent::Problem(problem));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_named_or_described() {
        for (name, list, meant) in [
            ("orders", "orders", true),
            ("Orders", "x, ORDERS", true),
            ("orders", "order", false),
            ("orders", "*", true),
            ("orders", "ord*", true),
            ("orders", "*ders", true),
            ("orders", "o*d*s", true),
            ("orders", "*x*", false),
            ("orders", "", false),
            ("logs_logs", "*logs", true),
        ] {
            assert_eq!(is_meant(name, list), meant, "{name} in {list:?}");
        }
    }
}
