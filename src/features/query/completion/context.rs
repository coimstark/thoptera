//! What surrounds the cursor in a statement that is still being written. Nothing here fails:
//! unfinished text is the normal case, which is why this is not DBX's parser.

use std::ops::Range;

use dbx_types::models::connection::DatabaseType;

use super::words::is_reserved;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Word,
    /// A name in quotes.
    Quoted,
    Number,
    Text,
    Comment,
    Symbol,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: Kind,
    pub range: Range<usize>,
    /// Text or a comment that goes on, so that its end is still inside it.
    open: bool,
    /// The parentheses that it stands in, or the branch of a `UNION`.
    group: usize,
    /// The group between this parenthesis and the one that closes it.
    opens: usize,
}

fn quotes_with_backslash(db_type: DatabaseType) -> bool {
    use DatabaseType::*;
    matches!(
        db_type,
        Mysql | Goldendb | Gbase | Doris | StarRocks | Databend | ClickHouse | Hive | Spark | Databricks | Bigquery
    )
}

/// The length of `$$…$$` or `$tag$…$tag$` and of its tag, if it ends.
fn dollar_text(text: &str) -> Option<(usize, usize)> {
    let tag = 1 + text[1..].find('$')? + 1;
    let named = text[1..tag - 1]
        .chars()
        .enumerate()
        .all(|(ix, c)| c == '_' || c.is_alphabetic() || (ix > 0 && c.is_alphanumeric()));
    let end = tag + text[tag..].find(&text[..tag])? + tag;
    named.then_some((end, tag))
}

/// `q'[it's]'`: the length up to its end.
fn chosen_quotes(text: &str) -> Option<Option<usize>> {
    let from = 1 + usize::from(text.starts_with(['n', 'N']));
    let mut chars = text.get(from - 1..)?.chars();
    if !matches!(chars.next(), Some('q' | 'Q')) || chars.next() != Some('\'') {
        return None;
    }
    let open = chars.next()?;
    let close = match open {
        '[' => ']',
        '(' => ')',
        '{' => '}',
        '<' => '>',
        other => other,
    };
    let inner = from + 1 + open.len_utf8();
    Some(text[inner..].find(&format!("{close}'")).map(|end| inner + end + close.len_utf8() + 1))
}

/// The tokens around `cursor`: inside the body of a function in `$$` the ones of the body.
fn tokens_at(text: &str, cursor: usize, db_type: DatabaseType) -> Vec<Token> {
    let mut all = tokens(text, db_type);
    let holds = |t: &Token| t.kind == Kind::Text && t.range.start < cursor && cursor < t.range.end;
    while let Some(body) = all.iter().find(|t| holds(t)).map(|t| t.range.clone()) {
        let Some((_, tag)) = Some(&text[body.clone()]).filter(|t| t.starts_with('$')).and_then(dollar_text) else {
            break;
        };
        let inner = body.start + tag..body.end - tag;
        if !(inner.start..=inner.end).contains(&cursor) {
            break;
        }
        all = tokens(&text[inner.clone()], db_type);
        for token in &mut all {
            token.range = token.range.start + inner.start..token.range.end + inner.start;
        }
    }
    all
}

pub fn tokens(text: &str, db_type: DatabaseType) -> Vec<Token> {
    use DatabaseType::*;
    let backslash = quotes_with_backslash(db_type);
    // Here `"` writes text, not a name.
    let double_is_text = backslash && db_type != ClickHouse;
    let hash_comment = matches!(db_type, Mysql | Goldendb | Gbase | Doris | StarRocks);
    let hash_name = matches!(db_type, Oracle | OceanbaseOracle | Dameng | Yashandb | Tibero | SqlServer);
    let brackets = matches!(db_type, SqlServer | Sqlite | Access);
    let chooses_quotes = matches!(db_type, Oracle | OceanbaseOracle | Dameng | Yashandb | Tibero);
    let dollars = matches!(
        db_type,
        Postgres | Redshift | Gaussdb | OpenGauss | Kingbase | Highgo | Uxdb | Vastbase | Sundb | Kwdb | DuckDb
    );
    let in_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$' || (hash_name && c == '#');

    let mut out = Vec::new();
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        let until = |end: Option<usize>| end.map_or((rest.len(), true), |end| (end, false));
        let (kind, (len, open)) = if c.is_whitespace() {
            at += c.len_utf8();
            continue;
        } else if rest.starts_with("--") || (hash_comment && c == '#') {
            (Kind::Comment, (rest.find('\n').unwrap_or(rest.len()), true))
        } else if rest.starts_with("/*") {
            (Kind::Comment, until(rest.find("*/").map(|end| end + 2)))
        } else if let Some(end) = chooses_quotes.then(|| chosen_quotes(rest)).flatten() {
            (Kind::Text, until(end))
        } else if let Some((end, _)) = (dollars && c == '$').then(|| dollar_text(rest)).flatten() {
            (Kind::Text, (end, false))
        } else if c == '\'' || (c == '"' && double_is_text) {
            (Kind::Text, until(closing(rest, c, backslash)))
        } else if c == '"' || c == '`' || (brackets && c == '[') {
            // A name does not reach over the end of a line: the quote was just opened.
            let line = &rest[..rest.find('\n').unwrap_or(rest.len())];
            let close = if c == '[' { ']' } else { c };
            let word = 1 + line[1..].find(|c| !in_word(c)).unwrap_or(line.len() - 1);
            closing(line, close, false).map_or((Kind::Quoted, (word, true)), |end| (Kind::Quoted, (end, false)))
        } else if c.is_ascii_digit() {
            (Kind::Number, (rest.find(|c| !in_word(c) && c != '.').unwrap_or(rest.len()), false))
        } else if in_word(c) {
            (Kind::Word, (rest.find(|c| !in_word(c)).unwrap_or(rest.len()), false))
        } else {
            (Kind::Symbol, (c.len_utf8(), false))
        };
        out.push(Token { kind, range: at..at + len, open, group: 0, opens: 0 });
        at += len;
    }
    out
}

/// The length up to the closing quote. A doubled quote does not close.
fn closing(text: &str, quote: char, backslash: bool) -> Option<usize> {
    let mut chars = text.char_indices().skip(1).peekable();
    while let Some((ix, c)) = chars.next() {
        if backslash && c == '\\' {
            chars.next();
        } else if c == quote && chars.next_if(|(_, next)| *next == quote).is_none() {
            return Some(ix + c.len_utf8());
        }
    }
    None
}

/// What belongs where the cursor is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expects {
    Statement,
    Table,
    Value,
    /// Something complete stands before it: a keyword goes on.
    Keyword,
    /// A table or a column stands before it that has no other name yet, as in `FROM orders o`.
    /// The word can be that name, so nothing may be suggested that Enter would put in its place.
    Name,
}

