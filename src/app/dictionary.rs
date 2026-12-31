//! A description of a database for people: tables, columns, keys, indexes, relations, views,
//! routines and triggers. Everything in it comes from the catalog of the server. Where nobody
//! wrote a description there, it says so, and no value of a row is ever read.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dbx_core::connection::AppState;
use dbx_core::docs::{CollectOptions, SchemaSnapshot, TableKind, collect_snapshot};
use dbx_core::models::connection::ConnectionConfig;
use dbx_core::query_result_export::StagedExportTarget;
use tokio_util::sync::CancellationToken;

use super::catalog::{CatalogObject, Place, read_objects};
use super::search::is_meant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DictionaryFormat {
    Html,
    Markdown,
}

impl DictionaryFormat {
    pub const ALL: [Self; 2] = [Self::Html, Self::Markdown];

    pub fn title(self) -> &'static str {
        match self {
            Self::Html => "Web page (HTML)",
            Self::Markdown => "Markdown",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Markdown => "md",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DictionaryOptions {
    pub format: DictionaryFormat,
    /// Which tables, such as `orders, log_*`. Empty for all.
    pub tables: String,
    pub indexes: bool,
    pub definitions: bool,
    pub routines: bool,
}

/// What was read, and where it is written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Written {
    pub tables: usize,
    pub views: usize,
    pub routines: usize,
    pub columns: usize,
    /// Columns that nobody described in the database.
    pub undescribed: usize,
    pub warnings: Vec<String>,
}

/// One block of the document, for both formats.
enum Part {
    Title(String),
    /// A heading of this level, with the name that links lead to.
    Heading(u8, String, Option<String>),
    Text(String),
    /// A sentence that nobody wrote in the database.
    Missing(&'static str),
    List(Vec<(String, Option<String>)>),
    Table(Vec<&'static str>, Vec<Vec<Cell>>),
    Code(String),
}

enum Cell {
    Text(String),
    Name(String),
    Link(String, String),
}

fn anchor(schema: Option<&str>, name: &str) -> String {
    let text = format!("{}-{name}", schema.unwrap_or_default()).to_lowercase();
    let plain: String = text.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    plain.trim_matches('-').to_string()
}

fn comment(text: Option<&String>) -> String {
    text.map(|text| text.trim().to_string()).unwrap_or_default()
}

/// `type` with what belongs to it, such as `varchar(20)`.
fn full_type(column: &dbx_core::db::ColumnInfo) -> String {
    match (column.character_maximum_length, column.numeric_precision, column.numeric_scale) {
        _ if column.data_type.contains('(') => column.data_type.clone(),
        (Some(length), _, _) if length > 0 => format!("{}({length})", column.data_type),
        (_, Some(precision), Some(scale))
            if ["numeric", "decimal", "number"].iter().any(|kind| column.data_type.eq_ignore_ascii_case(kind)) =>
        {
            format!("{}({precision},{scale})", column.data_type)
        }
        _ => column.data_type.clone(),
    }
}

fn parts(
    snapshot: &SchemaSnapshot,
    others: &[(String, CatalogObject)],
    options: &DictionaryOptions,
) -> (Vec<Part>, Written) {
    let mut out = Vec::new();
    let mut written = Written::default();
    let database = snapshot.project.database.clone().unwrap_or_else(|| snapshot.project.name.clone());
    out.push(Part::Title(format!("Data dictionary: {database}")));
    out.push(Part::Text(format!(
        "{} · {} · made {}",
        snapshot.project.name,
        snapshot.project.database_type,
        snapshot.project.generated_at.split('T').next().unwrap_or_default()
    )));
    let several = snapshot.project.schemas.len() > 1;
    let title = |schema: Option<&String>, name: &str| match schema.filter(|schema| several && !schema.is_empty()) {
        Some(schema) => format!("{schema}.{name}"),
        None => name.to_string(),
    };
    let place = |schema: Option<&String>, name: &str| anchor(schema.map(String::as_str), name);
    let mut tables: Vec<_> = snapshot.tables.iter().collect();
    tables.sort_by_key(|table| (table.kind != TableKind::Table, table.schema.clone(), table.name.clone()));
    let link = |table: &&dbx_core::docs::DocTable| {
        (title(table.schema.as_ref(), &table.name), Some(place(table.schema.as_ref(), &table.name)))
    };
    let (real, views): (Vec<_>, Vec<_>) = tables.iter().copied().partition(|table| table.kind == TableKind::Table);
    for (heading, list) in [("Tables", &real), ("Views", &views)] {
        if !list.is_empty() {
            out.push(Part::Heading(2, heading.into(), None));
            out.push(Part::List(list.iter().map(link).collect()));
        }
    }
    (written.tables, written.views) = (real.len(), views.len());

    for table in &tables {
        let name = title(table.schema.as_ref(), &table.name);
        out.push(Part::Heading(2, name, Some(place(table.schema.as_ref(), &table.name))));
        let kind = match table.kind {
            TableKind::Table => "Table",
            TableKind::View => "View",
            TableKind::MaterializedView => "Materialized view",
        };
        // An estimate of the catalog. Counting would mean to read the table.
        let rows = table.estimated_rows.filter(|rows| *rows >= 0).map(|rows| format!(", about {rows} rows"));
        out.push(Part::Text(format!("{kind}{}", rows.unwrap_or_default())));
        out.push(match comment(table.note.as_ref()) {
            note if note.is_empty() => Part::Missing("No description in the database."),
            note => Part::Text(note),
        });
        let mut rows = Vec::new();
        for column in &table.columns {
            let key = table.foreign_keys.iter().find(|key| key.column == column.name);
            let mut marks = Vec::new();
            if column.is_primary_key {
                marks.push("primary key");
            }
            if column.is_unique && !column.is_primary_key {
                marks.push("unique");
            }
            if !column.is_nullable && !column.is_primary_key {
                marks.push("not null");
            }
            let refers = match key {
                Some(key) => {
                    let schema = key.ref_schema.clone().or_else(|| table.schema.clone());
                    let known = snapshot.tables.iter().any(|t| t.name == key.ref_table && (t.schema == schema));
                    let text = format!("{}.{}", key.ref_table, key.ref_column);
                    match known {
                        true => Cell::Link(text, place(schema.as_ref(), &key.ref_table)),
                        false => Cell::Text(text),
                    }
                }
                None => Cell::Text(String::new()),
            };
            let note = comment(column.comment.as_ref());
            written.columns += 1;
            written.undescribed += usize::from(note.is_empty());
            let extra = column.extra.as_deref().unwrap_or_default().trim();
            let default = column.column_default.as_deref().unwrap_or_default().trim();
            let default = [default, extra].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
            rows.push(vec![
                Cell::Name(column.name.clone()),
                Cell::Text(full_type(column)),
                Cell::Text(marks.join(", ")),
                Cell::Text(default),
                refers,
                Cell::Text(note),
            ]);
        }
        out.push(Part::Table(vec!["Column", "Type", "Rules", "Default", "Refers to", "Description"], rows));
        let mut keys: BTreeMap<&str, Vec<_>> = BTreeMap::new();
        for key in &table.foreign_keys {
            keys.entry(&key.name).or_default().push(key);
        }
        if !keys.is_empty() {
            out.push(Part::Heading(3, "Foreign keys".into(), None));
            let rows = keys.iter().map(|(name, columns)| {
                let list = |of: fn(&dbx_core::db::ForeignKeyInfo) -> &String| {
                    columns.iter().map(|key| of(key).as_str()).collect::<Vec<_>>().join(", ")
                };
                let rule = |rule: Option<&String>| rule.cloned().unwrap_or_default().to_lowercase();
                vec![
                    Cell::Name(name.to_string()),
                    Cell::Text(list(|key| &key.column)),
                    Cell::Text(format!("{} ({})", columns[0].ref_table, list(|key| &key.ref_column))),
                    Cell::Text(rule(columns[0].on_delete.as_ref())),
                    Cell::Text(rule(columns[0].on_update.as_ref())),
                ]
            });
            out.push(Part::Table(vec!["Name", "Columns", "Refers to", "On delete", "On update"], rows.collect()));
        }
        let used: Vec<_> = snapshot
            .relationships
            .iter()
            .filter(|relation| relation.to.table == table.name && relation.to.schema == table.schema)
            .map(|relation| {
                let from = &relation.from;
                let text = format!("{}.{}", title(from.schema.as_ref(), &from.table), from.column);
                (text, Some(place(from.schema.as_ref(), &from.table)))
            })
            .collect();
        if !used.is_empty() {
            out.push(Part::Heading(3, "Referred to by".into(), None));
            out.push(Part::List(used));
        }
        let indexes = table.indexes.iter().filter(|_| options.indexes);
        let rows: Vec<_> = indexes
            .map(|index| {
                let kind = match (index.is_primary, index.is_unique) {
                    (true, _) => "primary key",
                    (_, true) => "unique",
                    _ => "",
                };
                let columns = index.columns.join(", ");
                let only = index.filter.as_ref().map(|filter| format!(" where {filter}")).unwrap_or_default();
                vec![Cell::Name(index.name.clone()), Cell::Text(format!("{columns}{only}")), Cell::Text(kind.into())]
            })
            .collect();
        if !rows.is_empty() {
            out.push(Part::Heading(3, "Indexes".into(), None));
            out.push(Part::Table(vec!["Name", "Columns", "Kind"], rows));
        }
        if let Some(definition) =
            table.view_definition.as_ref().filter(|text| options.definitions && !text.trim().is_empty())
        {
            out.push(Part::Heading(3, "Definition".into(), None));
            out.push(Part::Code(definition.trim().to_string()));
        }
    }

    if !snapshot.enums.is_empty() {
        out.push(Part::Heading(2, "Lists of values".into(), None));
        let rows = snapshot.enums.iter().map(|list| {
            vec![
                Cell::Name(title(list.schema.as_ref(), &list.name)),
                Cell::Text(list.values.join(", ")),
                Cell::Text(comment(list.note.as_ref())),
            ]
        });
        out.push(Part::Table(vec!["Name", "Values", "Description"], rows.collect()));
    }
    let mut kinds: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for (schema, object) in others {
        kinds.entry(object.kind.to_lowercase().replace('_', " ")).or_default().push((schema, object));
    }
    for (kind, list) in kinds {
        let mut heading = format!("{kind}s");
        if let Some(first) = heading.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        out.push(Part::Heading(2, heading, None));
        written.routines += list.len();
        let rows = list.into_iter().map(|(schema, object)| {
            let of = object.signature.clone().or_else(|| object.parent.as_ref().map(|table| format!("on {table}")));
            vec![
                Cell::Name(title(Some(schema), &object.name)),
                Cell::Text(of.unwrap_or_default()),
                Cell::Text(object.comment.trim().to_string()),
            ]
        });
        out.push(Part::Table(vec!["Name", "Parameters or table", "Description"], rows.collect()));
    }
    written.warnings = snapshot.warnings.iter().map(ToString::to_string).collect();
    if !written.warnings.is_empty() {
        out.push(Part::Heading(2, "What is missing here".into(), None));
        out.push(Part::List(written.warnings.iter().map(|text| (text.clone(), None)).collect()));
    }
    (out, written)
}

fn html_text(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

fn markdown_text(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '\\' | '|' | '*' | '_' | '`' | '[' | ']' | '<' | '>' | '#' => out.extend(['\\', c]),
            '\r' => {}
            '\n' => out.push_str("<br>"),
            c => out.push(c),
        }
    }
    out
}

fn as_markdown(parts: &[Part]) -> String {
    let mut out = String::new();
    let cell = |cell: &Cell| match cell {
        Cell::Text(text) => markdown_text(text),
        Cell::Name(text) => format!("**{}**", markdown_text(text)),
        Cell::Link(text, to) => format!("[{}](#{to})", markdown_text(text)),
    };
    for part in parts {
        match part {
            Part::Title(text) => out.push_str(&format!("# {}\n\n", markdown_text(text))),
            Part::Heading(level, text, to) => {
                let to = to.as_ref().map(|to| format!("<a id=\"{to}\"></a>\n\n")).unwrap_or_default();
                out.push_str(&format!("{to}{} {}\n\n", "#".repeat(usize::from(*level)), markdown_text(text)));
            }
            Part::Text(text) => out.push_str(&format!("{}\n\n", markdown_text(text))),
            Part::Missing(text) => out.push_str(&format!("*{text}*\n\n")),
            Part::List(items) => {
                for (text, to) in items {
                    match to {
                        Some(to) => out.push_str(&format!("- [{}](#{to})\n", markdown_text(text))),
                        None => out.push_str(&format!("- {}\n", markdown_text(text))),
                    }
                }
                out.push('\n');
            }
            Part::Table(head, rows) => {
                out.push_str(&format!("| {} |\n|{}\n", head.join(" | "), " --- |".repeat(head.len())));
                for row in rows {
                    out.push_str(&format!("| {} |\n", row.iter().map(cell).collect::<Vec<_>>().join(" | ")));
                }
                out.push('\n');
            }
            Part::Code(text) => {
                // A fence that is longer than any in the text.
                let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
                let fence = "`".repeat(longest.max(2) + 1);
                out.push_str(&format!("{fence}sql\n{text}\n{fence}\n\n"));
            }
        }
    }
    out
}

const STYLE: &str = "\
:root{color-scheme:light dark}\
body{font:15px/1.5 system-ui,sans-serif;max-width:1100px;margin:2rem auto;padding:0 1rem}\
h2{margin-top:2.5rem;border-bottom:1px solid #8884;padding-bottom:.25rem}\
.wide{overflow-x:auto}table{border-collapse:collapse;width:100%;margin:.75rem 0;font-size:14px}\
th,td{text-align:left;vertical-align:top;padding:.35rem .6rem;border-bottom:1px solid #8883}\
th{background:#8881}ul{columns:3 16rem}pre{overflow-x:auto;padding:.75rem;background:#8881;border-radius:6px}\
.missing{opacity:.6;font-style:italic}@media print{h2{break-after:avoid}a{color:inherit}}";

fn as_html(parts: &[Part]) -> String {
    let mut body = String::new();
    let mut title = String::new();
    let lines = |text: &str| html_text(text).replace('\n', "<br>");
    let cell = |cell: &Cell| match cell {
        Cell::Text(text) => lines(text),
        Cell::Name(text) => format!("<strong>{}</strong>", lines(text)),
        Cell::Link(text, to) => format!("<a href=\"#{to}\">{}</a>", lines(text)),
    };
    for part in parts {
        match part {
            Part::Title(text) => {
                title = html_text(text);
                body.push_str(&format!("<h1>{title}</h1>\n"));
            }
            Part::Heading(level, text, to) => {
                let to = to.as_ref().map(|to| format!(" id=\"{to}\"")).unwrap_or_default();
                body.push_str(&format!("<h{level}{to}>{}</h{level}>\n", html_text(text)));
            }
            Part::Text(text) => body.push_str(&format!("<p>{}</p>\n", lines(text))),
            Part::Missing(text) => body.push_str(&format!("<p class=\"missing\">{text}</p>\n")),
            Part::List(items) => {
                let items = items.iter().map(|(text, to)| match to {
                    Some(to) => format!("<li><a href=\"#{to}\">{}</a></li>", html_text(text)),
                    None => format!("<li>{}</li>", html_text(text)),
                });
                body.push_str(&format!("<ul>{}</ul>\n", items.collect::<String>()));
            }
            Part::Table(head, rows) => {
                let head: String = head.iter().map(|name| format!("<th>{name}</th>")).collect();
                body.push_str(&format!("<div class=\"wide\"><table><thead><tr>{head}</tr></thead><tbody>\n"));
                for row in rows {
                    let row: String = row.iter().map(|value| format!("<td>{}</td>", cell(value))).collect();
                    body.push_str(&format!("<tr>{row}</tr>\n"));
                }
                body.push_str("</tbody></table></div>\n");
            }
            Part::Code(text) => body.push_str(&format!("<pre><code>{}</code></pre>\n", html_text(text))),
        }
    }
    format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>{title}</title><style>{STYLE}</style></head><body>\n{body}</body></html>\n"
    )
}

pub fn render(
    snapshot: &SchemaSnapshot,
    others: &[(String, CatalogObject)],
    options: &DictionaryOptions,
) -> (String, Written) {
    let (parts, written) = parts(snapshot, others, options);
    let text = match options.format {
        DictionaryFormat::Html => as_html(&parts),
        DictionaryFormat::Markdown => as_markdown(&parts),
    };
    (text, written)
}

/// Reads the catalog and writes the dictionary into `path`.
pub async fn write_dictionary(
    state: &Arc<AppState>,
    config: &ConnectionConfig,
    place: &Place,
    options: &DictionaryOptions,
    path: &Path,
    progress: impl Fn(String) + Send + Sync,
    cancel: &CancellationToken,
) -> Result<Written, String> {
    let all = is_schemaless(config);
    let collect = CollectOptions {
        database: place.database.clone(),
        schemas: [place.schema.clone()].into_iter().filter(|schema| !all && !schema.is_empty()).collect(),
        tables: Vec::new(),
        project_name: config.name.clone(),
    };
    let stop = AtomicBool::new(false);
    let report =
        |at: dbx_core::docs::CollectProgress| progress(format!("{} of {}: {}", at.completed, at.total, at.current));
    let mut snapshot = {
        let reading = Box::pin(collect_snapshot(state, config, &collect, &report, &stop));
        tokio::select! {
            snapshot = reading => snapshot?,
            () = cancel.cancelled() => {
                stop.store(true, Ordering::Relaxed);
                return Err("Cancelled".into());
            }
        }
    };
    if !options.tables.trim().is_empty() {
        snapshot.tables.retain(|table| is_meant(&table.name, &options.tables));
        if snapshot.tables.is_empty() {
            return Err("No table has such a name.".into());
        }
    }
    let mut others = Vec::new();
    let mut problem = None;
    if options.routines {
        progress("Routines and triggers".into());
        match read_objects(state, &config.id, place).await {
            Ok(objects) => {
                let wanted = objects.into_iter().filter(|object| {
                    ["FUNCTION", "PROCEDURE", "TRIGGER", "PACKAGE", "SEQUENCE", "SYNONYM"]
                        .contains(&object.kind.as_str())
                });
                others.extend(wanted.map(|object| (place.schema.clone(), object)));
            }
            Err(error) => problem = Some(format!("Routines and triggers could not be read: {error}")),
        }
    }
    let (text, mut written) = render(&snapshot, &others, options);
    written.warnings.extend(problem);
    let target = StagedExportTarget::new(path)?;
    tokio::fs::write(target.path(), text).await.map_err(|error| format!("The file could not be written: {error}"))?;
    target.commit()?;
    Ok(written)
}

/// Whether a database has no schemas inside, so that naming one would find nothing.
fn is_schemaless(config: &ConnectionConfig) -> bool {
    use dbx_core::models::connection::DatabaseType::*;
    matches!(config.db_type, Sqlite | Mysql | Goldendb | Doris | StarRocks | ClickHouse)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn snapshot() -> SchemaSnapshot {
        let column = |name: &str, kind: &str, key: bool, comment: Option<&str>| {
            json!({"name": name, "data_type": kind, "is_nullable": !key, "column_default": null, "is_primary_key": key,
                "extra": null, "comment": comment, "numeric_precision": null, "numeric_scale": null, "character_maximum_length": null})
        };
        let table = |name: &str, columns, keys, note: Option<&str>| {
            json!({"schema": "shop", "name": name, "kind": "TABLE", "columns": columns, "indexes": [], "foreignKeys": keys,
                "groupId": null, "note": note, "noteSource": "DATABASE", "shadowedNote": null, "estimatedRows": 12, "viewDefinition": null})
        };
        let key = json!({"name": "orders_customer", "column": "customer_id", "ref_table": "customers", "ref_column": "id", "on_delete": "CASCADE"});
        serde_json::from_value(json!({
            "formatVersion": 1,
            "project": {"name": "Shop | live", "databaseType": "postgres", "database": "shop", "schemas": ["shop"], "generatedAt": "2026-12-31T10:00:00Z", "note": null},
            "tables": [
                table("orders", vec![column("id", "int", true, None), column("customer_id", "int", false, Some("Who <b>paid</b>\nand when"))], vec![key], None),
                table("customers", vec![column("id", "int", true, None)], vec![], Some("People | firms")),
            ],
            "relationships": [{"id": "1", "name": "orders_customer", "from": {"schema": "shop", "table": "orders", "column": "customer_id"},
                "to": {"schema": "shop", "table": "customers", "column": "id"}, "cardinality": "MANY_TO_ONE", "onUpdate": null, "onDelete": "CASCADE"}],
        }))
        .expect("a snapshot")
    }

    #[test]
    fn both_formats_say_what_the_catalog_says_and_nothing_else() {
        let mut options = DictionaryOptions {
            format: DictionaryFormat::Markdown,
            tables: String::new(),
            indexes: true,
            definitions: true,
            routines: true,
        };
        let trigger = CatalogObject {
            name: "stamp".into(),
            kind: "TRIGGER".into(),
            parent: Some("orders".into()),
            ..CatalogObject::default()
        };
        let others = [("shop".to_string(), trigger)];
        let (text, written) = render(&snapshot(), &others, &options);
        assert_eq!((written.tables, written.columns, written.undescribed, written.routines), (2, 3, 2, 1));
        assert!(text.contains("*No description in the database.*"));
        assert!(text.contains("People \\| firms"));
        assert!(text.contains("Who \\<b\\>paid\\</b\\><br>and when"), "{text}");
        assert!(text.contains("[customers.id](#shop-customers)") && text.contains("<a id=\"shop-customers\"></a>"));
        assert!(text.contains("orders.customer\\_id"), "who refers to it");
        assert!(text.contains("on orders") && text.contains("## Triggers"));

        options.format = DictionaryFormat::Html;
        let (page, again) = render(&snapshot(), &others, &options);
        assert_eq!(again, written);
        assert!(page.contains("Who &lt;b&gt;paid&lt;/b&gt;<br>and when"));
        assert!(page.contains("<h2 id=\"shop-customers\">") && page.contains("href=\"#shop-customers\""));
        assert!(!page.contains("<script"));
    }
}
