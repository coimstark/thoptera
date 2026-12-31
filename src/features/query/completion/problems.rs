//! What is wrong with a text before it is sent: names that the database does not have, and
//! conditions that cannot do what they say. Only what is certain is said. Where something was not
//! read, or the text is not understood, there is silence.

use dbx_sql::sql_analysis::{SqlTextSpan, analyze_sql_references};

use super::context::{made, statements};
use super::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub range: Range<usize>,
    pub message: String,
    pub severity: Severity,
    pub fixes: Vec<Fix>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// The server refused it.
    Error,
    Warning,
    /// It works, and may not be meant.
    Notice,
}

/// A text to put in the place of another.
#[derive(Clone, Debug, PartialEq)]
pub struct Fix {
    pub title: String,
    pub range: Range<usize>,
    pub text: String,
}

/// Longer texts are scripts that a program wrote. They are not checked.
const LONGEST_TEXT: usize = 200_000;
const LONGEST_STATEMENT: usize = 20_000;
const MOST_STATEMENTS: usize = 50;

/// Columns that a table has without listing them, and words that only look like columns.
const HIDDEN: [&str; 24] = [
    "ctid",
    "xmin",
    "xmax",
    "cmin",
    "cmax",
    "oid",
    "tableoid",
    "rowid",
    "_rowid_",
    "rownum",
    "level",
    "nextval",
    "currval",
    "user",
    "sysdate",
    "systimestamp",
    "uid",
    "sessiontimezone",
    "dbtimezone",
    "connect_by_isleaf",
    "connect_by_iscycle",
    "ora_rowscn",
    "default",
    "dual",
];
const HIDDEN_TABLES: [&str; 14] = [
    "pg_",
    "sqlite_",
    "information_schema",
    "sys",
    "dba_",
    "all_",
    "user_",
    "v$",
    "gv$",
    "v_$",
    "dual",
    "nls_",
    "duckdb_",
    "#",
];

impl SqlCompletionProvider {
    /// What is wrong in `text`, and what has to be read to say more. The word at `cursor` is still
    /// being typed and is left out.
    pub fn findings(&self, text: &str, cursor: usize) -> (Vec<Finding>, Vec<Need>) {
        let mut out = Vec::new();
        let catalog = self.catalog.borrow();
        let mut needs = Needs { catalog: &catalog, found: Vec::new() };
        if text.len() > LONGEST_TEXT {
            return (out, needs.found);
        }
        needs.ask(Need::Schemas);
        let made = made(text, self.db_type);
        for range in statements(text, self.db_type).into_iter().take(MOST_STATEMENTS) {
            if range.len() > LONGEST_STATEMENT {
                continue;
            }
            let before = out.len();
            let typing = (range.start..=range.end).contains(&cursor);
            self.find_in(&text[range.clone()], typing, &made, &mut needs, &mut out);
            for finding in &mut out[before..] {
                let moved = |at: &Range<usize>| at.start + range.start..at.end + range.start;
                finding.range = moved(&finding.range);
                finding.fixes.iter_mut().for_each(|fix| fix.range = moved(&fix.range));
            }
        }
        out.retain(|finding| {
            finding.severity == Severity::Notice || !(finding.range.start..=finding.range.end).contains(&cursor)
        });
        out.sort_by_key(|finding| finding.range.start);
        out.dedup_by(|a, b| a.range == b.range);
        (out, needs.found)
    }