/// What a word in a `JOIN` can bring with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    /// The table to join: it can come with its condition.
    Table,
    /// The condition after `ON`.
    Condition,
}

/// A name in a statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    pub text: String,
    /// As it stands there. Written another way it could be another name: without quotes many
    /// databases turn it into upper or lower case.
    pub written: String,
}

/// Places where columns stand alone, without their table.
pub enum Bare<'a> {
    /// `USING (…)`: what both sides of the join have.
    Shared(&'a Source, Vec<&'a Source>),
    /// The columns that a statement writes to, and those that stand there already.
    Target(&'a Source, Vec<String>),
}

/// A table that a statement names, or a query in its place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub path: Vec<String>,
    pub alias: Option<String>,
    /// [`Self::name`] as it stands in the statement.
    pub written: String,
    /// The tokens of a query in parentheses.
    pub body: Option<Range<usize>>,
    /// Names given to the columns of `body`.
    pub columns: Vec<Name>,
    /// Whether `body` sees the tables before it.
    lateral: bool,
    group: usize,
    /// The word before it: `FROM`, `JOIN`, a comma…
    at: usize,
    /// The last part of `path`, if it has one.
    table: Option<usize>,
    /// The word that gives it its name, if there is one.
    called: Option<usize>,
}

impl Source {
    /// The name that qualifies its columns.
    pub fn name(&self) -> &str {
        self.alias.as_deref().or(self.path.last().map(String::as_str)).unwrap_or_default()
    }
}

pub struct Statement<'a> {
    text: &'a str,
    tokens: Vec<Token>,
    /// The group that encloses each group.
    parents: Vec<Option<usize>>,
    pub sources: Vec<Source>,
    /// Queries named by `WITH`.
    pub named: Vec<Source>,
}

/// The word at the cursor.
#[derive(Debug)]
pub struct Place {
    /// All of the word, also what follows the cursor.
    pub range: Range<usize>,
    /// The word without its quotes.
    pub typed: String,
    pub quoted: bool,
    /// The names before it that end in a dot.
    pub qualifier: Vec<String>,
    pub expects: Expects,
    group: usize,
    /// The words before and after, for keywords of several words.
    before: usize,
    after: usize,
    /// The first word of the name, with what qualifies it.
    start: usize,
}

/// Words after a table that are no name for it, although they could be one.
const NO_ALIAS: [&str; 13] = [
    "FINAL",
    "PREWHERE",
    "QUALIFY",
    "TABLESAMPLE",
    "SAMPLE",
    "PIVOT",
    "UNPIVOT",
    "FORCE",
    "IGNORE",
    "ASOF",
    "SEMI",
    "ANTI",
    "POSITIONAL",
];

const SET_OPERATORS: [&str; 4] = ["UNION", "INTERSECT", "EXCEPT", "MINUS"];

impl<'a> Statement<'a> {
    /// The statement at `cursor` and the word there. `None` where nothing is to be suggested:
    /// in text, comments, numbers, parameters and new names.
    pub fn at(text: &'a str, cursor: usize, db_type: DatabaseType) -> Option<(Self, Place)> {
        let (mut st, place) = Self::read(text, cursor, db_type)?;
        // What is being typed is not a table yet.
        st.find_sources(Some(&place.range));
        Some((st, place))
    }

    /// The same for a statement that nobody is typing: the word at `cursor` counts like the others.
    pub fn whole(text: &'a str, cursor: usize, db_type: DatabaseType) -> Option<(Self, Place)> {
        let (mut st, place) = Self::read(text, cursor, db_type)?;
        st.find_sources(None);
        Some((st, place))
    }

    fn read(text: &'a str, cursor: usize, db_type: DatabaseType) -> Option<(Self, Place)> {
        let all = tokens_at(text, cursor, db_type);
        let inside = |t: &Token| t.range.start < cursor && (cursor < t.range.end || (t.open && cursor == t.range.end));
        if all.iter().any(|t| matches!(t.kind, Kind::Text | Kind::Comment) && inside(t)) {
            return None;
        }
        let is_end = |t: &Token| t.kind == Kind::Symbol && &text[t.range.clone()] == ";";
        let first = all.iter().rposition(|t| t.range.end <= cursor && is_end(t)).map_or(0, |ix| ix + 1);
        let last = all.iter().position(|t| t.range.start >= cursor && is_end(t)).unwrap_or(all.len());
        let tokens = all[first..last].iter().filter(|t| t.kind != Kind::Comment).cloned().collect();
        let mut st = Self { text, tokens, parents: vec![None], sources: Vec::new(), named: Vec::new() };
        st.find_groups();
        let place = st.place(cursor)?;
        Some((st, place))
    }

