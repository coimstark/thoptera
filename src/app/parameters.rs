//! Queries with parameters: finds their places in a statement, checks what a person enters for
//! them, and runs the statement with the values beside it. A value is never written into SQL.

use dbx_core::models::connection::DatabaseType;
use dbx_drivers::bound::{BoundValue, Marker, marker};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParameterType {
    #[default]
    Text,
    WholeNumber,
    Number,
    Date,
    DateTime,
    YesNo,
}

impl ParameterType {
    pub const ALL: [(Self, &'static str); 6] = [
        (Self::Text, "Text"),
        (Self::WholeNumber, "Whole number"),
        (Self::Number, "Number"),
        (Self::Date, "Date"),
        (Self::DateTime, "Date and time"),
        (Self::YesNo, "Yes or no"),
    ];

    pub fn example(self) -> &'static str {
        match self {
            Self::Text => "Any text",
            Self::WholeNumber => "42",
            Self::Number => "12.50",
            Self::Date => "2026-12-31",
            Self::DateTime => "2026-12-31 18:30:00",
            Self::YesNo => "yes or no",
        }
    }
}

/// What a query says about one of its parameters. Kept with the saved query.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Parameter {
    /// As it stands in the statement; `1`, `2`, … for places without a name.
    pub name: String,
    #[serde(rename = "type")]
    pub kind: ParameterType,
    pub description: String,
    pub default: Option<String>,
    /// It takes no `NULL`.
    pub required: bool,
}

/// The parameters of a query, and sets of values that are used again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QueryParameters {
    pub parameters: Vec<Parameter>,
    pub sets: Vec<ValueSet>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValueSet {
    pub name: String,
    /// `None` stands for `NULL`.
    pub values: Vec<(String, Option<String>)>,
}

/// Whether the plan of a statement can be asked for with its values beside it. SQL Server and Tibero
/// send further statements around it, which take no values.
pub fn explains(db_type: DatabaseType) -> bool {
    !matches!(marker(db_type), None | Some(Marker::AtP)) && db_type != DatabaseType::Tibero
}

/// A place of a value in a statement: where it stands, and which parameter it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    from: usize,
    to: usize,
    name: String,
}

/// The end of the quoted part, comment or dollar-quoted text that begins at `at`, if one does.
fn skipped(sql: &str, at: usize, db_type: DatabaseType) -> Option<usize> {
    let rest = &sql[at..];
    let until =
        |end: &str, from: usize| rest[from..].find(end).map_or(sql.len(), |found| at + from + found + end.len());
    let first = rest.chars().next()?;
    if rest.starts_with("--") {
        return Some(until("\n", 2));
    }
    if rest.starts_with("/*") {
        return Some(until("*/", 2));
    }
    let mysql = matches!(db_type, DatabaseType::Mysql | DatabaseType::Goldendb);
    if first == '#' && mysql {
        return Some(until("\n", 1));
    }
    if first == '$'
        && let Some(end) = rest[1..].find('$')
        && rest[1..=end].chars().all(|c| c.is_alphanumeric() || c == '_')
        && !rest[1..].starts_with(|c: char| c.is_ascii_digit())
    {
        let tag = &rest[..end + 2];
        return Some(until(tag, tag.len()));
    }
    if first == '[' && db_type == DatabaseType::SqlServer {
        return Some(until("]", 1));
    }
    if !matches!(first, '\'' | '"' | '`') {
        return None;
    }
    let escapes = mysql && first != '`';
    let mut chars = rest.char_indices().skip(1).peekable();
    while let Some((ix, c)) = chars.next() {
        if c == '\\' && escapes {
            chars.next();
        } else if c == first {
            if chars.peek().is_some_and(|(_, next)| *next == first) {
                chars.next();
            } else {
                return Some(at + ix + 1);
            }
        }
    }
    Some(sql.len())
}

