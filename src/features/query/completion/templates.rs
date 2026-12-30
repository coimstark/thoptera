//! Statements with fields to fill in, and the way from one field to the next.
//!
//! In a template `${text}` is a field that shows `text` until something is written there.

use std::ops::Range;

use dbx_sql::sql_dialect::{TablePaginationStrategy, quote_table_identifier, table_pagination_strategy};
use dbx_types::models::connection::DatabaseType;

use super::needs_quotes;
use crate::app::NamedColumn;

pub struct Template {
    pub label: String,
    pub about: String,
    pub body: String,
}

/// The text of a template, and where its fields are. The last one is the end of the text.
pub fn parse(body: &str) -> (String, Vec<Range<usize>>) {
    let (mut text, mut fields) = (String::new(), Vec::new());
    let mut rest = body;
    while let Some((before, after)) = rest.split_once("${") {
        text.push_str(before);
        let Some((field, after)) = after.split_once('}') else {
            text.push_str("${");
            rest = after;
            continue;
        };
        fields.push(text.len()..text.len() + field.len());
        text.push_str(field);
        rest = after;
    }
    text.push_str(rest);
    if !fields.is_empty() {
        fields.push(text.len()..text.len());
    }
    (text, fields)
}

/// The fields of an inserted template while somebody fills them in.
#[derive(Debug)]
pub struct Fields {
    ranges: Vec<Range<usize>>,
    at: usize,
}

impl Fields {
    pub fn new(ranges: Vec<Range<usize>>, start: usize) -> Self {
        let ranges = ranges.into_iter().map(|range| range.start + start..range.end + start).collect();
        Self { ranges, at: 0 }
    }

    pub fn current(&self) -> Range<usize> {
        self.ranges[self.at].clone()
    }

    /// The number of the field, and how many there are without the end.
    pub fn progress(&self) -> (usize, usize) {
        (self.at + 1, self.ranges.len() - 1)
    }

    /// Goes to the next field or the one before. `None` before the first.
    pub fn step(&mut self, forward: bool) -> Option<Range<usize>> {
        self.at = if forward { (self.at + 1).min(self.ranges.len() - 1) } else { self.at.checked_sub(1)? };
        Some(self.current())
    }

    pub fn is_done(&self) -> bool {
        self.at + 1 >= self.ranges.len()
    }

    /// The text became `change` bytes longer. `false` if that was not in the current field, or if
    /// the cursor has left it.
    pub fn follow(&mut self, change: isize, cursor: usize) -> bool {
        let field = self.current();
        let Some(end) = field.end.checked_add_signed(change).filter(|end| *end >= field.start) else { return false };
        if !(field.start..=end).contains(&cursor) {
            return false;
        }
        self.ranges[self.at].end = end;
        for later in &mut self.ranges[self.at + 1..] {
            *later = later.start.saturating_add_signed(change)..later.end.saturating_add_signed(change);
        }
        true
    }
}

/// `query`, which sorts its rows, limited to one page. `None` where a statement cannot say that.
fn page(db_type: DatabaseType, query: &str) -> Option<String> {
    use TablePaginationStrategy::*;
    Some(match table_pagination_strategy(Some(db_type)) {
        LimitOffset => format!("{query}\nLIMIT ${{100}} OFFSET ${{0}};"),
        OffsetLimit => format!("{query}\nOFFSET ${{0}} LIMIT ${{100}};"),
        SqlServerTop => format!("{query}\nOFFSET ${{0}} ROWS FETCH NEXT ${{100}} ROWS ONLY;"),
        FetchFirst | Db2FetchFirst => format!("{query}\nOFFSET ${{0}} ROWS FETCH FIRST ${{100}} ROWS ONLY;"),
        Rownum => {
            let query = query.replace('\n', "\n    ");
            format!(
                "SELECT *\nFROM (\n  SELECT q.*, ROWNUM AS row_no\n  FROM (\n    {query}\n  ) q\n  WHERE ROWNUM <= \
                 ${{100}}\n)\nWHERE row_no > ${{0}};"
            )
        }
        _ => return None,
    })
}

/// The types of a number and of a text, where the templates for new tables are known to be right.
fn types(db_type: DatabaseType) -> Option<(&'static str, &'static str)> {
    use DatabaseType::*;
    match db_type {
        Postgres | Mysql | Sqlite | DuckDb | SqlServer => Some(("INTEGER", "VARCHAR(100)")),
        Oracle | Tibero | Dameng | OceanbaseOracle => Some(("NUMBER(10)", "VARCHAR2(100)")),
        _ => None,
    }
}

/// Whether `EXPLAIN` before a query is all it takes, and does not run the query.
fn explains(db_type: DatabaseType) -> bool {
    use DatabaseType::*;
    matches!(db_type, Postgres | Mysql | Sqlite | DuckDb | ClickHouse)
}