    fn str(&self, ix: usize) -> &'a str {
        self.tokens.get(ix).map_or("", |t| &self.text[t.range.clone()])
    }

    fn kind(&self, ix: usize) -> Option<Kind> {
        self.tokens.get(ix).map(|t| t.kind)
    }

    fn is(&self, ix: usize, word: &str) -> bool {
        self.kind(ix) != Some(Kind::Quoted) && self.str(ix).eq_ignore_ascii_case(word)
    }

    fn any(&self, ix: usize, words: &[&str]) -> bool {
        words.iter().any(|word| self.is(ix, word))
    }

    fn is_name(&self, ix: usize) -> bool {
        match self.kind(ix) {
            Some(Kind::Quoted) => true,
            Some(Kind::Word) => !is_reserved(self.str(ix)),
            _ => false,
        }
    }

    fn unquoted(&self, ix: usize) -> String {
        let text = self.str(ix);
        let Some(quote) = text.chars().next().filter(|_| self.kind(ix) == Some(Kind::Quoted)) else {
            return text.to_string();
        };
        let close = if quote == '[' { ']' } else { quote };
        let inner = &text[1..];
        let inner = if self.tokens[ix].open { inner } else { inner.strip_suffix(close).unwrap_or(inner) };
        inner.replace(&format!("{close}{close}"), &close.to_string())
    }

    fn find_groups(&mut self) {
        let mut stack = vec![0];
        for ix in 0..self.tokens.len() {
            let top = *stack.last().unwrap_or(&0);
            if self.is(ix, ")") && stack.len() > 1 {
                stack.pop();
            }
            if self.any(ix, &SET_OPERATORS) {
                self.parents.push(self.parents[top]);
                stack.pop();
                stack.push(self.parents.len() - 1);
            }
            let group = *stack.last().unwrap_or(&0);
            self.tokens[ix].group = group;
            if self.is(ix, "(") {
                // `FROM (a JOIN b ON …) JOIN c`: these parentheses hide nothing.
                let opens = if self.groups_tables(ix) {
                    group
                } else {
                    self.parents.push(Some(group));
                    self.parents.len() - 1
                };
                self.tokens[ix].opens = opens;
                stack.push(opens);
            }
        }
    }

    /// Whether the parenthesis at `ix` stands around tables of `FROM` and not around a query.
    fn groups_tables(&self, ix: usize) -> bool {
        let first = (ix + 1..self.tokens.len()).find(|ix| self.str(*ix) != "(");
        let is_query = first.is_some_and(|ix| self.any(ix, &["SELECT", "WITH", "VALUES", "TABLE", "FROM"]));
        !is_query && ix.checked_sub(1).is_some_and(|before| self.precedes_table(before))
    }

    /// Whether a table follows what stands at `ix`.
    fn precedes_table(&self, ix: usize) -> bool {
        let token = &self.tokens[ix];
        match token.kind {
            Kind::Word => self.introduces_table(ix),
            Kind::Symbol if self.str(ix) == "," => self.in_from(ix, token.group),
            Kind::Symbol if self.str(ix) == "(" => token.opens == token.group && self.groups_tables(ix),
            _ => false,
        }
    }

    fn name_at(&self, ix: usize) -> Name {
        Name { text: self.unquoted(ix), written: self.str(ix).to_string() }
    }

    /// The names between the parenthesis at `open` and its end.
    fn names_in(&self, open: usize) -> Vec<usize> {
        (open + 1..self.closing(open)).filter(|ix| self.is_name(*ix)).collect()
    }

    fn place(&self, cursor: usize) -> Option<Place> {
        let touching = |t: &Token| t.range.start < cursor && cursor <= t.range.end;
        let next = self.tokens.iter().position(|t| t.range.end > cursor).unwrap_or(self.tokens.len());
        let dot = |ix: usize| ix > 0 && self.str(ix - 1) == ".";
        let (word, before, after) = match self.tokens.iter().position(touching) {
            Some(ix) if matches!(self.tokens[ix].kind, Kind::Word | Kind::Quoted) => (Some(ix), ix, ix + 1),
            Some(ix) if self.tokens[ix].kind == Kind::Number => return None,
            // `x.|name`
            Some(ix) if self.str(ix) == "." && self.tokens.get(ix + 1).is_some_and(|t| t.range.start == cursor) => {
                (matches!(self.tokens[ix + 1].kind, Kind::Word | Kind::Quoted).then_some(ix + 1), ix + 1, ix + 2)
            }
            _ => (None, next, next),
        };
        let mut start = before;
        let mut qualifier = Vec::new();
        let touches = |ix: usize, end: usize| self.tokens[ix].range.end == end;
        let mut end = word.map_or(cursor, |ix| self.tokens[ix].range.start);
        while dot(start) && touches(start - 1, end) {
            if start < 2 || !matches!(self.kind(start - 2), Some(Kind::Word | Kind::Quoted)) {
                return None;
            }
            if !touches(start - 2, self.tokens[start - 1].range.start) {
                return None;
            }
            qualifier.insert(0, self.unquoted(start - 2));
            start -= 2;
            end = self.tokens[start].range.start;
        }
        // `:parameter` and `@variable`, but not the type in `value::type`.
        let previous = start.checked_sub(1).filter(|ix| touches(*ix, end)).map(|ix| self.str(ix));
        let cast = start >= 2 && self.str(start - 2) == ":";
        if previous == Some("@") || (previous == Some(":") && !cast) {
            return None;
        }
        let group = match start.checked_sub(1) {
            Some(ix) if self.str(ix) == "(" => Some(self.tokens[ix].opens),
            Some(ix) => Some(self.tokens[ix].group),
            None => Some(0),
        };
        let group = word.map(|ix| self.tokens[ix].group).or(group).unwrap_or(0);
        let typed = word.map(|ix| self.unquoted(ix)).unwrap_or_default();
        let mut expects = self.expects(start, group)?;
        if expects == Expects::Keyword && self.takes_name(start - 1, group) {
            // Most such names are a single letter, and no keyword is.
            if typed.chars().count() == 1 {
                return None;
            }
            expects = Expects::Name;
        }
        Some(Place {
            range: word.map_or(cursor..cursor, |ix| self.tokens[ix].range.clone()),
            typed,
            quoted: word.is_some_and(|ix| self.tokens[ix].kind == Kind::Quoted),
            qualifier,
            expects,
            group,
            before,
            after,
            start,
        })
    }

    /// Whether the group reads from tables. `EXTRACT(year FROM d)` does not.
    fn is_query(&self, before: usize, group: usize) -> bool {
        (0..before).any(|ix| self.tokens[ix].group == group && self.any(ix, &["SELECT", "DELETE", "UPDATE", "MERGE"]))
    }

    /// Whether a table follows the word at `ix`.
    fn introduces_table(&self, ix: usize) -> bool {
        let previous = |words: &[&str]| ix > 0 && self.any(ix - 1, words);
        if self.is(ix, "FROM") {
            return ix == 0 || self.is_query(ix, self.tokens[ix].group) && !previous(&["DISTINCT"]);
        }
        if self.is(ix, "UPDATE") {
            return !previous(&["FOR", "ON", "DO", "KEY", "THEN", "OR", "BEFORE", "AFTER"]);
        }
        if self.is(ix, "USING") {
            return self.str(ix + 1) != "(" && self.is_query(ix, self.tokens[ix].group);
        }
        self.any(ix, &["JOIN", "INTO", "TABLE"])
            || (self.is(ix, "STRAIGHT_JOIN") && !previous(&["SELECT", "DISTINCT", "ALL"]))
            || (self.is(ix, "APPLY") && previous(&["CROSS", "OUTER"]))
            || (self.any(ix, &["ONLY", "LATERAL"]) && previous(&["FROM", "JOIN", "UPDATE"]))
            || (ix == 0 && self.any(ix, &["DESC", "DESCRIBE", "TRUNCATE"]))
    }

    /// The word that starts the clause at `before`.
    fn clause(&self, before: usize, group: usize) -> &'a str {
        const CLAUSES: [&str; 16] = [
            "SELECT",
            "FROM",
            "JOIN",
            "STRAIGHT_JOIN",
            "APPLY",
            "ON",
            "USING",
            "WHERE",
            "HAVING",
            "BY",
            "SET",
            "VALUES",
            "INTO",
            "RETURNING",
            "LIMIT",
            "WITH",
        ];
        (0..before)
            .rev()
            .filter(|ix| self.tokens[*ix].group == group)
            .find(|ix| self.any(*ix, &CLAUSES))
            .map_or("", |ix| self.str(ix))
    }

    fn in_from(&self, before: usize, group: usize) -> bool {
        let clause = self.clause(before, group);
        clause.eq_ignore_ascii_case("FROM") && self.is_query(before, group)
    }

    /// Whether what ends at `last` can be followed by a name of its own without `AS`.
    fn takes_name(&self, last: usize, group: usize) -> bool {
        let mut first = last;
        if self.is_name(last) {
            while first >= 2 && self.str(first - 1) == "." {
                first -= 2;
            }
        } else if self.str(last) != ")" && !matches!(self.kind(last), Some(Kind::Number)) {
            return false;
        }
        let Some(before) = first.checked_sub(1) else { return false };
        let has_one = self.is_name(last) && (self.is_name(before) || self.str(before) == ")" || self.is(before, "AS"));
        let clause = self.clause(last, group);
        !has_one
            && (self.is(before, "UPDATE")
                || ["SELECT", "FROM", "JOIN", "STRAIGHT_JOIN", "APPLY"].iter().any(|c| clause.eq_ignore_ascii_case(c)))
    }

    fn expects(&self, start: usize, group: usize) -> Option<Expects> {
        let Some(last) = start.checked_sub(1) else { return Some(Expects::Statement) };
        let expects = match self.tokens[last].kind {
            _ if self.precedes_table(last) => Expects::Table,
            // `EXTRACT(YEAR FROM …)`, `IS DISTINCT FROM …`
            Kind::Word if self.is(last, "FROM") => Expects::Value,
            Kind::Word if self.is(last, "AS") => {
                // A new name follows, unless this is `CAST(x AS type)` or the start of a query.
                let clause = self.clause(last, group);
                let new = ["SELECT", "FROM", "JOIN", "RETURNING"].iter().any(|c| clause.eq_ignore_ascii_case(c));
                if new {
                    return None;
                }
                Expects::Statement
            }
            Kind::Word
                if self.any(last, &["BEGIN", "EXPLAIN", "THEN", "ELSE"]) && !self.any(0, &["SELECT", "WITH"]) =>
            {
                Expects::Statement
            }
            Kind::Word
                if self.any(
                    last,
                    &[
                        "SELECT",
                        "DISTINCT",
                        "ALL",
                        "WHERE",
                        "AND",
                        "OR",
                        "NOT",
                        "ON",
                        "HAVING",
                        "BY",
                        "SET",
                        "WHEN",
                        "THEN",
                        "ELSE",
                        "CASE",
                        "BETWEEN",
                        "LIKE",
                        "IN",
                        "RETURNING",
                        "USING",
                        "LIMIT",
                    ],
                ) =>
            {
                Expects::Value
            }
            Kind::Symbol => match self.str(last) {
                ")" => Expects::Keyword,
                // All columns, or a multiplication.
                "*" if last == 0 || self.any(last - 1, &["SELECT", "DISTINCT", "ALL", ",", ".", "("]) => {
                    Expects::Keyword
                }
                _ => Expects::Value,
            },
            _ => Expects::Keyword,
        };
        Some(expects)
    }

    fn find_sources(&mut self, typing: Option<&Range<usize>>) {
        let skip = |ix: usize| Some(&self.tokens[ix].range) == typing;
        let (mut sources, mut named) = (Vec::new(), Vec::new());
        for ix in 0..self.tokens.len() {
            let token = &self.tokens[ix];
            if token.kind == Kind::Word && self.is(ix, "AS") && self.names_queries(ix) {
                named.extend(self.named_query(ix));
            }
            if !self.precedes_table(ix) {
                continue;
            }
            let mut at = ix + 1;
            let mut lateral = self.is(ix, "APPLY") || self.is(ix, "LATERAL") || self.is(at, "LATERAL");
            while self.any(at, &["ONLY", "LATERAL", "IF", "NOT", "EXISTS"]) {
                at += 1;
            }
            let (mut path, mut body, mut written, mut table) = (Vec::new(), None, String::new(), None);
            if self.str(at) == "(" {
                // What stands in them comes later.
                if self.groups_tables(at) {
                    continue;
                }
                let end = self.closing(at);
                body = Some(at + 1..end);
                at = end + 1;
            } else {
                while self.is_name(at) && !skip(at) {
                    path.push(self.unquoted(at));
                    written = self.str(at).to_string();
                    table = Some(at);
                    at += 1;
                    if self.str(at) != "." {
                        break;
                    }
                    at += 1;
                }
                // A function, or an unfinished name.
                let columns = self.is(ix, "INTO") || self.is(ix, "TABLE");
                if path.is_empty() || self.str(at.saturating_sub(1)) == "." || (self.str(at) == "(" && !columns) {
                    continue;
                }
            }
            at += usize::from(self.is(at, "AS"));
            let named =
                self.is_name(at) && !skip(at) && !(self.kind(at) == Some(Kind::Word) && self.any(at, &NO_ALIAS));
            let alias = named.then(|| self.unquoted(at));
            let mut columns = Vec::new();
            if named {
                written = self.str(at).to_string();
                if self.str(at + 1) == "(" && !self.any(ix, &["INTO", "TABLE"]) {
                    columns = self.names_in(at + 1).into_iter().map(|ix| self.name_at(ix)).collect();
                }
            }
            lateral &= body.is_some();
            let called = named.then_some(at).or(table);
            let group = token.group;
            sources.push(Source { path, alias, written, body, columns, lateral, group, at: ix, table, called });
        }
        (self.sources, self.named) = (sources, named);
    }

    /// Whether the `AS` at `ix` stands between a name and its query in `WITH`.
    fn names_queries(&self, ix: usize) -> bool {
        let group = self.tokens[ix].group;
        let mut mine = (0..ix).rev().filter(|ix| self.tokens[*ix].group == group);
        mine.find(|ix| self.any(*ix, &["WITH", "SELECT", "FROM", "INSERT", "UPDATE", "DELETE", "MERGE", "TABLE"]))
            .is_some_and(|ix| self.is(ix, "WITH"))
    }

    /// `name [(columns)] AS [[NOT] MATERIALIZED] (query)`, from its `AS`.
    fn named_query(&self, at: usize) -> Option<Source> {
        let mut name = at.checked_sub(1)?;
        let mut columns = Vec::new();
        if self.str(name) == ")" {
            let open = (0..name).rev().find(|ix| self.str(*ix) == "(" && self.closing(*ix) == name)?;
            columns = self.names_in(open).into_iter().map(|ix| self.name_at(ix)).collect();
            name = open.checked_sub(1)?;
        }
        let open =
            (at + 1..at + 4).find(|ix| !self.any(*ix, &["NOT", "MATERIALIZED"])).filter(|ix| self.str(*ix) == "(")?;
        let body = Some(open + 1..self.closing(open));
        let group = self.tokens[at].group;
        let Name { text, written } = self.name_at(name);
        self.is_name(name).then(|| Source {
            path: vec![text],
            alias: None,
            written,
            body,
            columns,
            lateral: false,
            group,
            at,
            table: None,
            called: Some(name),
        })
    }

    /// The parenthesis that closes the one at `open`, or the end.
    fn closing(&self, open: usize) -> usize {
        let mut depth = 0;
        for ix in open..self.tokens.len() {
            match self.str(ix) {
                "(" => depth += 1,
                ")" if depth == 1 => return ix,
                ")" => depth -= 1,
                _ => {}
            }
        }
        self.tokens.len()
    }

    /// The tables whose columns can be used at the cursor, the nearest first.
    pub fn visible(&self, place: &Place) -> Vec<&Source> {
        let mut out = Vec::new();
        let mut group = Some(place.group);
        // A query in `FROM` or `WITH` does not see the tables beside it, nor what it makes itself.
        let around =
            |source: &&Source| source.body.as_ref().is_some_and(|body| (body.start..=body.end).contains(&place.start));
        while let Some(current) = group {
            let mine = || self.sources.iter().filter(move |source| source.group == current);
            let named = self.named.iter().filter(|source| source.group == current);
            match mine().chain(named).find(around) {
                None => out.extend(mine()),
                Some(query) if query.lateral => out.extend(mine().filter(|source| source.at < query.at)),
                Some(_) => {}
            }
            group = self.parents[current];
        }
        out
    }

    /// The table that a statement changes.
    fn target(&self) -> Option<&Source> {
        self.sources.iter().find(|s| s.group == 0 && self.any(s.at, &["INTO", "UPDATE"]))
    }

    /// The row that `INSERT … ON CONFLICT` could not add, which is called `excluded`.
    pub fn excluded(&self) -> Option<&Source> {
        let conflicts = (0..self.tokens.len()).any(|ix| self.is(ix, "CONFLICT") && self.tokens[ix].group == 0);
        self.target().filter(|_| conflicts)
    }

    /// Whether the cursor is in the list of columns behind `INSERT INTO table`.
    pub fn lists_columns(&self, place: &Place) -> bool {
        place.group != 0
            && self.target().is_some_and(|target| {
                self.is(target.at, "INTO")
                    && !(target.at..place.start).any(|ix| self.any(ix, &["VALUES", "SELECT", "CONFLICT"]))
            })
    }

    /// What can stand here if a column may not be written with its table.
    pub fn bare(&self, place: &Place) -> Option<Bare<'_>> {
        if place.expects != Expects::Value || !place.qualifier.is_empty() {
            return None;
        }
        let last = place.start.checked_sub(1)?;
        let symbol = self.str(last);
        // Inside a list in parentheses.
        let open = (0..=last).rev().find(|ix| self.str(*ix) == "(" && self.tokens[*ix].opens == place.group);
        if let Some(open) = open.filter(|_| place.group != 0 && (symbol == "(" || symbol == ",")) {
            let before = open.checked_sub(1)?;
            if self.is(before, "USING") {
                let group = self.tokens[open].group;
                let mut joined: Vec<_> = self.sources.iter().filter(|s| s.group == group && s.at < open).collect();
                return joined.pop().filter(|_| !joined.is_empty()).map(|last| Bare::Shared(last, joined));
            }
            let target = self.target().filter(|_| self.tokens[open].group == 0)?;
            let first = (target.at + 1..open).all(|ix| self.is_name(ix) || self.str(ix) == ".");
            if self.is(before, "CONFLICT") || (self.is(target.at, "INTO") && first) {
                let there = self.names_in(open).into_iter().filter(|ix| self.tokens[*ix].range != place.range);
                return Some(Bare::Target(target, there.map(|ix| self.unquoted(ix)).collect()));
            }
            return None;
        }
        let assigns =
            self.is(last, "SET") || (symbol == "," && self.clause(last, place.group).eq_ignore_ascii_case("SET"));
        if !assigns || place.group != 0 {
            return None;
        }
        let target = self.target()?;
        let set = (0..=last).rev().find(|ix| self.is(*ix, "SET") && self.tokens[*ix].group == 0)?;
        // MySQL changes several tables at once, and there the table has to be said.
        let several = self.is(target.at, "UPDATE") && self.sources.iter().any(|s| s.at > target.at && s.at < set);
        // SQL Server names the table by what `FROM` calls it.
        let of = |s: &&Source| s.at > set && target.path.len() == 1 && s.alias.as_ref() == target.path.first();
        let target = self.sources.iter().find(of).unwrap_or(target);
        (!several).then(|| Bare::Target(target, Vec::new()))
    }

    /// The `*` that ends at the cursor and stands for all columns: what to replace, and the name
    /// before it if there is one.
    pub fn star(&self, place: &Place) -> Option<(Range<usize>, Option<Name>)> {
        let star = place.start.checked_sub(1)?;
        let before = star.checked_sub(1)?;
        let end = self.tokens[star].range.end;
        if self.str(star) != "*" || end != place.range.end || !place.typed.is_empty() {
            return None;
        }
        if self.str(before) == "." {
            let name = before.checked_sub(1).filter(|ix| matches!(self.kind(*ix), Some(Kind::Word | Kind::Quoted)))?;
            // `schema.table.*` keeps its star.
            let whole = name == 0 || self.str(name - 1) != ".";
            return whole.then(|| (self.tokens[name].range.start..end, Some(self.name_at(name))));
        }
        let all = self.any(before, &["SELECT", "DISTINCT", "ALL"]) || self.str(before) == ",";
        let selects = self.clause(star, place.group).eq_ignore_ascii_case("SELECT");
        (all && selects).then(|| (self.tokens[star].range.clone(), None))
    }

    /// What `SELECT` returns without an aggregate, for `GROUP BY` at the cursor. `None` if that is
    /// not certain, as with a function that could be one or not.
    pub fn grouped(&self, place: &Place) -> Option<Vec<&'a str>> {
        const AGGREGATES: [&str; 34] = [
            "COUNT",
            "SUM",
            "AVG",
            "MIN",
            "MAX",
            "STDDEV",
            "STDDEV_POP",
            "STDDEV_SAMP",
            "STD",
            "STDEV",
            "STDEVP",
            "VARIANCE",
            "VAR_POP",
            "VAR_SAMP",
            "VAR",
            "VARP",
            "CORR",
            "COVAR_POP",
            "COVAR_SAMP",
            "MEDIAN",
            "STRING_AGG",
            "GROUP_CONCAT",
            "LISTAGG",
            "AGGR_CONCAT",
            "ARRAY_AGG",
            "JSON_AGG",
            "JSONB_AGG",
            "JSON_ARRAYAGG",
            "JSON_OBJECTAGG",
            "BOOL_AND",
            "BOOL_OR",
            "TOTAL",
            "COUNT_BIG",
            "ANY_VALUE",
        ];
        const OF_ONE_ROW: [&str; 32] = [
            "UPPER",
            "LOWER",
            "TRIM",
            "LTRIM",
            "RTRIM",
            "LENGTH",
            "LEFT",
            "RIGHT",
            "SUBSTR",
            "SUBSTRING",
            "REPLACE",
            "CONCAT",
            "COALESCE",
            "NVL",
            "IFNULL",
            "ISNULL",
            "NULLIF",
            "ROUND",
            "ABS",
            "FLOOR",
            "CEIL",
            "TRUNC",
            "CAST",
            "EXTRACT",
            "DATE_TRUNC",
            "DATE_FORMAT",
            "STRFTIME",
            "TO_CHAR",
            "DATE",
            "YEAR",
            "MONTH",
            "DAY",
        ];
        let by = place.start.checked_sub(1).filter(|ix| self.is(*ix, "BY") && *ix > 0 && self.is(ix - 1, "GROUP"))?;
        let mine = |ix: &usize| self.tokens[*ix].group == place.group;
        let select = (0..by).rev().filter(mine).find(|ix| self.is(*ix, "SELECT"))?;
        let from = (select..by).filter(mine).find(|ix| self.is(*ix, "FROM"))?;
        let first = select + 1 + usize::from(self.is(select + 1, "DISTINCT"));
        let commas = (first..from).filter(mine).filter(|ix| self.str(*ix) == ",");
        let ends: Vec<usize> = commas.chain([from]).collect();
        let (mut out, mut start) = (Vec::new(), first);
        for end in ends {
            let item = std::mem::replace(&mut start, end + 1)..end;
            // Without the name that it gets.
            let named = item.end >= item.start + 2 && self.is_name(item.end - 1);
            let named =
                named && (self.is(item.end - 2, "AS") || self.is_name(item.end - 2) || self.str(item.end - 2) == ")");
            let item = item.start..item.end - if !named { 0 } else { 1 + usize::from(self.is(item.end - 2, "AS")) };
            if item.is_empty() || self.any(item.end - 1, &["*"]) {
                return None;
            }
            let (mut names, mut aggregates, mut ix) = (false, false, item.start);
            while ix < item.end {
                let called = self.str(ix + 1) == "(" && ix + 1 < item.end;
                if self.any(ix, &["SELECT", "OVER", "FILTER", "WITHIN", "KEEP"]) {
                    return None;
                } else if called && self.kind(ix) == Some(Kind::Word) && !self.any(ix, &["IN", "AND", "OR", "NOT"]) {
                    if self.any(ix, &AGGREGATES) {
                        aggregates = true;
                        ix = self.closing(ix + 1);
                        // `sum(x) over (…)`
                        if self.any(ix + 1, &["OVER", "FILTER", "WITHIN", "KEEP"]) {
                            return None;
                        }
                    } else if !self.any(ix, &OF_ONE_ROW) {
                        return None;
                    }
                } else {
                    names |= self.is_name(ix);
                }
                ix += 1;
            }
            match (names, aggregates) {
                (true, true) => return None,
                (true, false) => {
                    out.push(&self.text[self.tokens[item.start].range.start..self.tokens[item.end - 1].range.end]);
                }
                // The same value in every row, and a number would mean a position.
                (false, _) => {}
            }
        }
        Some(out)
    }

    /// The columns that a query returns: names, or the source behind a `*`.
    pub fn outputs(&self, body: &Range<usize>) -> Vec<Result<Name, &Source>> {
        let mut out = Vec::new();
        let outer = self.tokens.get(body.start).map(|t| t.group);
        let returning = body.clone().rfind(|ix| self.is(*ix, "RETURNING") && Some(self.tokens[*ix].group) == outer);
        let select = body.clone().find(|ix| self.is(*ix, "SELECT") && Some(self.tokens[*ix].group) == outer);
        let Some(select) = returning.or(select).or_else(|| body.clone().find(|ix| self.is(*ix, "SELECT"))) else {
            return out;
        };
        let group = self.tokens[select].group;
        let mine = || body.clone().skip_while(|ix| *ix <= select).filter(|ix| self.tokens[*ix].group == group);
        let end = mine().find(|ix| self.is(*ix, "FROM")).unwrap_or(body.end);
        let mut item = Vec::new();
        for ix in mine().take_while(|ix| *ix < end).chain([end]) {
            if ix != end && self.str(ix) != "," {
                item.push(ix);
                continue;
            }
            match item.last() {
                Some(last) if self.str(*last) == "*" => {
                    let of = item.len().checked_sub(3).map(|ix| self.unquoted(item[ix]));
                    let mine = self.sources.iter().filter(|s| s.group == group);
                    out.extend(
                        mine.filter(|s| of.as_ref().is_none_or(|of| s.name().eq_ignore_ascii_case(of))).map(Err),
                    );
                }
                Some(last) if self.is_name(*last) => out.push(Ok(self.name_at(*last))),
                _ => {}
            }
            item.clear();
        }
        out
    }

    /// The range to replace with a keyword of several words, of which some may stand there already,
    /// and how many of them stand before the cursor.
    pub fn range_of_keyword(&self, place: &Place, words: &[&str]) -> (Range<usize>, usize) {
        let before = |count: &usize| {
            let mut stands = words[..*count].iter().zip(place.before - count..);
            stands.all(|(word, ix)| self.is(ix, word))
        };
        let there = (1..words.len()).rev().filter(|count| *count <= place.before).find(before).unwrap_or(0);
        let mut range = place.range.clone();
        if there > 0 {
            range.start = self.tokens[place.before - there].range.start;
        }
        for (word, ix) in words[there + 1..].iter().zip(place.after..) {
            if !self.is(ix, word) {
                break;
            }
            range.end = self.tokens[ix].range.end;
        }
        (range, there)
    }

    /// Whether the word at the cursor belongs to a `JOIN`.
    pub fn join(&self, place: &Place) -> Option<Join> {
        let last = place.start.checked_sub(1)?;
        if self.is(last, "JOIN") && !self.any(place.after, &["ON", "USING", "."]) {
            Some(Join::Table)
        } else {
            self.is(last, "ON").then_some(Join::Condition)
        }
    }

    /// The table of the `JOIN` that the cursor is in, and the ones before it.
    pub fn joined(&self, place: &Place) -> Option<(&Source, Vec<&Source>)> {
        let mut before: Vec<_> = self.sources.iter().filter(|s| s.group == place.group && s.at < place.start).collect();
        let last = before.pop()?;
        Some((last, before))
    }

    /// The tables of the same `FROM` that stand before the cursor.
    pub fn before(&self, place: &Place) -> Vec<&Source> {
        self.sources.iter().filter(|s| s.group == place.group && s.at + 1 < place.start).collect()
    }

    /// Whether the word at the cursor is all there is behind the last one: a space was just typed.
    pub fn is_open(&self, place: &Place) -> bool {
        let next = self.tokens.get(place.after);
        let closed = |next: &Token| &self.text[next.range.clone()] == ")";
        place.typed.is_empty() && next.is_none_or(|next| next.range.start > place.range.end || closed(next))
    }

    /// Whether a list helps after the word before the cursor even if nothing was typed: a name of
    /// the database follows there, and nobody can guess it.
    pub fn asks_for_name(&self, place: &Place) -> bool {
        let last = place.start.checked_sub(1);
        place.expects == Expects::Table
            || self.bare(place).is_some()
            || last.is_some_and(|ix| self.any(ix, &["ON", "WHERE", "BY", "SET"]))
    }

    /// The names that `SELECT` gave to its columns, where they can be used.
    pub fn aliases(&self, place: &Place, in_groups: bool) -> Vec<Name> {
        let mut mine = (0..place.start).rev().filter(|ix| self.tokens[*ix].group == place.group);
        let Some(by) = mine.find(|ix| self.any(*ix, &["BY", "HAVING", "WHERE", "FROM"])) else { return Vec::new() };
        if !self.is(by, "BY") || !(in_groups || (by > 0 && self.is(by - 1, "ORDER"))) {
            return Vec::new();
        }
        let mine = |ix: &usize| self.tokens[*ix].group == place.group;
        let Some(select) = (0..by).filter(mine).find(|ix| self.is(*ix, "SELECT")) else { return Vec::new() };
        let from = (select..by).filter(mine).find(|ix| self.is(*ix, "FROM")).unwrap_or(by);
        let named = |ix: &usize| self.is_name(*ix) && self.is(*ix - 1, "AS");
        (select + 1..from).filter(mine).filter(named).map(|ix| self.name_at(ix)).collect()
    }

    /// The keywords that usually go on from the cursor, the likeliest first.
    pub fn next(&self, place: &Place) -> &'static [&'static str] {
        match place.expects {
            Expects::Statement => return &["SELECT", "INSERT INTO", "UPDATE", "DELETE FROM", "CREATE TABLE"],
            Expects::Table | Expects::Value => return &[],
            Expects::Keyword | Expects::Name => {}
        }
        let clause = self.clause(place.start, place.group).to_ascii_uppercase();
        let mine = |ix: &usize| self.tokens[*ix].group == place.group;
        let changes = (0..place.start).filter(mine).any(|ix| self.any(ix, &["UPDATE", "DELETE"]));
        // Whether the condition at the cursor compares something already.
        let compares = || {
            let mut part = (0..place.start)
                .rev()
                .filter(mine)
                .take_while(|ix| !self.any(*ix, &["AND", "OR", "ON", "WHERE", "HAVING", "WHEN"]));
            part.any(|ix| {
                self.any(ix, &["=", "<", ">", "!", "~", "IN", "LIKE", "ILIKE", "IS", "BETWEEN", "EXISTS", "REGEXP"])
            })
        };
        match clause.as_str() {
            "SELECT" => &["FROM", "AS"],
            "FROM" if changes => &["WHERE"],
            "FROM" => &["WHERE", "JOIN", "LEFT JOIN", "GROUP BY", "ORDER BY", "LIMIT"],
            "JOIN" => &["ON", "USING"],
            "ON" | "WHERE" | "HAVING" if !compares() => &["IN", "LIKE", "BETWEEN", "IS NULL", "IS NOT NULL"],
            "ON" => &["AND", "WHERE", "JOIN", "LEFT JOIN", "GROUP BY", "ORDER BY"],
            "WHERE" if changes => &["AND", "OR"],
            "WHERE" => &["AND", "OR", "GROUP BY", "ORDER BY", "LIMIT"],
            "HAVING" => &["AND", "OR", "ORDER BY", "LIMIT"],
            "BY" if self.sorts(place) => &["ASC", "DESC", "LIMIT"],
            "BY" => &["HAVING", "ORDER BY"],
            "SET" => &["WHERE"],
            "INTO" => &["VALUES", "SELECT"],
            "" if changes => &["SET"],
            _ => &[],
        }
    }

    fn sorts(&self, place: &Place) -> bool {
        let mut mine = (1..place.start).rev().filter(|ix| self.tokens[*ix].group == place.group);
        mine.find(|ix| self.is(*ix, "BY")).is_some_and(|by| self.is(by - 1, "ORDER"))
    }

    /// Where the name of a table stands, without its schema.
    pub fn table_range(&self, source: &Source) -> Option<Range<usize>> {
        Some(self.tokens[source.table?].range.clone())
    }

    /// Where a source gets the name that the statement uses for it.
    pub fn called_range(&self, source: &Source) -> Option<Range<usize>> {
        Some(self.tokens[source.called?].range.clone())
    }

    /// Whether the statement reads or changes this table, and does not make it.
    pub fn uses(&self, source: &Source) -> bool {
        let into = self.any(0, &["INSERT", "REPLACE", "MERGE"]);
        self.any(0, &["SELECT", "WITH", "INSERT", "REPLACE", "UPDATE", "DELETE", "MERGE"])
            && !self.is(source.at, "TABLE")
            && (into || !self.is(source.at, "INTO"))
    }

    /// The sources that share the nearest `FROM` with the cursor.
    pub fn beside(&self, place: &Place) -> Vec<&Source> {
        let mut visible = self.visible(place);
        let nearest = visible.first().map(|source| source.group);
        visible.retain(|source| Some(source.group) == nearest);
        visible
    }

    /// Whether the statement itself names something so, as with `AS`.
    pub fn gives(&self, name: &str) -> bool {
        (1..self.tokens.len()).any(|ix| {
            let after = self.is(ix - 1, "AS")
                || self.is_name(ix - 1)
                || self.str(ix - 1) == ")"
                || matches!(self.kind(ix - 1), Some(Kind::Number | Kind::Text));
            after && self.is_name(ix) && super::same(&self.unquoted(ix), name)
        })
    }

    pub fn has(&self, word: &str) -> bool {
        (0..self.tokens.len()).any(|ix| self.is(ix, word))
    }

    /// Whether the cursor is in what `GROUP BY` or `ORDER BY` lists.
    pub fn sorts_or_groups(&self, place: &Place) -> bool {
        self.clause(place.start, place.group).eq_ignore_ascii_case("BY")
    }

    /// Whether a dot follows, so that the word only says where another belongs.
    pub fn qualifies(&self, place: &Place) -> bool {
        self.str(place.after) == "."
    }

    /// Comparisons with `NULL` in a condition, which are never true: where, and whether for being unequal.
    pub fn null_comparisons(&self) -> Vec<(Range<usize>, bool)> {
        let condition = |ix: usize| {
            let clause = self.clause(ix, self.tokens[ix].group);
            ["WHERE", "ON", "HAVING"].iter().any(|c| clause.eq_ignore_ascii_case(c))
        };
        let compared = |null: usize| {
            let last = null.checked_sub(1)?;
            let before = last.checked_sub(1).map_or("", |ix| self.str(ix));
            let (first, unequal) = match (before, self.str(last)) {
                ("!", "=") | ("<", ">") => (last - 1, true),
                ("<" | ">" | ":", "=") => return None,
                (_, "=") => (last, false),
                _ => return None,
            };
            Some((self.tokens[first].range.start..self.tokens[null].range.end, unequal))
        };
        let nulls = (0..self.tokens.len()).filter(|ix| self.is(*ix, "NULL"));
        nulls.filter(|ix| condition(*ix)).filter_map(compared).collect()
    }

    /// The first word of an `UPDATE` or `DELETE` that has no condition.
    pub fn changes_all(&self) -> Option<Range<usize>> {
        let limited = (0..self.tokens.len())
            .any(|ix| self.tokens[ix].group == 0 && self.any(ix, &["WHERE", "LIMIT", "JOIN", "USING", "TOP"]));
        (self.any(0, &["UPDATE", "DELETE"]) && self.target_or_from() && !limited).then(|| self.tokens[0].range.clone())
    }

    fn target_or_from(&self) -> bool {
        self.sources.iter().any(|source| source.group == 0 && self.uses(source))
    }

    /// A parenthesis that nothing closes or opens, or text whose end is missing.
    pub fn unbalanced(&self) -> Option<(Range<usize>, &'static str)> {
        let mut open = Vec::new();
        for token in &self.tokens {
            if matches!(token.kind, Kind::Text | Kind::Quoted) && token.open {
                return Some((token.range.clone(), "The closing quote is missing."));
            }
            match &self.text[token.range.clone()] {
                "(" => open.push(token.range.clone()),
                ")" if open.pop().is_none() => {
                    return Some((token.range.clone(), "Nothing opens this parenthesis."));
                }
                _ => {}
            }
        }
        open.pop().map(|range| (range, "Nothing closes this parenthesis."))
    }

    /// Whether a parenthesis follows already.
    pub fn is_called(&self, place: &Place) -> bool {
        self.str(place.after) == "("
    }
}