/// Finds `:name`, `$1` and `?`. Not `@name`: on MySQL and SQL Server that is a variable.
fn places(sql: &str, db_type: DatabaseType) -> Vec<Place> {
    let mut found = Vec::new();
    // To PostgreSQL and its relatives `?` is an operator of JSON, and their own marker is `$1`.
    let questions_too = marker(db_type) != Some(Marker::Dollar);
    let mut questions = 0;
    let mut at = 0;
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut before = ' ';
    while let Some(c) = sql[at..].chars().next() {
        if let Some(end) = skipped(sql, at, db_type) {
            at = end;
            before = ' ';
            continue;
        }
        let next = at + c.len_utf8();
        let word = &sql[next..next + sql[next..].find(|c: char| !is_word(c)).unwrap_or(sql.len() - next)];
        let named = word.starts_with(|c: char| c.is_alphabetic() || c == '_');
        let place = match c {
            // `a::int` is a cast, `:=` an assignment, `12:30` never stands outside of quotes.
            ':' if named && before != ':' && !is_word(before) => Some(word.to_string()),
            '$' if !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit()) && !is_word(before) => {
                Some(word.to_string())
            }
            // `?1` of SQLite.
            '?' if questions_too && !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit()) => {
                Some(word.to_string())
            }
            '?' if questions_too && !is_word(before) => {
                questions += 1;
                Some(questions.to_string())
            }
            _ => None,
        };
        match place {
            Some(name) => {
                let to =
                    if c == '?' && !word.starts_with(|c: char| c.is_ascii_digit()) { next } else { next + word.len() };
                found.push(Place { from: at, to, name });
                before = 'x';
                at = to;
            }
            None => {
                before = c;
                at = next;
            }
        }
    }
    found
}

/// Only these statements take values. `:NEW` in a trigger, for one, is something else.
fn takes_values(statement: &str) -> bool {
    let statement = dbx_sql::query_execution_sql::strip_sql_comments_and_literals(statement);
    let word = statement.trim_start_matches(|c: char| !c.is_alphabetic()).split(|c: char| !c.is_alphabetic()).next();
    let word = word.unwrap_or_default().to_ascii_lowercase();
    ["select", "with", "insert", "update", "delete", "merge", "values", "call", "exec", "execute", "replace"]
        .contains(&word.as_str())
}

/// Text larger than this is a script and not a query somebody fills in.
const LONGEST: usize = 100_000;

/// The names of the parameters in the order in which they first appear.
pub fn parameter_names(sql: &str, db_type: DatabaseType) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if sql.len() > LONGEST || !sql.contains([':', '?', '$']) || !can_bind(db_type) {
        return names;
    }
    for statement in dbx_sql::sql::split_sql_statements(sql).iter().filter(|statement| takes_values(statement)) {
        for place in places(statement, db_type) {
            if !names.contains(&place.name) {
                names.push(place.name);
            }
        }
    }
    names
}

/// The described parameters of a statement: what was said before about those it still has, and new ones.
pub fn describe(sql: &str, db_type: DatabaseType, known: &[Parameter]) -> Vec<Parameter> {
    let names = parameter_names(sql, db_type).into_iter();
    names
        .map(|name| {
            let before = known.iter().find(|parameter| parameter.name == name).cloned();
            before.unwrap_or_else(|| Parameter { kind: likely_type(&name), name, ..Default::default() })
        })
        .collect()
}

/// A first guess by the name, which a person can change.
fn likely_type(name: &str) -> ParameterType {
    let name = name.to_ascii_lowercase();
    let ends = |words: &[&str]| words.iter().any(|word| name == *word || name.ends_with(&format!("_{word}")));
    if ends(&["at", "time", "timestamp"]) {
        ParameterType::DateTime
    } else if ends(&["date", "day", "from_date", "to_date", "since", "until"]) {
        ParameterType::Date
    } else if ends(&["id", "count", "limit", "year", "month", "number", "no"]) {
        ParameterType::WholeNumber
    } else if ends(&["price", "amount", "total", "rate"]) {
        ParameterType::Number
    } else {
        ParameterType::Text
    }
}