    fn find_in(&self, text: &str, typing: bool, made: &HashSet<String>, needs: &mut Needs, out: &mut Vec<Finding>) {
        let Some((statement, _)) = Statement::whole(text, 0, self.db_type) else { return };
        let mut found = |range, message: String, severity, fixes| out.push(Finding { range, message, severity, fixes });
        if let Some((range, message)) = statement.unbalanced() {
            // Whoever is typing closes it later.
            if !typing {
                found(range, message.into(), Severity::Warning, Vec::new());
            }
            return;
        }
        for (range, unequal) in statement.null_comparisons() {
            let right = if unequal { "IS NOT NULL" } else { "IS NULL" };
            let message = format!("Nothing is equal or unequal to NULL, so this is never true. Use {right}.");
            let fix = Fix { title: format!("Change to {right}"), range: range.clone(), text: right.into() };
            found(range, message, Severity::Warning, vec![fix]);
        }
        if let Some(range) = statement.changes_all() {
            let message = "Without WHERE this changes every row of the table.";
            found(range, message.into(), Severity::Notice, Vec::new());
        }
        let dialect = serde_json::to_value(self.db_type).ok();
        // Whether the engine's parser understands it: otherwise a word may not be what it seems.
        let Ok(analysis) = analyze_sql_references(text, dialect.as_ref().and_then(|name| name.as_str())) else {
            return;
        };
        if !needs.catalog.known {
            return;
        }
        for source in statement.sources.iter().filter(|source| statement.uses(source)) {
            let Some(range) = statement.table_range(source) else { continue };
            if source.path.len() < 2 && statement.named.iter().any(|named| same(named.name(), &source.path[0])) {
                continue;
            }
            if let Some((message, fixes)) = self.unknown_table(source, &statement, made, needs, &range) {
                found(range, message, Severity::Warning, fixes);
            }
        }
        for unknown in &analysis.unknown_qualifiers {
            let Some(range) = bytes(text, &unknown.span) else { continue };
            let name = unknown.qualifier.trim_matches(['"', '`', '[', ']']);
            let special = ["excluded", "new", "old", "inserted", "deleted"].iter().any(|word| same(word, name));
            let schema = needs.catalog.schemas.iter().any(|schema| same(schema, name));
            let object = needs.table_of(&[name.to_string()]).is_some();
            if special || schema || object || statement.gives(name) || made.contains(&name.to_lowercase()) {
                continue;
            }
            let sources: Vec<String> = statement.sources.iter().map(|source| source.written.clone()).collect();
            let fixes = close(name, sources.iter()).into_iter().map(|close| change(&range, close.clone())).collect();
            found(range, format!("No table of this statement is called {name}."), Severity::Warning, fixes);
        }
        for column in &analysis.columns {
            let Some(range) = bytes(text, &column.span) else { continue };
            let Some((statement, place)) = Statement::whole(text, range.end, self.db_type) else { continue };
            // What the engine calls the column can be more than its last word.
            if !same(&place.typed, &column.name) {
                continue;
            }
            if let Some((message, fixes)) = self.wrong_column(&statement, &place, needs) {
                found(place.range, message, Severity::Warning, fixes);
            }
        }
        // Others give one of the values, or know that a key decides it.
        use DatabaseType::{Oracle, SqlServer, Tibero};
        if matches!(self.db_type, SqlServer | Oracle | Tibero) {
            for violation in &analysis.group_by_violations {
                let Some(range) = bytes(text, &violation.span) else { continue };
                let message = format!(
                    "{} is neither in GROUP BY nor inside an aggregate such as MAX, so it has no single value.",
                    violation.column
                );
                found(range, message, Severity::Warning, Vec::new());
            }
        }
    }

    fn unknown_table(
        &self,
        source: &Source,
        statement: &Statement,
        made: &HashSet<String>,
        needs: &mut Needs,
        range: &Range<usize>,
    ) -> Option<(String, Vec<Fix>)> {
        let name = source.path.last()?;
        let lower = name.to_lowercase();
        let hidden = |name: &str| HIDDEN_TABLES.iter().any(|hidden| name.to_lowercase().starts_with(hidden));
        if source.path.len() > 2 || source.path.iter().any(|part| hidden(part)) || made.contains(&lower) {
            return None;
        }
        // `UPDATE o SET … FROM orders o`
        if statement.sources.iter().any(|other| other.alias.as_deref().is_some_and(|alias| same(alias, name))) {
            return None;
        }
        let catalog = needs.catalog;
        let schema = match &source.path[..] {
            [schema, _] => spelled(catalog.schemas.iter(), schema)?,
            _ => &catalog.home,
        };
        let Some(objects) = catalog.objects.get(schema) else {
            needs.ask(Need::Objects { schema: schema.clone() });
            return None;
        };
        // Nothing at all rather means that it may not be listed.
        if objects.is_empty() || spelled(objects.iter().map(|object| &object.name), name).is_some() {
            return None;
        }
        let relations = objects.iter().filter(|object| {
            let kind = object.kind.to_uppercase();
            kind.contains("TABLE") || kind.contains("VIEW")
        });
        let mut fixes: Vec<Fix> = close(name, relations.map(|object| &object.name))
            .into_iter()
            .map(|close| change(range, self.written(close)))
            .collect();
        if source.path.len() == 1 {
            let elsewhere = catalog.objects.iter().filter(|(other, _)| *other != schema);
            for (other, objects) in elsewhere {
                if let Some(there) = spelled(objects.iter().map(|object| &object.name), name) {
                    fixes.push(change(range, format!("{}.{}", self.written(other), self.written(there))));
                }
            }
        }
        // There a name can also be a synonym for everybody, which is not listed.
        use DatabaseType::*;
        let synonyms = matches!(self.db_type, Oracle | OceanbaseOracle | Dameng | Yashandb | Tibero);
        (!synonyms || !fixes.is_empty()).then(|| (format!("{schema} has no table or view called {name}."), fixes))
    }