/// Templates for any table.
pub fn general(db_type: DatabaseType) -> Vec<Template> {
    let mut out = Vec::new();
    let mut add = |label: &str, about: &str, body: String| {
        out.push(Template { label: label.into(), about: about.into(), body });
    };
    add("SELECT rows", "Reads the rows that meet a condition.", {
        "SELECT ${*}\nFROM ${table}\nWHERE ${condition};".into()
    });
    if let Some(body) = page(db_type, "SELECT *\nFROM ${table}\nORDER BY ${column}") {
        add("SELECT a page of rows", "Reads some of the rows: how many, and how many to leave out before them.", body);
    }
    add("SELECT with INNER JOIN", "Reads matching rows of two tables together.", {
        "SELECT ${a.*, b.*}\nFROM ${table} a\nINNER JOIN ${other_table} b ON ${b.id = a.other_id};".into()
    });
    add(
        "SELECT with LEFT JOIN",
        "Reads every row of a table, with the matching ones of another where there are any.",
        { "SELECT ${a.*, b.*}\nFROM ${table} a\nLEFT JOIN ${other_table} b ON ${b.other_id = a.id};".into() },
    );
    add("SELECT with GROUP BY", "Counts the rows for each value of a column.", {
        "SELECT ${column}, COUNT(*) AS total\nFROM ${table}\nGROUP BY ${column}\nORDER BY total DESC;".into()
    });
    add("WITH a named query", "Gives a query a name, and reads its result like a table.", {
        "WITH ${summary} AS (\n  SELECT ${column}, COUNT(*) AS total\n  FROM ${table}\n  GROUP BY ${column}\n)\nSELECT *\nFROM ${summary}\nORDER BY total DESC;".into()
    });
    if explains(db_type) {
        add("EXPLAIN a query", "Shows how the database would run a query, without running it.", {
            "EXPLAIN SELECT *\nFROM ${table}\nWHERE ${condition};".into()
        });
    }
    add("INSERT a row", "Adds a row.", "INSERT INTO ${table} (${columns})\nVALUES (${values});".into());
    // Here changing and removing rows are statements of another kind.
    if db_type != DatabaseType::ClickHouse {
        add("UPDATE some rows", "Changes the rows that meet the condition.", {
            "UPDATE ${table}\nSET ${column} = ${value}\nWHERE ${condition};".into()
        });
        add("DELETE some rows", "Removes the rows that meet the condition. Try it with SELECT first.", {
            "DELETE FROM ${table}\nWHERE ${condition};".into()
        });
    }
    if let Some((number, text)) = types(db_type) {
        add("CREATE TABLE with a key", "Makes a table with a primary key.", {
            format!("CREATE TABLE ${{table}} (\n  id ${{{number}}} PRIMARY KEY,\n  ${{name}} ${{{text}}} NOT NULL\n);")
        });
        add("CREATE INDEX on a column", "Makes searching by a column faster, and changes a little slower.", {
            "CREATE INDEX ${index_name} ON ${table} (${column});".into()
        });
    }
    out
}

/// Templates for one table, with its own columns and key.
pub fn of_table(db_type: DatabaseType, table: &str, is_table: bool, columns: &[NamedColumn]) -> Vec<Template> {
    // What stands in a template must not look like a field.
    if columns.is_empty() || columns.iter().any(|c| c.name.contains(['$', '{', '}'])) || table.contains(['{', '}']) {
        return Vec::new();
    }
    let written = |name: &str| match needs_quotes(db_type, name) {
        true => quote_table_identifier(Some(db_type), name),
        false => name.to_string(),
    };
    let (name, list) = (written(table), |of: &[&NamedColumn]| {
        of.iter().map(|column| written(&column.name)).collect::<Vec<_>>().join(", ")
    });
    let all: Vec<&NamedColumn> = columns.iter().collect();
    let mut out = vec![Template {
        label: format!("{table}: select rows"),
        about: format!("Reads the columns of {table}."),
        body: format!("SELECT {}\nFROM {name}\nWHERE ${{condition}};", list(&all)),
    }];
    if !is_table {
        return out;
    }
    let given: Vec<&NamedColumn> = columns.iter().filter(|column| !column.generated).collect();
    if !given.is_empty() {
        let values: Vec<_> = given.iter().map(|column| format!("${{{}}}", column.name)).collect();
        out.push(Template {
            label: format!("{table}: insert a row"),
            about: format!("Adds a row to {table}. Columns that the database fills in itself are left out."),
            body: format!("INSERT INTO {name} ({})\nVALUES ({});", list(&given), values.join(", ")),
        });
    }
    let key: Vec<_> = columns.iter().filter(|column| column.primary).collect();
    // Without a key nothing says which columns mean one row.
    if key.is_empty() || db_type == DatabaseType::ClickHouse {
        return out;
    }
    let one: Vec<_> = key.iter().map(|column| format!("{} = ${{{}}}", written(&column.name), column.name)).collect();
    let one = one.join(" AND ");
    if let Some(first) = given.iter().find(|column| !column.primary) {
        out.push(Template {
            label: format!("{table}: update a row"),
            about: format!("Changes the row of {table} with a certain primary key."),
            body: format!("UPDATE {name}\nSET ${{{}}} = ${{value}}\nWHERE {one};", written(&first.name)),
        });
    }
    out.push(Template {
        label: format!("{table}: delete a row"),
        about: format!("Removes the row of {table} with a certain primary key."),
        body: format!("DELETE FROM {name}\nWHERE {one};"),
    });
    out
}