/// Checks a value that was entered. `None` stands for `NULL`.
pub fn value_of(parameter: &Parameter, entered: Option<&str>) -> Result<BoundValue, String> {
    let name = &parameter.name;
    let Some(entered) = entered else {
        if parameter.required {
            return Err(format!("{name} needs a value."));
        }
        return Ok(BoundValue::Null);
    };
    let text = entered.trim();
    let wrong = |what: &str| Err(format!("{name}: {what}, for example {}.", parameter.kind.example()));
    if text.is_empty() && parameter.kind != ParameterType::Text {
        return wrong("enter a value or choose NULL");
    }
    match parameter.kind {
        ParameterType::Text if parameter.required && entered.is_empty() => Err(format!("{name} needs a value.")),
        // Spaces belong to a text.
        ParameterType::Text => Ok(BoundValue::Text(entered.to_string())),
        ParameterType::WholeNumber => text.parse().map(BoundValue::Integer).or_else(|_| wrong("enter a whole number")),
        ParameterType::Number => match super::decimal::Decimal::parse(text) {
            // Written out, because not every server takes `1e3`.
            Some(number) => Ok(BoundValue::Decimal(number.to_string())),
            None => wrong("enter a number with a point"),
        },
        ParameterType::Date => match chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d") {
            Ok(date) => Ok(BoundValue::Date(date.format("%Y-%m-%d").to_string())),
            Err(_) => wrong("enter a date"),
        },
        ParameterType::DateTime => {
            let text = text.replace('T', " ");
            let known = ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%d %H:%M"];
            let parsed = known.iter().find_map(|form| chrono::NaiveDateTime::parse_from_str(&text, form).ok());
            let day = || chrono::NaiveDate::parse_from_str(&text, "%Y-%m-%d").ok()?.and_hms_opt(0, 0, 0);
            match parsed.or_else(day) {
                Some(time) => Ok(BoundValue::Timestamp(time.format("%Y-%m-%d %H:%M:%S%.6f").to_string())),
                None => wrong("enter a date and a time"),
            }
        }
        ParameterType::YesNo => match text.to_ascii_lowercase().as_str() {
            "yes" | "true" | "1" | "y" => Ok(BoundValue::Boolean(true)),
            "no" | "false" | "0" | "n" => Ok(BoundValue::Boolean(false)),
            _ => wrong("enter yes or no"),
        },
    }
}

/// Whether the driver of this database binds values.
pub fn can_bind(db_type: DatabaseType) -> bool {
    marker(db_type).is_some()
}

/// How the place of a value is written. Where a server would guess the type of a text, by the
/// settings of the session or through floating point, the place says it.
fn written(db_type: DatabaseType, place: &str, value: &BoundValue) -> String {
    match (db_type, value) {
        (DatabaseType::Tibero, BoundValue::Date(_)) => format!("TO_DATE({place}, 'YYYY-MM-DD')"),
        (DatabaseType::Tibero, BoundValue::Timestamp(_)) => {
            format!("TO_TIMESTAMP({place}, 'YYYY-MM-DD HH24:MI:SS.FF6')")
        }
        (DatabaseType::Mysql | DatabaseType::Goldendb, BoundValue::Decimal(text)) => {
            format!("CAST({place} AS DECIMAL(65, {}))", decimals(text).min(30))
        }
        (DatabaseType::SqlServer, BoundValue::Decimal(text)) => {
            format!("CAST({place} AS DECIMAL(38, {}))", decimals(text).min(38))
        }
        (DatabaseType::SqlServer, BoundValue::Date(_)) => format!("CAST({place} AS DATE)"),
        (DatabaseType::SqlServer, BoundValue::Timestamp(_)) => format!("CAST({place} AS DATETIME2(6))"),
        _ => place.to_string(),
    }
}

fn decimals(text: &str) -> usize {
    text.split_once('.').map_or(0, |(_, fraction)| fraction.len())
}

