//! What the values of columns look like: how many, how different, how long, how spread.
//!
//! Loaded rows and samples are looked at here. All rows of a table are counted by the database, one
//! statement for some columns at a time, and only when a person asked for that.

use std::collections::HashMap;
use std::sync::Arc;

use dbx_core::connection::AppState;
use dbx_core::models::connection::{ConnectionConfig, DatabaseType};
use dbx_sql::sql_dialect::quote_table_identifier;
use futures::channel::mpsc::UnboundedSender;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::decimal::Decimal;
use super::execute_sql;

pub const FREQUENT: usize = 10;
pub const BUCKETS: usize = 12;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ValueKind {
    Number,
    #[default]
    Text,
    Time,
    /// Compared for being equal, but without an order or a length: truth values, identifiers.
    Plain,
    /// Large or structured values, which databases do not compare.
    Opaque,
}

pub fn value_kind(data_type: &str) -> ValueKind {
    let name = data_type.trim().to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    if has(&["lob", "bytea", "binary", "json", "xml", "image", "geo", "raw", "ntext", "vector", "[]", "array", "map("])
        || name == "long"
        || name.starts_with("struct")
    {
        ValueKind::Opaque
    } else if name.starts_with("bool") || name == "bit" || has(&["uuid", "uniqueidentifier", "inet", "cidr", "macaddr"])
    {
        ValueKind::Plain
    } else if has(&["date", "time"]) && !has(&["interval"]) {
        ValueKind::Time
    } else if crate::features::data_grid::is_numeric_sql_type(data_type) {
        ValueKind::Number
    } else {
        ValueKind::Text
    }
}

/// How the numbers of a profile came about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Basis {
    /// Every row, counted by the database.
    Exact,
    /// The first rows the server returned. There are more.
    Sample(usize),
    /// Every row there is, read and counted here.
    AllRead,
    /// The rows of a result as they are loaded; `true` if the result was cut.
    Loaded(bool),
}