/// The function whose parentheses the cursor is in, and which of its parameters is written there.
pub fn call_at(text: &str, cursor: usize, db_type: DatabaseType) -> Vec<(String, usize)> {
    let mut open: Vec<(Option<String>, usize)> = Vec::new();
    let mut before: Option<&str> = None;
    for token in tokens_at(text, cursor, db_type).iter().take_while(|token| token.range.start < cursor) {
        let word = &text[token.range.clone()];
        match (token.kind, word) {
            (Kind::Comment, _) => continue,
            (Kind::Symbol, ";") => open.clear(),
            (Kind::Symbol, "(") => open.push((before.map(str::to_ascii_uppercase), 0)),
            (Kind::Symbol, ")") => _ = open.pop(),
            (Kind::Symbol, ",") => _ = open.last_mut().map(|call| call.1 += 1),
            _ => {}
        }
        before = (token.kind == Kind::Word).then_some(word);
    }
    // The innermost first: around it there can be plain parentheses.
    open.into_iter().rev().filter_map(|(name, at)| Some((name?, at))).collect()
}

/// Where each statement of `text` stands, without the semicolon.
pub fn statements(text: &str, db_type: DatabaseType) -> Vec<Range<usize>> {
    let (mut out, mut start) = (Vec::new(), None);
    let mut end = 0;
    for token in tokens(text, db_type).iter().filter(|t| t.kind != Kind::Comment) {
        if &text[token.range.clone()] == ";" {
            out.extend(start.take().map(|start| start..end));
        } else {
            start.get_or_insert(token.range.start);
            end = token.range.end;
        }
    }
    out.extend(start.map(|start| start..end));
    out
}