/// The statement with the markers of this database, and the values in their order.
pub fn bind(
    sql: &str,
    db_type: DatabaseType,
    values: &[(String, BoundValue)],
) -> Result<(String, Vec<BoundValue>), String> {
    let marker = marker(db_type).ok_or_else(|| {
        format!(
            "The driver for {} cannot bind values, so queries with parameters do not run there.",
            dbx_core::database_manifest::dialect_name(&db_type).unwrap_or(db_type.as_str())
        )
    })?;
    let mut out = String::with_capacity(sql.len() + 16);
    let mut bound: Vec<BoundValue> = Vec::new();
    let mut numbers: Vec<&str> = Vec::new();
    let mut at = 0;
    let places = places(sql, db_type);
    for place in &places {
        let (_, value) = values
            .iter()
            .find(|(name, _)| *name == place.name)
            .ok_or_else(|| format!("{} has no value.", place.name))?;
        out.push_str(&sql[at..place.from]);
        let numbered = match marker {
            Marker::Question => {
                bound.push(value.clone());
                "?".to_string()
            }
            // The same parameter is sent once.
            Marker::Dollar | Marker::AtP => {
                let number = numbers.iter().position(|name| *name == place.name).unwrap_or_else(|| {
                    numbers.push(&place.name);
                    bound.push(value.clone());
                    numbers.len() - 1
                });
                let sign = if marker == Marker::Dollar { "$" } else { "@P" };
                format!("{sign}{}", number + 1)
            }
        };
        out.push_str(&written(db_type, &numbered, value));
        at = place.to;
    }
    out.push_str(&sql[at..]);
    Ok((out, bound))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(sql: &str) -> Vec<String> {
        parameter_names(sql, DatabaseType::Postgres)
    }

    #[test]
    fn only_places_for_values_are_parameters() {
        assert_eq!(
            names("select * from a where b = :from_date and c < :to_date or d = :from_date"),
            ["from_date", "to_date"]
        );
        assert_eq!(parameter_names("select ? , ?", DatabaseType::Mysql), ["1", "2"]);
        assert_eq!(parameter_names("select ?2, ?1", DatabaseType::Sqlite), ["2", "1"]);
        assert_eq!(names("select $2, $1"), ["2", "1"]);
        for sql in [
            "create trigger t before insert on a for each row begin select :new.id; end;",
            "select ':no', \":no\", 'it''s :no' -- :no ?\n /* :no ? */",
            "select a::int, b::text",
            "select $$ :no ? $$, $body$ :no $body$",
            "x := 1",
            "select j ? 'a', j ? key, j ?| array['a'], j ?& array['b'], j->>'a?'",
        ] {
            assert!(names(sql).is_empty(), "{sql}: {:?}", names(sql));
        }
        assert!(parameter_names("select [a:b], '\\' :no'", DatabaseType::SqlServer).contains(&"no".to_string()));
        assert!(parameter_names("select 'a\\' :no' # :no", DatabaseType::Mysql).is_empty());
    }

    #[test]
    fn a_value_never_becomes_part_of_the_statement() {
        let evil = "'; drop table a; --";
        let values =
            [("n".to_string(), BoundValue::Text(evil.into())), ("p".into(), BoundValue::Decimal("1.50".into()))];
        let sql = "select * from a where n = :n and p > :p or n = :n";
        let of = |db_type| bind(sql, db_type, &values).unwrap();
        let (text, bound) = of(DatabaseType::Postgres);
        assert_eq!((text.as_str(), bound.len()), ("select * from a where n = $1 and p > $2 or n = $1", 2));
        let (text, bound) = of(DatabaseType::Mysql);
        assert_eq!(text, "select * from a where n = ? and p > CAST(? AS DECIMAL(65, 2)) or n = ?");
        assert_eq!(bound.len(), 3);
        assert_eq!(
            of(DatabaseType::SqlServer).0,
            "select * from a where n = @P1 and p > CAST(@P2 AS DECIMAL(38, 2)) or n = @P1"
        );
        for db_type in [DatabaseType::Postgres, DatabaseType::Mysql, DatabaseType::SqlServer, DatabaseType::Tibero] {
            assert!(!of(db_type).0.contains("drop"));
        }
        assert!(bind(sql, DatabaseType::Oracle, &values).unwrap_err().contains("cannot bind"));
        assert!(bind("select :other", DatabaseType::Postgres, &values).is_err());
    }

    #[test]
    fn values_are_checked_before_they_are_sent() {
        let of = |kind, text: Option<&str>| {
            value_of(&Parameter { name: "x".into(), kind, required: false, ..Default::default() }, text)
        };
        use ParameterType::*;
        assert_eq!(of(Number, Some("9007199254740993.10")).unwrap(), BoundValue::Decimal("9007199254740993.1".into()));
        assert_eq!(
            of(DateTime, Some("2026-12-31T18:30")).unwrap(),
            BoundValue::Timestamp("2026-12-31 18:30:00.000000".into())
        );
        assert_eq!(of(Text, Some("")).unwrap(), BoundValue::Text(String::new()));
        assert_eq!(of(Date, None).unwrap(), BoundValue::Null);
        for (kind, text) in [
            (Date, "2026-02-30"),
            (Date, "31.12.2026"),
            (WholeNumber, "1.5"),
            (Number, "1,5"),
            (YesNo, "perhaps"),
            (Date, ""),
        ] {
            assert!(of(kind, Some(text)).is_err(), "{text}");
        }
        let needed = Parameter { name: "x".into(), required: true, ..Default::default() };
        assert!(value_of(&needed, None).is_err() && value_of(&needed, Some("")).is_err());
        assert_eq!(
            describe("select :order_date, :id", DatabaseType::Sqlite, &[]).iter().map(|p| p.kind).collect::<Vec<_>>(),
            [Date, WholeNumber]
        );
    }
}