impl Basis {
    pub fn text(&self, rows: u64) -> String {
        match self {
            Self::Exact => format!("Exact: all {rows} rows, counted by the database"),
            Self::AllRead => format!("Exact: all {rows} rows were read"),
            Self::Sample(asked) => {
                format!("Sampled: the first {asked} rows the server returned. The whole table can look different.")
            }
            Self::Loaded(false) => format!("The {rows} rows of the result"),
            Self::Loaded(true) => format!("The {rows} loaded rows. The result has more."),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColumnProfile {
    pub name: String,
    pub data_type: String,
    pub kind: ValueKind,
    pub rows: u64,
    pub nulls: u64,
    /// Different values, `NULL` not counted. `None` where the database cannot compare them.
    pub distinct: Option<u64>,
    pub least: Option<String>,
    pub greatest: Option<String>,
    pub sum: Option<Decimal>,
    pub average: Option<Decimal>,
    /// The least, average and greatest number of characters.
    pub lengths: Option<(u64, String, u64)>,
    pub frequent: Vec<(String, u64)>,
    pub histogram: Vec<Bucket>,
    /// Why something is missing.
    pub problem: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bucket {
    pub from: Decimal,
    pub to: Decimal,
    pub count: u64,
}

impl ColumnProfile {
    /// Values that are there more than once, without the first of each.
    pub fn duplicates(&self) -> Option<u64> {
        Some((self.rows - self.nulls).saturating_sub(self.distinct?))
    }
}

/// The edges of equal buckets between two numbers. None if they are the same.
fn edges(least: &Decimal, greatest: &Decimal) -> Vec<Decimal> {
    let width = greatest.subtract(least).divided_by(BUCKETS);
    if least >= greatest || width.is_zero() {
        return Vec::new();
    }
    let mut edges = vec![least.clone()];
    for _ in 1..BUCKETS {
        let next = edges[edges.len() - 1].add(&width);
        if next >= *greatest {
            break;
        }
        edges.push(next);
    }
    edges.push(greatest.clone());
    edges
}

fn buckets(edges: &[Decimal], counts: &HashMap<usize, u64>) -> Vec<Bucket> {
    let pairs = edges.windows(2).enumerate();
    pairs
        .map(|(ix, pair)| Bucket {
            from: pair[0].clone(),
            to: pair[1].clone(),
            count: counts.get(&ix).copied().unwrap_or(0),
        })
        .collect()
}

fn shown(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Looks at rows that are here.
pub fn profile_rows(names: &[String], types: &[String], rows: &[Vec<Value>]) -> Vec<ColumnProfile> {
    names
        .iter()
        .enumerate()
        .map(|(col, name)| {
            let data_type = types.get(col).cloned().unwrap_or_default();
            let values = || rows.iter().filter_map(|row| row.get(col)).filter(|value| !value.is_null());
            let numbers_only = values().next().is_some() && values().all(Value::is_number);
            let kind = if data_type.is_empty() && numbers_only { ValueKind::Number } else { value_kind(&data_type) };
            let mut found = ColumnProfile {
                name: name.clone(),
                data_type,
                kind,
                rows: rows.len() as u64,
                nulls: rows.len() as u64 - values().count() as u64,
                ..Default::default()
            };
            let mut counts: HashMap<String, u64> = HashMap::new();
            let mut lengths = (u64::MAX, 0u64, 0u64);
            let mut numbers = Vec::new();
            for value in values() {
                let text = shown(value);
                let length = text.chars().count() as u64;
                lengths = (lengths.0.min(length), lengths.1 + length, lengths.2.max(length));
                if kind == ValueKind::Number {
                    match Decimal::parse(&text) {
                        Some(number) => numbers.push(number),
                        None => {
                            found.problem = Some("Some values are not numbers and were left out of the sum.".into())
                        }
                    }
                }
                *counts.entry(text).or_default() += 1;
            }
            let filled = found.rows - found.nulls;
            found.distinct = Some(counts.len() as u64);
            if kind == ValueKind::Number {
                let ends = numbers.iter().min().zip(numbers.iter().max());
                if let Some((least, greatest)) = ends {
                    let sum = numbers.iter().fold(Decimal::default(), |sum, number| sum.add(number));
                    found.average = Some(sum.divided_by(numbers.len()));
                    found.sum = Some(sum);
                    found.least = Some(least.to_string());
                    found.greatest = Some(greatest.to_string());
                    let edges = edges(least, greatest);
                    let mut held = HashMap::new();
                    for number in &numbers {
                        // The greatest value belongs to the last bucket.
                        let after = edges.iter().skip(1).position(|edge| number < edge);
                        *held.entry(after.unwrap_or(edges.len().saturating_sub(2))).or_default() += 1;
                    }
                    found.histogram = buckets(&edges, &held);
                }
            } else if !matches!(kind, ValueKind::Opaque | ValueKind::Plain) {
                found.least = counts.keys().min().cloned();
                found.greatest = counts.keys().max().cloned();
            }
            if filled > 0 && matches!(kind, ValueKind::Text | ValueKind::Opaque) {
                let average = Decimal::parse(&lengths.1.to_string()).unwrap_or_default().divided_by(filled as usize);
                found.lengths = Some((lengths.0, average.to_string(), lengths.2));
            }
            let mut frequent: Vec<_> = counts.into_iter().collect();
            frequent.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            frequent.truncate(FREQUENT);
            found.frequent = frequent;
            found
        })
        .collect()
}

/// A table, its filtered rows or the result of a query, as something to select from.
#[derive(Clone, Debug, PartialEq)]
pub struct Relation {
    pub database: String,
    pub schema: String,
    /// What stands after `FROM`: a name, or a query in parentheses with an alias.
    pub from: String,
    /// Without `WHERE`.
    pub filter: String,
}

impl Relation {
    fn rows(&self, and: &str) -> String {
        let conditions = [self.filter.trim(), and].into_iter().filter(|part| !part.is_empty());
        let conditions: Vec<_> = conditions.map(|part| format!("({part})")).collect();
        match conditions.is_empty() {
            true => self.from.clone(),
            false => format!("{} WHERE {}", self.from, conditions.join(" AND ")),
        }
    }
}

/// The query of a tab in parentheses. `None` for anything but a single reading statement.
pub fn relation_of_query(sql: &str, db_type: DatabaseType) -> Option<String> {
    let statements = dbx_sql::sql::split_sql_statements(sql);
    let [statement] = statements.as_slice() else { return None };
    let statement = statement.trim().trim_end_matches(';').trim();
    let start = statement.trim_start_matches('(').trim_start().to_ascii_lowercase();
    let reads = ["select", "with", "values"].iter().any(|word| start.starts_with(word));
    // SQL Server allows no common table expression inside parentheses.
    let fits = reads && !(db_type == DatabaseType::SqlServer && start.starts_with("with"));
    // A line comment at the end would swallow the parenthesis.
    fits.then(|| format!("({statement}\n) thoptera_rows"))
}

const COLUMNS_IN_ONE_STATEMENT: usize = 12;

/// The expressions that describe a column, in a fixed order; `NULL` for what does not apply.
fn describing(db_type: DatabaseType, column: &str, kind: ValueKind) -> [String; 9] {
    let none = || "NULL".to_string();
    let length = match db_type {
        DatabaseType::SqlServer => format!("LEN({column})"),
        DatabaseType::Mysql | DatabaseType::Goldendb | DatabaseType::Doris | DatabaseType::StarRocks => {
            format!("CHAR_LENGTH({column})")
        }
        _ => format!("LENGTH({column})"),
    };
    // SQL Server rounds the average of whole numbers.
    let fraction = if db_type == DatabaseType::SqlServer { " * 1.0" } else { "" };
    let compares = kind != ValueKind::Opaque;
    let ordered = compares && kind != ValueKind::Plain;
    let number = kind == ValueKind::Number;
    let text = kind == ValueKind::Text;
    let when = |yes: bool, expression: String| if yes { expression } else { none() };
    [
        format!("COUNT({column})"),
        when(compares, format!("COUNT(DISTINCT {column})")),
        when(ordered, format!("MIN({column})")),
        when(ordered, format!("MAX({column})")),
        when(number, format!("SUM({column})")),
        when(number, format!("AVG({column}{fraction})")),
        when(text, format!("MIN({length})")),
        when(text, format!("AVG({length}{fraction})")),
        when(text, format!("MAX({length})")),
    ]
}

fn count(value: Option<&Value>) -> Option<u64> {
    Decimal::parse(&shown(value?))?.to_string().parse().ok()
}

/// Lets the database count all rows. Every described column is sent as soon as it is known.
pub async fn profile_on_server(
    state: Arc<AppState>,
    cfg: ConnectionConfig,
    relation: Relation,
    columns: Vec<(String, String)>,
    done: UnboundedSender<ColumnProfile>,
    cancel: CancellationToken,
) -> Result<u64, String> {
    let ask = |sql: String| {
        let schema = Some(relation.schema.clone()).filter(|schema| !schema.is_empty());
        execute_sql(state.clone(), cfg.id.clone(), relation.database.clone(), schema, sql, Some(1000), cancel.clone())
    };
    let quoted = |name: &str| quote_table_identifier(Some(cfg.db_type), name);
    let total = ask(format!("SELECT COUNT(*) FROM {}", relation.rows(""))).await?;
    let total = count(total.rows.first().and_then(|row| row.first())).ok_or("The database returned no row count.")?;
    for some in columns.chunks(COLUMNS_IN_ONE_STATEMENT) {
        let describe = |columns: &[(String, String)], plain: bool| {
            let kind = |ty: &str| if plain { ValueKind::Plain } else { value_kind(ty) };
            let expressions = columns.iter().flat_map(|(name, ty)| describing(cfg.db_type, &quoted(name), kind(ty)));
            let named: Vec<_> =
                expressions.enumerate().map(|(ix, expression)| format!("{expression} AS v{ix}")).collect();
            format!("SELECT {} FROM {}", named.join(", "), relation.rows(""))
        };
        let mut described: Vec<Result<Vec<Value>, String>> = Vec::new();
        match ask(describe(some, false)).await {
            Ok(result) => {
                let row = result.rows.into_iter().next().unwrap_or_default();
                described.extend(row.chunks(9).map(|part| Ok(part.to_vec())));
            }
            Err(error) if cancel.is_cancelled() => return Err(error),
            // One type that cannot be counted must not hide the others.
            Err(_) => {
                for column in some {
                    let mut one = ask(describe(std::slice::from_ref(column), false)).await;
                    if one.is_err() && !cancel.is_cancelled() && value_kind(&column.1) == ValueKind::Text {
                        // A type of the users, such as an enumeration, that has no length.
                        one = ask(describe(std::slice::from_ref(column), true)).await;
                    }
                    if cancel.is_cancelled() {
                        return Err("Cancelled".into());
                    }
                    described.push(one.map(|result| result.rows.into_iter().next().unwrap_or_default()));
                }
            }
        }
        for ((name, data_type), values) in some.iter().zip(described) {
            let kind = value_kind(data_type);
            let mut found = ColumnProfile {
                name: name.clone(),
                data_type: data_type.clone(),
                kind,
                rows: total,
                ..Default::default()
            };
            let values = match values {
                Ok(values) => values,
                Err(error) => {
                    found.problem = Some(error);
                    let _ = done.unbounded_send(found);
                    continue;
                }
            };
            let text = |ix: usize| values.get(ix).filter(|value| !value.is_null()).map(shown);
            let number = |ix: usize| text(ix).and_then(|text| Decimal::parse(&text));
            found.nulls = total.saturating_sub(count(values.first()).unwrap_or(0));
            found.distinct = count(values.get(1).filter(|value| !value.is_null()));
            (found.least, found.greatest) = (text(2), text(3));
            (found.sum, found.average) = (number(4), number(5));
            found.lengths = count(values.get(6)).zip(text(7)).zip(count(values.get(8))).map(|((a, b), c)| {
                (a, Decimal::parse(&b).map_or(b, |average| average.divided_by(1).rounded(6).to_string()), c)
            });
            let column = quoted(name);
            if kind != ValueKind::Opaque && found.nulls < total {
                let sql = format!(
                    "SELECT {column} AS v, COUNT(*) AS n FROM {} GROUP BY {column} ORDER BY COUNT(*) DESC",
                    relation.rows(&format!("{column} IS NOT NULL"))
                );
                match ask(first_rows(&sql, cfg.db_type, FREQUENT)).await {
                    Ok(result) => {
                        let rows = result.rows.iter().take(FREQUENT);
                        found.frequent =
                            rows.filter_map(|row| Some((shown(row.first()?), count(row.get(1))?))).collect();
                    }
                    Err(error) if cancel.is_cancelled() => return Err(error),
                    Err(error) => found.problem = Some(error),
                }
            }
            let ends =
                found.least.as_deref().and_then(Decimal::parse).zip(found.greatest.as_deref().and_then(Decimal::parse));
            if let Some((least, greatest)) = ends.filter(|_| kind == ValueKind::Number) {
                let edges = edges(&least, &greatest);
                if edges.len() > 2 {
                    let cases: Vec<_> = edges[1..edges.len() - 1]
                        .iter()
                        .enumerate()
                        .map(|(ix, edge)| format!("WHEN {column} < {edge} THEN {ix}"))
                        .collect();
                    let sql = format!(
                        "SELECT b, COUNT(*) AS n FROM (SELECT CASE {} ELSE {} END AS b FROM {}) thoptera_buckets GROUP BY b",
                        cases.join(" "),
                        edges.len() - 2,
                        relation.rows(&format!("{column} IS NOT NULL"))
                    );
                    match ask(sql).await {
                        Ok(result) => {
                            let counts = result
                                .rows
                                .iter()
                                .filter_map(|row| {
                                    Some((usize::try_from(count(row.first())?).ok()?, count(row.get(1))?))
                                })
                                .collect();
                            found.histogram = buckets(&edges, &counts);
                        }
                        Err(error) if cancel.is_cancelled() => return Err(error),
                        Err(error) => found.problem = Some(error),
                    }
                }
            }
            let _ = done.unbounded_send(found);
        }
    }
    Ok(total)
}

/// Limits a grouped query. Where DBX does not know how, the row limit of the driver holds.
fn first_rows(sql: &str, db_type: DatabaseType, limit: usize) -> String {
    use dbx_sql::query_result_sql::{PaginatedQuerySqlOptions, build_paginated_query_sql};
    let limited = build_paginated_query_sql(PaginatedQuerySqlOptions {
        original_sql: sql.to_string(),
        database_type: Some(db_type),
        limit,
        offset: 0,
    });
    limited.sql.filter(|_| limited.ok).unwrap_or_else(|| sql.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn loaded_rows_are_described_exactly() {
        let names = ["price".to_string(), "name".into(), "day".into()];
        let types = ["decimal(20,2)".to_string(), "varchar(20)".into(), "date".into()];
        let rows: Vec<Vec<Value>> = serde_json::from_value(json!([
            ["0.10", "ab", "2026-01-02"],
            ["0.20", "ab", null],
            ["12.10", "", "2025-01-02"],
            [null, "wörter", "2025-01-02"]
        ]))
        .unwrap();
        let found = profile_rows(&names, &types, &rows);
        let price = &found[0];
        assert_eq!((price.rows, price.nulls, price.distinct, price.duplicates()), (4, 1, Some(3), Some(0)));
        assert_eq!(price.sum.as_ref().unwrap().to_string(), "12.4");
        assert_eq!(price.average.as_ref().unwrap().to_string(), "4.133333");
        assert_eq!(price.histogram.iter().map(|bucket| bucket.count).sum::<u64>(), 3);
        assert_eq!((price.histogram.len(), price.histogram[0].count, price.histogram[11].count), (12, 2, 1));
        let name = &found[1];
        assert_eq!((name.duplicates(), name.lengths.clone()), (Some(1), Some((0, "2.5".into(), 6))));
        assert_eq!(name.frequent[0], ("ab".into(), 2));
        assert_eq!((found[2].least.as_deref(), found[2].greatest.as_deref()), (Some("2025-01-02"), Some("2026-01-02")));
        assert!(profile_rows(&names, &types, &[])[0].histogram.is_empty());
    }

    #[test]
    fn only_a_single_reading_statement_can_be_counted_by_the_database() {
        let of = |sql| relation_of_query(sql, DatabaseType::Postgres);
        assert_eq!(of("select 1 -- one\n;").as_deref(), Some("(select 1 -- one\n) thoptera_rows"));
        assert!(of("with a as (select 1) select * from a").is_some());
        for sql in ["select 1; select 2", "delete from a", "update a set b = 1", ""] {
            assert!(of(sql).is_none(), "{sql}");
        }
        assert!(relation_of_query("with a as (select 1) select * from a", DatabaseType::SqlServer).is_none());
    }
}
