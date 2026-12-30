//! The keywords and functions of each kind of database.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use dbx_types::models::connection::DatabaseType;

const WORDS: &str = include_str!("words.txt");

/// What a word means, and an example that can be empty.
static HELP: LazyLock<HashMap<&str, (&str, &str)>> = LazyLock::new(|| {
    let lines = include_str!("help.txt").lines().filter(|line| !line.starts_with('#'));
    let parts = lines.filter_map(|line| line.split_once(" | "));
    parts.map(|(word, rest)| (word, rest.split_once(" |").map_or((rest, ""), |(a, b)| (a, b.trim())))).collect()
});

pub fn help(word: &str) -> Option<(&'static str, &'static str)> {
    HELP.get(word).copied()
}

pub struct Words {
    /// Most used first.
    pub keywords: Vec<&'static str>,
    /// How many of `keywords` appear in nearly every query.
    pub frequent: usize,
    /// Names, with what goes between the parentheses.
    pub functions: BTreeMap<&'static str, &'static str>,
}

/// Which lists apply. A later list replaces the functions of an earlier one.
fn families(db_type: DatabaseType) -> &'static [&'static str] {
    use DatabaseType::*;
    match db_type {
        Postgres | Redshift | Gaussdb | OpenGauss | Kingbase | Highgo | Uxdb | Vastbase | Sundb | Kwdb | Gbase8c => {
            &["postgres"]
        }
        Mysql | Goldendb | Gbase | Databend => &["mysql"],
        Doris => &["mysql", "doris"],
        StarRocks => &["mysql", "doris", "starrocks"],
        Sqlite | Rqlite | Turso | CloudflareD1 => &["sqlite"],
        SqlServer => &["sqlserver"],
        Oracle | OceanbaseOracle | Dameng | Yashandb | Oscar | Xugu => &["oracle"],
        Tibero => &["oracle", "tibero"],
        DuckDb => &["duckdb"],
        ClickHouse => &["clickhouse"],
        SapHana => &["saphana"],
        Hive | Spark | Databricks | Impala | Transwarp | Kyuubi | Argo => &["hive"],
        Trino | PrestoSql => &["trino"],
        _ => &[],
    }
}

/// Words of the common list that these databases do not know.
fn unknown(db_type: DatabaseType) -> &'static [&'static str] {
    match families(db_type).first() {
        // The functions at the end were asked for on a Tibero 7 server.
        Some(&"oracle") if db_type == DatabaseType::Tibero => &[
            "LIMIT",
            "TEXT",
            "TIME",
            "BIGINT",
            "BIT",
            "BINARY",
            "RECURSIVE",
            "DEALLOCATE",
            "APPROX_COUNT_DISTINCT",
            "CEILING",
            "NTH_VALUE",
            "STANDARD_HASH",
            "WIDTH_BUCKET",
        ],
        Some(&"oracle") => &["LIMIT", "TEXT", "TIME", "BIGINT", "BIT", "BINARY", "RECURSIVE", "DEALLOCATE"],
        Some(&"sqlserver") => &["LIMIT", "RECURSIVE", "NULLS"],
        Some(&"sqlite") => &[
            "EXTRACT",
            "GREATEST",
            "LEAST",
            "TRUNCATE",
            "REVOKE",
            "ROLE",
            "CALL",
            "PROCEDURE",
            "FUNCTION",
            "SCHEMA",
            "LANGUAGE",
            "RETURNS",
            "ENUM",
            "TYPE",
            "MAXVALUE",
            "ROLLUP",
            "CUBE",
            "GROUPING",
            "LEVEL",
            "VARYING",
            "FETCH",
            "ONLY",
            "PREPARE",
            "EXECUTE",
            "DEALLOCATE",
            "ISOLATION",
            "SERIALIZABLE",
            "REPEATABLE",
            "READ",
            "COMMITTED",
            "UNCOMMITTED",
            "START",
        ],
        _ => &[],
    }
}