/// The names in statements that make or change something, in lower case.
pub fn made(text: &str, db_type: DatabaseType) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    for range in statements(text, db_type) {
        if changes_structure(&text[range.clone()], db_type) {
            let words = tokens(&text[range.clone()], db_type);
            let words = words.iter().filter(|t| matches!(t.kind, Kind::Word | Kind::Quoted));
            out.extend(
                words.map(|t| text[range.clone()][t.range.clone()].trim_matches(['"', '`', '[', ']']).to_lowercase()),
            );
        }
    }
    out
}

/// Whether a text creates, changes or drops something, so that what is known may be wrong.
pub fn changes_structure(text: &str, db_type: DatabaseType) -> bool {
    let mut first = true;
    tokens(text, db_type).iter().filter(|t| t.kind != Kind::Comment).any(|token| {
        let word = &text[token.range.clone()];
        let changes = ["CREATE", "ALTER", "DROP", "RENAME", "ATTACH", "DETACH"];
        std::mem::replace(&mut first, word == ";") && changes.iter().any(|change| word.eq_ignore_ascii_case(change))
    })
}

/// Something that a text names, as far as its place tells what it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Mention {
    /// The schema, if it is written.
    pub schema: Option<String>,
    pub name: String,
    /// It is called like a function, and does not stand where a table does.
    pub called: bool,
}