    fn wrong_column(&self, statement: &Statement, place: &Place, needs: &mut Needs) -> Option<(String, Vec<Fix>)> {
        let name = &place.typed;
        let text = place.quoted && matches!(self.db_type, DatabaseType::Sqlite);
        if text || statement.is_called(place) || HIDDEN.iter().any(|hidden| same(hidden, name)) {
            return None;
        }
        let is_table = |source: &Source, needs: &mut Needs| {
            let query = source.path.len() == 1 && statement.named.iter().any(|n| same(n.name(), &source.path[0]));
            source.columns.is_empty() && !query && needs.table_of(&source.path).is_some()
        };
        let has = |columns: &Columns| columns.list.iter().any(|column| same(&column.name, name));
        let visible = statement.visible(place);
        match place.qualifier.as_slice() {
            [] => {
                if self.words.functions.keys().any(|function| same(function, name))
                    || statement.gives(name)
                    || visible.is_empty()
                    || visible.iter().any(|source| same(source.name(), name))
                {
                    return None;
                }
                let of: Vec<Columns> = visible.iter().map(|source| needs.columns(statement, source, 0)).collect();
                let owners: Vec<_> = visible.iter().zip(&of).filter(|(_, columns)| has(columns)).collect();
                if owners.is_empty() {
                    let sure =
                        visible.iter().zip(&of).all(|(s, columns)| is_table(s, needs) && !columns.list.is_empty());
                    if !sure {
                        return None;
                    }
                    let names: Vec<&String> = of.iter().flat_map(|columns| &columns.list).map(|c| &c.name).collect();
                    let fixes = close(name, names.into_iter());
                    let fixes = fixes.into_iter().map(|close| change(&place.range, self.written(close))).collect();
                    let tables = visible.iter().map(|source| source.name()).collect::<Vec<_>>().join(", ");
                    return Some((format!("{tables} has no column called {name}."), fixes));
                }
                let beside = statement.beside(place);
                let owners: Vec<_> =
                    owners.iter().filter(|(source, _)| beside.iter().any(|b| std::ptr::eq(*b, **source))).collect();
                let shared = statement.has("USING") || statement.has("NATURAL") || statement.sorts_or_groups(place);
                if owners.len() < 2 || shared || statement.bare(place).is_some() {
                    return None;
                }
                let fixes = owners.iter().map(|(source, _)| {
                    let written = if place.quoted { self.quoted(name) } else { name.clone() };
                    change(&place.range, format!("{}.{written}", source.written))
                });
                let tables = owners.iter().map(|(source, _)| source.name()).collect::<Vec<_>>().join(" and ");
                Some((format!("{name} is in {tables}. Say which one is meant."), fixes.collect()))
            }
            [one] => {
                let source = visible.into_iter().find(|source| same(source.name(), one))?;
                let columns = needs.columns(statement, source, 0);
                if columns.list.is_empty() || has(&columns) || !is_table(source, needs) {
                    return None;
                }
                let fixes = close(name, columns.list.iter().map(|column| &column.name));
                let fixes = fixes.into_iter().map(|close| change(&place.range, self.written(close))).collect();
                Some((format!("{} has no column called {name}.", source.path.join(".")), fixes))
            }
            _ => None,
        }
    }

    fn quoted(&self, name: &str) -> String {
        quote_table_identifier(Some(self.db_type), name)
    }

    /// A name as it has to stand in a statement.
    fn written(&self, name: &str) -> String {
        if needs_quotes(self.db_type, name) { self.quoted(name) } else { name.to_string() }
    }
}

fn change(range: &Range<usize>, to: String) -> Fix {
    Fix { title: format!("Change to {to}"), range: range.clone(), text: to }
}

/// The place of a span, whose lines and columns begin at 1 and count characters.
fn bytes(text: &str, span: &SqlTextSpan) -> Option<Range<usize>> {
    let offset = |line: usize, column: usize| {
        let start = match line.checked_sub(1)? {
            0 => 0,
            before => text.match_indices('\n').nth(before - 1)?.0 + 1,
        };
        let rest = &text[start..];
        Some(start + rest.char_indices().nth(column).map_or(rest.len(), |(at, _)| at))
    };
    let range = offset(span.start_line, span.start_column.checked_sub(1)?)?..offset(span.end_line, span.end_column)?;
    (range.start < range.end).then_some(range)
}

/// The names that `name` may be a slip for, the closest first.
fn close<'a>(name: &str, names: impl Iterator<Item = &'a String>) -> Vec<&'a String> {
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let allowed = if name.len() < 5 { 1 } else { 2 };
    let mut found: Vec<_> = names
        .filter_map(|other| {
            let letters: Vec<char> = other.trim_matches(['"', '`', '[', ']']).to_lowercase().chars().collect();
            // `order` for `orders`, `customer` for `customer_id`
            let begins = name.len() >= 4 && letters.starts_with(&name);
            let far = distance(&name, &letters);
            (far <= allowed || begins).then_some((far, other))
        })
        .collect();
    found.sort();
    found.dedup();
    found.into_iter().take(3).map(|(_, name)| name).collect()
}

/// How many letters have to be changed, added, removed or swapped.
fn distance(a: &[char], b: &[char]) -> usize {
    if a.len().abs_diff(b.len()) > 2 {
        return usize::MAX;
    }
    let mut rows = vec![(0..=b.len()).collect::<Vec<_>>()];
    for (i, x) in a.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, y) in b.iter().enumerate() {
            let last = &rows[i];
            let mut least = (last[j] + usize::from(x != y)).min(last[j + 1] + 1).min(row[j] + 1);
            if i > 0 && j > 0 && a[i - 1] == *y && b[j - 1] == *x {
                least = least.min(rows[i - 1][j - 1] + 1);
            }
            row.push(least);
        }
        rows.push(row);
    }
    rows[a.len()][b.len()]
}
