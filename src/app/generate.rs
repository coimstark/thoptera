//! Makes rows for tests and demonstrations. The same seed makes the same rows. They are written by
//! the import of the engine, with its types, its batches and its report.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::{Days, NaiveDate, NaiveDateTime, TimeDelta};
use dbx_core::connection::AppState;
use dbx_core::db::{ColumnInfo, ForeignKeyInfo, IndexInfo};
use dbx_core::models::connection::ConnectionConfig;
use fake::Fake as _;
use fake::faker::address::en::{CityName, CountryName, StreetName, ZipCode};
use fake::faker::company::en::CompanyName;
use fake::faker::internet::en::{IPv4, SafeEmail, Username};
use fake::faker::job::en::Title;
use fake::faker::lorem::en::Words;
use fake::faker::name::en::{FirstName, LastName, Name};
use fake::faker::phone_number::en::PhoneNumber;
use rand::rngs::StdRng;
use rand::{RngExt as _, SeedableRng as _};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use super::catalog::Place;
use super::{execute_sql, get_columns, list_foreign_keys, list_indexes};
use dbx_sql::sql_dialect::{qualified_table_name, quote_table_identifier};

/// How the values of a column are made. It is written as a short text, such as `number 1..100`.
#[derive(Clone, Debug, PartialEq)]
pub enum Make {
    /// Left to the database: its default, or the number it gives itself.
    Leave,
    Sequence {
        start: i64,
        step: i64,
    },
    /// Whole numbers, or with this many decimals. The bounds are in the last decimal.
    Number {
        from: i64,
        to: i64,
        decimals: u32,
    },
    Date {
        from: NaiveDate,
        to: NaiveDate,
    },
    Moment {
        from: NaiveDate,
        to: NaiveDate,
    },
    Time,
    YesNo,
    /// `#` is a digit, `?` a letter, `*` either of them.
    Pattern(String),
    Choice(Vec<String>),
    Words {
        from: usize,
        to: usize,
    },
    Thing(Thing),
    /// A value that another table has, by its foreign key.
    Reference {
        table: String,
        column: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Thing {
    Name,
    FirstName,
    LastName,
    User,
    Email,
    Phone,
    Company,
    Job,
    City,
    Country,
    Street,
    Zip,
    Ip,
    Uuid,
}

const THINGS: [(&str, Thing); 14] = [
    ("name", Thing::Name),
    ("first name", Thing::FirstName),
    ("last name", Thing::LastName),
    ("user", Thing::User),
    ("email", Thing::Email),
    ("phone", Thing::Phone),
    ("company", Thing::Company),
    ("job", Thing::Job),
    ("city", Thing::City),
    ("country", Thing::Country),
    ("street", Thing::Street),
    ("zip", Thing::Zip),
    ("ip", Thing::Ip),
    ("uuid", Thing::Uuid),
];

/// Every kind of rule with an example, for the list to choose from.
pub const EXAMPLES: [(&str, &str); 25] = [
    ("Leave to the database", "leave"),
    ("Counting up", "sequence 1"),
    ("Whole number", "number 1..1000"),
    ("Number with decimals", "number 0.00..999.99"),
    ("Date", "date 2024-01-01..2026-12-31"),
    ("Date and time", "moment 2024-01-01..2026-12-31"),
    ("Time", "time"),
    ("Yes or no", "yesno"),
    ("Pattern", "pattern ??-####"),
    ("One of a list", "choice new | paid | sent"),
    ("Words", "words 2..6"),
    ("Name", "name"),
    ("First name", "first name"),
    ("Last name", "last name"),
    ("User", "user"),
    ("E-mail", "email"),
    ("Phone", "phone"),
    ("Company", "company"),
    ("Job", "job"),
    ("City", "city"),
    ("Country", "country"),
    ("Street", "street"),
    ("Postal code", "zip"),
    ("IP address", "ip"),
    ("UUID", "uuid"),
];

impl Make {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if let Some((_, thing)) = THINGS.iter().find(|(name, _)| text.eq_ignore_ascii_case(name)) {
            return Ok(Self::Thing(*thing));
        }
        let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let rest = rest.trim();
        let range = || {
            rest.split_once("..").map(|(a, b)| (a.trim(), b.trim())).ok_or(format!("{word} needs a range: from..to"))
        };
        let dates = || {
            let (from, to) = range()?;
            let date = |text: &str| {
                NaiveDate::parse_from_str(text, "%Y-%m-%d").map_err(|_| format!("{text} is no date such as 2026-12-31"))
            };
            let (from, to) = (date(from)?, date(to)?);
            if from > to { Err(format!("{from} is after {to}")) } else { Ok((from, to)) }
        };
        Ok(match word.to_ascii_lowercase().as_str() {
            "leave" | "" => Self::Leave,
            "sequence" => {
                let mut numbers =
                    rest.split_whitespace().map(|n| n.parse::<i64>().map_err(|_| format!("{n} is no number")));
                let start = numbers.next().transpose()?.unwrap_or(1);
                let step = numbers.next().transpose()?.unwrap_or(1);
                if step == 0 {
                    return Err("A sequence with the step 0 does not go on.".into());
                }
                Self::Sequence { start, step }
            }
            "number" => {
                let (from, to) = range()?;
                let decimals = |text: &str| text.split_once('.').map_or(0, |(_, fraction)| fraction.len());
                let decimals = decimals(from).max(decimals(to));
                if decimals > 9 {
                    return Err("At most nine decimals.".into());
                }
                let scaled = |text: &str| {
                    let number = super::decimal::Decimal::parse(text).ok_or(format!("{text} is no number"))?;
                    let digits = number.scaled(decimals as u32);
                    digits.ok_or(format!("{text} is too large"))
                };
                let (from, to) = (scaled(from)?, scaled(to)?);
                if from > to {
                    return Err("The range begins after its end.".into());
                }
                Self::Number { from, to, decimals: decimals as u32 }
            }
            "date" => dates().map(|(from, to)| Self::Date { from, to })?,
            "moment" => dates().map(|(from, to)| Self::Moment { from, to })?,
            "time" => Self::Time,
            "yesno" => Self::YesNo,
            "pattern" if !rest.is_empty() => Self::Pattern(rest.into()),
            "choice" => {
                let list: Vec<_> = rest.split('|').map(|item| item.trim().to_string()).collect();
                if rest.is_empty() {
                    return Err("choice needs a list: a | b | c".into());
                }
                Self::Choice(list)
            }
            "words" => {
                let (from, to) = range()?;
                let number = |text: &str| text.parse::<usize>().map_err(|_| format!("{text} is no number"));
                let (from, to) = (number(from)?, number(to)?);
                if from > to || to > 1000 {
                    return Err("words needs a range up to 1000.".into());
                }
                Self::Words { from, to }
            }
            "reference" => {
                let (table, column) = rest.rsplit_once('.').ok_or("reference needs table.column")?;
                Self::Reference { table: table.trim().into(), column: column.trim().into() }
            }
            _ => return Err(format!("“{text}” is no rule. Choose one from the list.")),
        })
    }
}

impl std::fmt::Display for Make {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let number = |value: i64, decimals: u32| {
            if decimals == 0 {
                return value.to_string();
            }
            let digits = format!("{:0>width$}", value.unsigned_abs(), width = decimals as usize + 1);
            let (whole, fraction) = digits.split_at(digits.len() - decimals as usize);
            format!("{}{whole}.{fraction}", if value < 0 { "-" } else { "" })
        };
        match self {
            Self::Leave => f.write_str("leave"),
            Self::Sequence { start, step: 1 } => write!(f, "sequence {start}"),
            Self::Sequence { start, step } => write!(f, "sequence {start} {step}"),
            Self::Number { from, to, decimals } => {
                write!(f, "number {}..{}", number(*from, *decimals), number(*to, *decimals))
            }
            Self::Date { from, to } => write!(f, "date {from}..{to}"),
            Self::Moment { from, to } => write!(f, "moment {from}..{to}"),
            Self::Time => f.write_str("time"),
            Self::YesNo => f.write_str("yesno"),
            Self::Pattern(text) => write!(f, "pattern {text}"),
            Self::Choice(list) => write!(f, "choice {}", list.join(" | ")),
            Self::Words { from, to } => write!(f, "words {from}..{to}"),
            Self::Thing(thing) => {
                let name = THINGS.iter().find(|(_, known)| known == thing).map_or("name", |(name, _)| name);
                f.write_str(name)
            }
            Self::Reference { table, column } => write!(f, "reference {table}.{column}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColumnRule {
    pub column: String,
    /// The type as the server writes it.
    pub kind: String,
    pub make: Make,
    /// How many of a hundred are `NULL`.
    pub nulls: u8,
    pub unique: bool,
    pub nullable: bool,
    /// In characters.
    pub longest: Option<usize>,
    /// Its values are written without quotes.
    pub numeric: bool,
}

/// What a table wants, and the rules that fit it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recipe {
    pub rules: Vec<ColumnRule>,
    /// Columns that are unique together.
    pub unique: Vec<Vec<String>>,
    /// The columns of each foreign key with those they refer to. They come from one row.
    pub keys: Vec<Vec<(String, String, String)>>,
    /// What the rules do not know.
    pub notes: Vec<String>,
}

fn guess(column: &ColumnInfo, key: Option<&ForeignKeyInfo>, first_free: i64) -> Make {
    let kind = column.data_type.to_lowercase();
    let kind = kind.as_str();
    let has = |words: &[&str]| words.iter().any(|word| kind.contains(word));
    let name = column.name.to_lowercase();
    let named = |words: &[&str]| words.iter().any(|word| name.contains(word));
    let days = |from: (i32, u32, u32), to: (i32, u32, u32)| {
        let date = |(y, m, d)| NaiveDate::from_ymd_opt(y, m, d).expect("a date");
        (date(from), date(to))
    };
    let (from, to) = days((2024, 1, 1), (2026, 12, 31));
    if let Some(key) = key {
        return Make::Reference { table: key.ref_table.clone(), column: key.ref_column.clone() };
    }
    if let Some(values) = column.enum_values.as_ref().filter(|values| !values.is_empty()) {
        return Make::Choice(values.clone());
    }
    if has(&["bool"]) || kind == "bit" || kind == "tinyint(1)" {
        return Make::YesNo;
    }
    let whole = has(&["int", "serial"]) || (has(&["number", "numeric", "decimal"]) && column.numeric_scale == Some(0));
    if whole {
        if column.is_primary_key || column.is_unique {
            return Make::Sequence { start: first_free, step: 1 };
        }
        let most = if has(&["tinyint"]) { 100 } else { 1000 };
        return Make::Number { from: 1, to: most, decimals: 0 };
    }
    if has(&["number", "numeric", "decimal", "money", "real", "double", "float"]) {
        let decimals = column.numeric_scale.unwrap_or(2).clamp(0, 4) as u32;
        // `numeric(4,2)` ends at 99.99.
        let digits = column.numeric_precision.filter(|p| *p > 0).unwrap_or(7).min(7) as u32;
        let to = 10_i64.pow(digits.max(1)) - 1;
        return Make::Number { from: 0, to, decimals };
    }
    if has(&["timestamp", "datetime"]) {
        return Make::Moment { from, to };
    }
    if has(&["date"]) {
        return Make::Date { from, to };
    }
    if kind.starts_with("time") {
        return Make::Time;
    }
    if has(&["uuid", "uniqueidentifier"]) {
        return Make::Thing(Thing::Uuid);
    }
    if has(&["blob", "bytea", "binary", "raw", "image", "json", "xml", "geo", "array", "[]", "vector"]) {
        return Make::Leave;
    }
    let thing = [
        (&["email", "e_mail", "mail"][..], Thing::Email),
        (&["first_name", "firstname", "given"], Thing::FirstName),
        (&["last_name", "lastname", "surname", "family"], Thing::LastName),
        (&["phone", "mobile", "tel"], Thing::Phone),
        (&["company", "firm", "organi"], Thing::Company),
        (&["city", "town"], Thing::City),
        (&["country"], Thing::Country),
        (&["street", "address"], Thing::Street),
        (&["zip", "postal", "postcode"], Thing::Zip),
        (&["login", "user"], Thing::User),
        (&["job", "position"], Thing::Job),
        (&["ip_", "_ip"], Thing::Ip),
        (&["uuid", "guid"], Thing::Uuid),
    ];
    if let Some((_, thing)) = thing.iter().find(|(words, _)| named(words)) {
        return Make::Thing(*thing);
    }
    if named(&["name"]) && !named(&["file", "table", "product", "item"]) {
        return Make::Thing(Thing::Name);
    }
    let longest = column.character_maximum_length.filter(|length| *length > 0).unwrap_or(200);
    if column.is_primary_key || column.is_unique || named(&["code", "sku", "number"]) || longest <= 12 {
        return Make::Pattern("*".repeat(longest.clamp(1, 10) as usize));
    }
    Make::Words { from: 1, to: if longest < 40 { 2 } else { 6 } }
}

/// Reads the table and proposes rules.
pub async fn recipe(
    state: &Arc<AppState>,
    config: &ConnectionConfig,
    place: &Place,
    table: &str,
) -> Result<Recipe, String> {
    let args = || (state.clone(), config.id.clone(), place.database.clone(), place.schema.clone(), table.to_string());
    let (a, b, c, d, e) = args();
    let columns = get_columns(a, b, c, d, e).await?;
    if columns.is_empty() {
        return Err(format!("{table} has no columns, or does not exist."));
    }
    let (a, b, c, d, e) = args();
    let mut notes = Vec::new();
    let keys = list_foreign_keys(a, b, c, d, e).await.unwrap_or_else(|error| {
        notes.push(format!("Foreign keys could not be read: {error}"));
        Vec::new()
    });
    let (a, b, c, d, e) = args();
    let indexes = list_indexes(a, b, c, d, e).await.unwrap_or_else(|error| {
        notes.push(format!("Unique indexes could not be read: {error}"));
        Vec::new()
    });
    let named = Some(place.schema.as_str()).filter(|schema| !schema.is_empty());
    let from = qualified_table_name(Some(config.db_type), named, table);
    let mut rules = Vec::new();
    for column in &columns {
        let key = keys.iter().find(|key| key.column == column.name);
        let extra = column.extra.as_deref().unwrap_or_default().to_lowercase();
        let default = column.column_default.as_deref().unwrap_or_default().to_lowercase();
        let given =
            ["auto_increment", "autoincrement", "identity", "generated"].iter().any(|word| extra.contains(word))
                || default.contains("nextval")
                || column.data_type.to_lowercase().contains("serial");
        let kind = column.data_type.to_lowercase();
        let numeric = ["int", "number", "numeric", "decimal", "money", "real", "double", "float", "serial"]
            .iter()
            .any(|word| kind.contains(word));
        let mut make = if given { Make::Leave } else { guess(column, key, 1) };
        if let Make::Sequence { start, .. } = &mut make {
            // Behind what is there. Only the highest number is asked for.
            let name = quote_table_identifier(Some(config.db_type), &column.name);
            let sql = format!("SELECT MAX({name}) FROM {from}");
            let schema = named.map(str::to_string);
            let (id, database, stop) = (config.id.clone(), place.database.clone(), CancellationToken::new());
            let highest = execute_sql(state.clone(), id, database, schema, sql, None, stop).await?;
            let highest = highest.rows.first().and_then(|row| row.first()).map(|value| match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            });
            *start = highest.and_then(|text| text.parse::<i64>().ok()).map_or(1, |highest| highest.saturating_add(1));
        }
        let alone =
            |index: &&IndexInfo| (index.is_unique || index.is_primary) && index.columns == [column.name.clone()];
        let only_key = column.is_primary_key && columns.iter().filter(|c| c.is_primary_key).count() == 1;
        rules.push(ColumnRule {
            column: column.name.clone(),
            kind: column.data_type.clone(),
            nulls: if column.is_nullable && !column.is_primary_key && make != Make::Leave { 5 } else { 0 },
            unique: only_key || column.is_unique || indexes.iter().any(|index| alone(&index)),
            nullable: column.is_nullable && !column.is_primary_key,
            longest: column.character_maximum_length.and_then(|length| usize::try_from(length).ok()).filter(|l| *l > 0),
            numeric,
            make,
        });
    }
    let mut unique: Vec<Vec<String>> = indexes
        .iter()
        .filter(|index| (index.is_unique || index.is_primary) && index.columns.len() > 1)
        .map(|index| index.columns.clone())
        .collect();
    let primary: Vec<_> = columns.iter().filter(|c| c.is_primary_key).map(|c| c.name.clone()).collect();
    if primary.len() > 1 && !unique.contains(&primary) {
        unique.push(primary);
    }
    let mut grouped: Vec<(String, Vec<(String, String, String)>)> = Vec::new();
    for key in keys {
        let part = (key.column, key.ref_table, key.ref_column);
        match grouped.iter_mut().find(|(name, _)| *name == key.name) {
            // SQLite gives its keys no names. Then each column stands for itself.
            Some((_, parts)) if !key.name.is_empty() => parts.push(part),
            _ => grouped.push((key.name, vec![part])),
        }
    }
    notes.push("Conditions of the table (CHECK) are not known here. The database refuses rows that break them.".into());
    Ok(Recipe { rules, unique, keys: grouped.into_iter().map(|(_, parts)| parts).collect(), notes })
}

/// The rows that foreign keys can refer to: by table and columns.
pub type Parents = HashMap<(String, Vec<String>), Vec<Vec<Value>>>;

const MOST_PARENTS: usize = 10_000;

/// The columns that are filled together from one row of another table.
fn references(recipe: &Recipe) -> Vec<(Vec<usize>, String, Vec<String>)> {
    let mut out: Vec<(Vec<usize>, String, Vec<String>)> = Vec::new();
    let mut taken = HashSet::new();
    let refers = |ix: usize, table: &str, column: &str| matches!(&recipe.rules[ix].make, Make::Reference { table: t, column: c } if t == table && c == column);
    for key in &recipe.keys {
        let places: Option<Vec<usize>> = key
            .iter()
            .map(|(column, table, of)| {
                let ix = recipe.rules.iter().position(|rule| rule.column == *column)?;
                (refers(ix, table, of) && !taken.contains(&ix)).then_some(ix)
            })
            .collect();
        if let Some(places) = places {
            taken.extend(places.iter().copied());
            out.push((places, key[0].1.clone(), key.iter().map(|(_, _, of)| of.clone()).collect()));
        }
    }
    for (ix, rule) in recipe.rules.iter().enumerate() {
        if let Make::Reference { table, column } = &rule.make
            && taken.insert(ix)
        {
            out.push((vec![ix], table.clone(), vec![column.clone()]));
        }
    }
    out
}

/// Reads the keys of the tables that are referred to, and nothing else of them.
pub async fn read_parents(
    state: &Arc<AppState>,
    config: &ConnectionConfig,
    place: &Place,
    recipe: &Recipe,
    cancel: &CancellationToken,
) -> Result<Parents, String> {
    let mut out = Parents::new();
    let schema = Some(place.schema.clone()).filter(|schema| !schema.is_empty());
    for (_, table, columns) in references(recipe) {
        let key = (table.clone(), columns.clone());
        if out.contains_key(&key) {
            continue;
        }
        let quoted: Vec<_> = columns.iter().map(|name| quote_table_identifier(Some(config.db_type), name)).collect();
        let (named, name) = match table.rsplit_once('.') {
            Some((schema, name)) => (Some(schema), name),
            None => (schema.as_deref(), table.as_str()),
        };
        let from = qualified_table_name(Some(config.db_type), named, name);
        let filled = quoted.iter().map(|name| format!("{name} IS NOT NULL")).collect::<Vec<_>>().join(" AND ");
        let sql = format!("SELECT DISTINCT {} FROM {from} WHERE {filled}", quoted.join(", "));
        let (id, database) = (config.id.clone(), place.database.clone());
        let read =
            execute_sql(state.clone(), id, database, schema.clone(), sql, Some(MOST_PARENTS), cancel.clone()).await?;
        out.insert(key, read.rows);
    }
    Ok(out)
}

fn is_text(rule: &ColumnRule) -> bool {
    let kind = rule.kind.to_lowercase();
    ["char", "text", "clob", "string"].iter().any(|word| kind.contains(word))
}

/// One value. `row` counts from 0.
fn value(rule: &ColumnRule, row: u64, rng: &mut StdRng) -> Result<Value, String> {
    let letters: Vec<char> = ('A'..='Z').collect();
    let text = match &rule.make {
        Make::Leave | Make::Reference { .. } => return Ok(Value::Null),
        Make::Sequence { start, step } => {
            let number =
                i64::try_from(row).ok().and_then(|row| row.checked_mul(*step)).and_then(|n| n.checked_add(*start));
            let number = number.ok_or(format!("The sequence of {} ends here.", rule.column))?;
            return Ok(if rule.numeric { Value::from(number) } else { Value::String(number.to_string()) });
        }
        Make::Number { from, to, decimals } => {
            let made = Make::Number { from: rng.random_range(*from..=*to), to: 0, decimals: *decimals }.to_string();
            let digits = made.trim_start_matches("number ").split("..").next().unwrap_or("0").to_string();
            // As text it keeps every digit on its way.
            return Ok(match (*decimals, rule.numeric) {
                (0, true) => Value::from(digits.parse::<i64>().unwrap_or(0)),
                _ => Value::String(digits),
            });
        }
        Make::Date { from, to } => {
            let days = u64::try_from((*to - *from).num_days()).unwrap_or(0);
            (*from + Days::new(rng.random_range(0..=days))).to_string()
        }
        Make::Moment { from, to } => {
            let start = NaiveDateTime::from(*from);
            let seconds = (NaiveDateTime::from(*to) - start).num_seconds() + 86_399;
            (start + TimeDelta::seconds(rng.random_range(0..=seconds))).format("%Y-%m-%d %H:%M:%S").to_string()
        }
        Make::Time => {
            format!("{:02}:{:02}:{:02}", rng.random_range(0..24), rng.random_range(0..60), rng.random_range(0..60))
        }
        Make::YesNo => {
            let yes = rng.random_bool(0.5);
            return Ok(if rule.kind.to_lowercase().contains("bool") {
                Value::Bool(yes)
            } else {
                Value::from(u8::from(yes))
            });
        }
        Make::Pattern(pattern) => pattern
            .chars()
            .map(|c| match c {
                '#' => char::from(b'0' + rng.random_range(0..10)),
                '?' => letters[rng.random_range(0..26)],
                '*' => match rng.random_range(0..36) {
                    digit @ 0..10 => char::from(b'0' + digit),
                    letter => letters[usize::from(letter) - 10],
                },
                c => c,
            })
            .collect(),
        Make::Choice(list) => list[rng.random_range(0..list.len())].clone(),
        Make::Words { from, to } => {
            let count = rng.random_range(*from..=*to);
            let words: Vec<String> = Words(count..count + 1).fake_with_rng(rng);
            words.join(" ")
        }
        Make::Thing(thing) => match thing {
            Thing::Name => Name().fake_with_rng(rng),
            Thing::FirstName => FirstName().fake_with_rng(rng),
            Thing::LastName => LastName().fake_with_rng(rng),
            Thing::User => Username().fake_with_rng(rng),
            // Only domains that nobody can have.
            Thing::Email => SafeEmail().fake_with_rng(rng),
            Thing::Phone => PhoneNumber().fake_with_rng(rng),
            Thing::Company => CompanyName().fake_with_rng(rng),
            Thing::Job => Title().fake_with_rng(rng),
            Thing::City => CityName().fake_with_rng(rng),
            Thing::Country => CountryName().fake_with_rng(rng),
            Thing::Street => {
                let street: String = StreetName().fake_with_rng(rng);
                format!("{} {street}", rng.random_range(1..200))
            }
            Thing::Zip => ZipCode().fake_with_rng(rng),
            Thing::Ip => IPv4().fake_with_rng(rng),
            Thing::Uuid => uuid::Builder::from_random_bytes(rng.random()).into_uuid().to_string(),
        },
    };
    let longest = rule.longest.filter(|_| is_text(rule));
    Ok(Value::String(match longest {
        Some(longest) if text.chars().count() > longest => {
            text.chars().take(longest).collect::<String>().trim_end().into()
        }
        _ => text,
    }))
}

/// Makes `count` rows and hands each over. Columns that are left to the database are not in it.
pub fn make_rows(
    recipe: &Recipe,
    parents: &Parents,
    seed: u64,
    count: u64,
    mut take: impl FnMut(u64, Vec<Value>) -> Result<(), String>,
) -> Result<Vec<String>, String> {
    const TRIES: usize = 200;
    let rng = &mut StdRng::seed_from_u64(seed);
    let made: Vec<usize> = (0..recipe.rules.len()).filter(|ix| recipe.rules[*ix].make != Make::Leave).collect();
    if made.is_empty() {
        return Err("Every column is left to the database. Give at least one a rule.".into());
    }
    for rule in &recipe.rules {
        if rule.nulls > 0 && !rule.nullable {
            return Err(format!("{} cannot be NULL.", rule.column));
        }
    }
    let references = references(recipe);
    let referred: HashSet<usize> = references.iter().flat_map(|(places, ..)| places.iter().copied()).collect();
    let sets: Vec<(Vec<usize>, String)> = recipe
        .rules
        .iter()
        .enumerate()
        .filter(|(ix, rule)| rule.unique && made.contains(ix))
        .map(|(ix, rule)| (vec![ix], rule.column.clone()))
        .chain(recipe.unique.iter().filter_map(|columns| {
            let place = |name: &String| recipe.rules.iter().position(|rule| rule.column == *name);
            let places = columns.iter().map(place).collect::<Option<Vec<_>>>()?;
            places.iter().all(|ix| made.contains(ix)).then(|| (places, columns.join(", ")))
        }))
        .collect();
    let mut seen: Vec<HashSet<String>> = vec![HashSet::new(); sets.len()];
    for row in 0..count {
        let mut tries = 0;
        let values = loop {
            let mut values = vec![Value::Null; recipe.rules.len()];
            for ix in made.iter().filter(|ix| !referred.contains(ix)) {
                let rule = &recipe.rules[*ix];
                if rule.nulls == 0 || rng.random_range(0..100) >= rule.nulls {
                    values[*ix] = value(rule, row, rng)?;
                }
            }
            for (places, table, columns) in &references {
                let nulls = places.iter().map(|ix| recipe.rules[*ix].nulls).max().unwrap_or(0);
                if nulls > 0 && rng.random_range(0..100) < nulls {
                    continue;
                }
                let rows = parents.get(&(table.clone(), columns.clone())).filter(|rows| !rows.is_empty());
                let rows = rows.ok_or(format!("{table} has no rows to refer to. Fill it first."))?;
                let parent = &rows[rng.random_range(0..rows.len())];
                for (ix, value) in places.iter().zip(parent) {
                    values[*ix] = value.clone();
                }
            }
            // `NULL` does not repeat itself.
            let key = |places: &[usize]| {
                let parts: Vec<_> = places.iter().map(|ix| &values[*ix]).collect();
                (!parts.iter().any(|part| part.is_null())).then(|| format!("{parts:?}"))
            };
            let keys: Vec<_> = sets.iter().map(|(places, _)| key(places)).collect();
            let repeated =
                keys.iter().zip(&seen).position(|(key, seen)| key.as_ref().is_some_and(|key| seen.contains(key)));
            let Some(at) = repeated else {
                for (key, seen) in keys.into_iter().zip(&mut seen) {
                    seen.extend(key);
                }
                break values;
            };
            tries += 1;
            if tries == TRIES {
                return Err(format!(
                    "{} has to be unique, and its rule gave no new value after {row} rows. Widen the rule.",
                    sets[at].1
                ));
            }
        };
        take(row, made.iter().map(|ix| values[*ix].clone()).collect())?;
    }
    Ok(made.iter().map(|ix| recipe.rules[*ix].column.clone()).collect())
}

/// The rows as JSON Lines, which the import reads with their types.
pub fn write_rows(
    recipe: &Recipe,
    parents: &Parents,
    seed: u64,
    count: u64,
    path: &std::path::Path,
    cancel: &CancellationToken,
) -> Result<(), String> {
    use std::io::Write as _;
    let failed = |error: std::io::Error| format!("The rows could not be kept: {error}");
    let names: Vec<_> =
        recipe.rules.iter().filter(|rule| rule.make != Make::Leave).map(|rule| rule.column.clone()).collect();
    let mut file = std::io::BufWriter::new(std::fs::File::create(path).map_err(failed)?);
    make_rows(recipe, parents, seed, count, |row, values| {
        if row % 1000 == 0 && cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        let row: Map<String, Value> = names.iter().cloned().zip(values).collect();
        writeln!(file, "{}", Value::Object(row)).map_err(failed)
    })?;
    file.flush().map_err(failed)
}

/// Makes the rows and writes them. Nothing is written before all of them are made.
#[allow(clippy::too_many_arguments)]
pub async fn write_generated(
    state: Arc<AppState>,
    config: ConnectionConfig,
    place: Place,
    table: String,
    recipe: Recipe,
    seed: u64,
    count: u64,
    progress: impl Fn(u64) + Send,
    cancel: CancellationToken,
) -> Result<dbx_core::table_import::TableImportSummary, String> {
    let folder = super::local_engine::Workplace::new()?;
    let path = folder.path().join("rows.jsonl");
    let parents = read_parents(&state, &config, &place, &recipe, &cancel).await?;
    let (file, stop) = (path.clone(), cancel.clone());
    let made = tokio::task::spawn_blocking(move || write_rows(&recipe, &parents, seed, count, &file, &stop));
    made.await.map_err(|error| error.to_string())??;
    let target =
        super::TransferEndpoint { connection_id: config.id.clone(), database: place.database, schema: place.schema };
    let settings = super::admin_ops::ImportSettings { empty_is_null: false, ..Default::default() };
    let (plan, _) = super::admin_ops::plan_import_with(state.clone(), target, table.clone(), path, settings).await?;
    if !plan.table_exists {
        return Err(format!("There is no table {table}."));
    }
    super::admin_ops::run_import_watched(state, plan, move |rows, _| progress(rows), cancel).await
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn rule(column: &str, kind: &str, make: &str) -> ColumnRule {
        ColumnRule {
            column: column.into(),
            kind: kind.into(),
            make: Make::parse(make).expect(make),
            nulls: 0,
            unique: false,
            nullable: true,
            longest: None,
            numeric: kind == "int" || kind == "numeric",
        }
    }

    fn rows(recipe: &Recipe, parents: &Parents, seed: u64, count: u64) -> Result<Vec<Vec<Value>>, String> {
        let mut rows = Vec::new();
        make_rows(recipe, parents, seed, count, |_, row| {
            rows.push(row);
            Ok(())
        })?;
        Ok(rows)
    }

    #[test]
    fn rules_are_read_as_they_are_written() {
        for (_, example) in EXAMPLES {
            assert_eq!(Make::parse(example).expect(example).to_string(), example);
        }
        assert_eq!(Make::parse("number -0.05..1").expect("a range").to_string(), "number -0.05..1.00");
        for wrong in [
            "number 5..1",
            "number a..b",
            "date 2026-02-30..2026-03-01",
            "words 3",
            "sequence 1 0",
            "nonsense",
            "choice",
        ] {
            assert!(Make::parse(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_same_seed_makes_the_same_rows_within_their_bounds() {
        let mut short = rule("code", "varchar(5)", "words 3..3");
        short.longest = Some(5);
        let mut sometimes = rule("note", "text", "name");
        sometimes.nulls = 50;
        let recipe = Recipe {
            rules: vec![
                rule("id", "int", "sequence 10 5"),
                rule("price", "numeric", "number 1.50..2.50"),
                rule("day", "date", "date 2026-01-01..2026-01-03"),
                short,
                sometimes,
                rule("made", "int", "leave"),
                rule("mail", "text", "email"),
            ],
            ..Recipe::default()
        };
        let first = rows(&recipe, &Parents::new(), 7, 300).expect("rows");
        assert_eq!(first, rows(&recipe, &Parents::new(), 7, 300).expect("rows"));
        assert_ne!(first, rows(&recipe, &Parents::new(), 8, 300).expect("rows"));
        assert_eq!((first[0].len(), first[2][0].clone()), (6, json!(20)));
        for row in &first {
            let price: f64 = row[1].as_str().expect("digits").parse().expect("a number");
            assert!((1.5..=2.5).contains(&price));
            assert!(("2026-01-01".."2026-01-04").contains(&row[2].as_str().expect("a day")));
            assert!(row[3].as_str().expect("text").chars().count() <= 5);
            assert!(row[5].as_str().expect("mail").contains("@example."));
        }
        let nulls = first.iter().filter(|row| row[4].is_null()).count();
        assert!((100..200).contains(&nulls), "{nulls} of 300");
    }

    #[test]
    fn keys_refer_to_whole_rows_and_unique_stays_unique() {
        let recipe = Recipe {
            rules: vec![
                rule("a", "int", "reference parents.x"),
                rule("b", "int", "reference parents.y"),
                rule("n", "int", "number 1..4"),
            ],
            unique: vec![vec!["a".into(), "b".into(), "n".into()]],
            keys: vec![vec![("a".into(), "parents".into(), "x".into()), ("b".into(), "parents".into(), "y".into())]],
            notes: Vec::new(),
        };
        let key = ("parents".to_string(), vec!["x".to_string(), "y".to_string()]);
        let parents = Parents::from([(key.clone(), vec![vec![json!(1), json!(2)], vec![json!(3), json!(4)]])]);
        let made = rows(&recipe, &parents, 1, 8).expect("all eight");
        assert!(
            made.iter().all(|row| [(1, 2), (3, 4)].contains(&(row[0].as_i64().unwrap(), row[1].as_i64().unwrap())))
        );
        assert!(rows(&recipe, &parents, 1, 9).unwrap_err().contains("unique"));
        assert!(rows(&recipe, &Parents::from([(key, vec![])]), 1, 1).unwrap_err().contains("no rows"));
    }
}