/// The tables and routines that a view or a routine names. Text that is put together while it runs
/// is not seen.
pub fn mentions(text: &str, db_type: DatabaseType) -> Vec<Mention> {
    let all = tokens(text, db_type);
    let tokens: Vec<_> = all.iter().filter(|t| t.kind != Kind::Comment).collect();
    let str = |ix: usize| tokens.get(ix).map_or("", |t| &text[t.range.clone()]);
    let is_name = |ix: usize| match tokens.get(ix).map(|t| t.kind) {
        Some(Kind::Quoted) => true,
        Some(Kind::Word) => !is_reserved(str(ix)),
        _ => false,
    };
    let plain = |ix: usize| {
        let word = str(ix);
        if tokens[ix].kind == Kind::Quoted { word.trim_matches(['"', '`', '[', ']']).to_string() } else { word.into() }
    };
    let (mut out, mut ix, mut tables) = (Vec::<Mention>::new(), 0, false);
    while ix < tokens.len() {
        if !is_name(ix) {
            let word = str(ix).to_ascii_uppercase();
            tables = match word.as_str() {
                "FROM" | "JOIN" | "INTO" | "UPDATE" | "TABLE" | "USING" | "REFERENCES" => true,
                "," | "AS" | "ONLY" | "LATERAL" => tables,
                _ => false,
            };
            ix += 1;
            continue;
        }
        let mut path = vec![plain(ix)];
        while str(ix + 1) == "." && (is_name(ix + 2) || matches!(tokens.get(ix + 2).map(|t| t.kind), Some(Kind::Word)))
        {
            ix += 2;
            path.push(plain(ix));
        }
        ix += 1;
        let called = str(ix) == "(";
        let words = ["CALL", "EXECUTE", "EXEC", "PERFORM"];
        let start = ix.checked_sub(path.len() * 2);
        let runs = start.is_some_and(|before| words.iter().any(|word| str(before).eq_ignore_ascii_case(word)));
        if tables || called || runs {
            let name = path.pop().unwrap_or_default();
            let mention = Mention { schema: path.pop(), name, called: (called && !tables) || runs };
            if !out.contains(&mention) {
                out.push(mention);
            }
        }
        // The name that a table gets here.
        if tables && is_name(ix) {
            ix += 1;
        }
    }
    out
}