/// Functions of MySQL 8 that MariaDB does not have. It is connected as MySQL and says what it is.
pub const NOT_IN_MARIADB: [&str; 12] = [
    "ANY_VALUE",
    "BIN_TO_UUID",
    "FORMAT_BYTES",
    "FORMAT_PICO_TIME",
    "GROUPING",
    "IS_UUID",
    "JSON_SCHEMA_VALID",
    "JSON_SCHEMA_VALIDATION_REPORT",
    "JSON_STORAGE_FREE",
    "JSON_STORAGE_SIZE",
    "REGEXP_LIKE",
    "UUID_TO_BIN",
];

fn section(title: &str) -> impl Iterator<Item = &'static str> {
    let title = format!("[{title}]");
    let lines = WORDS.lines().skip_while(move |line| *line != title).skip(1);
    lines
        .take_while(|line| !line.starts_with('['))
        .flat_map(|line| line.split(';'))
        .map(str::trim)
        .filter(|w| !w.is_empty())
}

impl Words {
    pub fn of(db_type: DatabaseType) -> Self {
        let mut functions = BTreeMap::new();
        let lists = ["common"].into_iter().chain(families(db_type).iter().copied());
        for family in lists.clone() {
            for function in section(&format!("functions {family}")) {
                let (name, rest) = function.split_once('(').unwrap_or((function, ")"));
                functions.insert(name, rest.strip_suffix(')').unwrap_or(rest));
            }
        }
        let mut seen: HashSet<&str> = unknown(db_type).iter().copied().collect();
        functions.retain(|name, _| !seen.contains(name));
        let mut fresh = |word: &&'static str| !functions.contains_key(word) && seen.insert(word);
        let joins = ["LEFT JOIN", "INNER JOIN", "INSERT INTO", "DELETE FROM", "RIGHT JOIN", "FULL JOIN"];
        let mut keywords: Vec<_> = section("keywords frequent").chain(joins).filter(&mut fresh).collect();
        let frequent = keywords.len();
        let more = [
            "SELECT DISTINCT",
            "CROSS JOIN",
            "CREATE TABLE",
            "ALTER TABLE",
            "DROP TABLE",
            "CREATE VIEW",
            "UNION ALL",
            "IS NULL",
            "IS NOT NULL",
        ];
        keywords.extend(more.into_iter().filter(&mut fresh));
        for family in lists {
            keywords.extend(section(&format!("keywords {family}")).filter(&mut fresh));
        }
        Self { keywords, frequent, functions }
    }
}

/// The functions that are suggested for a kind of database.
pub fn functions_of(db_type: DatabaseType, mariadb: bool) -> Vec<&'static str> {
    let all = Words::of(db_type).functions.into_keys();
    all.filter(|name| !(mariadb && NOT_IN_MARIADB.contains(name))).collect()
}

/// Words that cannot name a table or a column without quotes, nor stand for an alias.
static RESERVED: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    "ADD ALL ALTER ANALYZE AND ANY AS ASC BETWEEN BY CASE CAST CHECK COLUMN CONNECT CONSTRAINT CREATE CROSS CURRENT \
     DEFAULT DELETE DESC DISTINCT DO DROP ELSE END EXCEPT EXISTS FETCH FOR FOREIGN FROM FULL GRANT GROUP HAVING IN \
     INDEX INNER INSERT INTERSECT INTO IS JOIN KEY LATERAL LEFT LIKE LIMIT MERGE MINUS NATURAL NOT NULL OFFSET ON OR \
     ORDER OUTER PARTITION PRIMARY PROCEDURE REFERENCES RETURNING RIGHT ROW ROWS SELECT SET SOME START STRAIGHT_JOIN TABLE THEN TO \
     TRIGGER TRUNCATE UNION UNIQUE UPDATE USER USING VALUES VIEW WHEN WHERE WINDOW WITH"
        .split_whitespace()
        .collect()
});

pub fn is_reserved(word: &str) -> bool {
    RESERVED.contains(word.to_ascii_uppercase().as_str())
}
