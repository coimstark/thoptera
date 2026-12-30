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
}

fn quotes_with_backslash(db_type: DatabaseType) -> bool {
    use DatabaseType::*;
    matches!(
        db_type,
        Mysql | Goldendb | Gbase | Doris | StarRocks | Databend | ClickHouse | Hive | Spark | Databricks | Bigquery
    )
}

pub fn tokens(text: &str, db_type: DatabaseType) -> Vec<Token> {
    use DatabaseType::*;
    let backslash = quotes_with_backslash(db_type);
    // Here `"` writes text, not a name.
    let double_is_text = backslash && db_type != ClickHouse;
    let hash_comment = matches!(db_type, Mysql | Goldendb | Gbase | Doris | StarRocks);
    let hash_name = matches!(db_type, Oracle | OceanbaseOracle | Dameng | Yashandb | Tibero | SqlServer);
    let brackets = matches!(db_type, SqlServer | Sqlite | Access);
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
        out.push(Token { kind, range: at..at + len, open, group: 0 });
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

/// A table that a statement names, or a query in its place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub path: Vec<String>,
    pub alias: Option<String>,
    /// The tokens of a query in parentheses.
    pub body: Option<Range<usize>>,
    /// Names given to the columns of `body`.
    pub columns: Vec<String>,
    group: usize,
    /// The word before it: `FROM`, `JOIN`, a comma…
    at: usize,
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

const SET_OPERATORS: [&str; 4] = ["UNION", "INTERSECT", "EXCEPT", "MINUS"];

impl<'a> Statement<'a> {
    /// The statement at `cursor` and the word there. `None` where nothing is to be suggested:
    /// in text, comments, numbers, parameters and new names.
    pub fn at(text: &'a str, cursor: usize, db_type: DatabaseType) -> Option<(Self, Place)> {
        let all = tokens(text, db_type);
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
        st.find_sources(&place);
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
            self.tokens[ix].group = *stack.last().unwrap_or(&0);
            if self.is(ix, "(") {
                self.parents.push(Some(self.tokens[ix].group));
                stack.push(self.parents.len() - 1);
            }
        }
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
            Some(ix) if self.str(ix) == "(" => self.parents.iter().rposition(|p| *p == Some(self.tokens[ix].group)),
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
            return self.is_query(ix, self.tokens[ix].group) && !previous(&["DISTINCT"]);
        }
        if self.is(ix, "UPDATE") {
            return !previous(&["FOR", "ON", "DO", "KEY", "THEN", "OR", "BEFORE", "AFTER"]);
        }
        if self.is(ix, "USING") {
            return self.str(ix + 1) != "(" && self.is_query(ix, self.tokens[ix].group);
        }
        self.any(ix, &["JOIN", "INTO", "TABLE"])
            || (self.any(ix, &["ONLY", "LATERAL"]) && previous(&["FROM", "JOIN", "UPDATE"]))
            || (ix == 0 && self.any(ix, &["DESC", "DESCRIBE", "TRUNCATE"]))
    }

    /// The word that starts the clause at `before`.
    fn clause(&self, before: usize, group: usize) -> &'a str {
        const CLAUSES: [&str; 14] = [
            "SELECT",
            "FROM",
            "JOIN",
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
            && (self.is(before, "UPDATE") || ["SELECT", "FROM", "JOIN"].iter().any(|c| clause.eq_ignore_ascii_case(c)))
    }

    fn expects(&self, start: usize, group: usize) -> Option<Expects> {
        let Some(last) = start.checked_sub(1) else { return Some(Expects::Statement) };
        let expects = match self.tokens[last].kind {
            Kind::Word if self.introduces_table(last) => Expects::Table,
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
                "," if self.in_from(last, group) => Expects::Table,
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

    fn find_sources(&mut self, place: &Place) {
        // What is being typed is not a table yet.
        let skip = |ix: usize| self.tokens[ix].range == place.range;
        let (mut sources, mut named) = (Vec::new(), Vec::new());
        for ix in 0..self.tokens.len() {
            let token = &self.tokens[ix];
            if token.kind == Kind::Word && self.is(ix, "AS") && self.str(ix + 1) == "(" && self.is(0, "WITH") {
                named.extend(self.named_query(ix));
            }
            let comma = token.kind == Kind::Symbol && self.str(ix) == "," && self.in_from(ix, token.group);
            if !(comma || (token.kind == Kind::Word && self.introduces_table(ix))) {
                continue;
            }
            let mut at = ix + 1;
            while self.any(at, &["ONLY", "LATERAL", "IF", "NOT", "EXISTS"]) {
                at += 1;
            }
            let (mut path, mut body) = (Vec::new(), None);
            if self.str(at) == "(" {
                let end = self.closing(at);
                body = Some(at + 1..end);
                at = end + 1;
            } else {
                while self.is_name(at) && !skip(at) {
                    path.push(self.unquoted(at));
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
            let alias = (self.is_name(at) && !skip(at)).then(|| self.unquoted(at));
            sources.push(Source { path, alias, body, columns: Vec::new(), group: token.group, at: ix });
        }
        (self.sources, self.named) = (sources, named);
    }

    /// `name [(columns)] AS (query)`, from its `AS`.
    fn named_query(&self, at: usize) -> Option<Source> {
        let mut name = at.checked_sub(1)?;
        let mut columns = Vec::new();
        if self.str(name) == ")" {
            let open = (0..name).rev().find(|ix| self.str(*ix) == "(" && self.closing(*ix) == name)?;
            columns = (open + 1..name).filter(|ix| self.is_name(*ix)).map(|ix| self.unquoted(ix)).collect();
            name = open.checked_sub(1)?;
        }
        let body = Some(at + 2..self.closing(at + 1));
        let group = self.tokens[at].group;
        self.is_name(name).then(|| Source { path: vec![self.unquoted(name)], alias: None, body, columns, group, at })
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
        while let Some(current) = group {
            out.extend(self.sources.iter().filter(|source| source.group == current));
            group = self.parents[current];
        }
        out
    }

    /// The columns that a query returns: names, or the source behind a `*`.
    pub fn outputs(&self, body: &Range<usize>) -> Vec<Result<String, &Source>> {
        let mut out = Vec::new();
        let Some(select) = body.clone().find(|ix| self.is(*ix, "SELECT")) else { return out };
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
                Some(last) if self.is_name(*last) => out.push(Ok(self.unquoted(*last))),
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
        place.typed.is_empty() && next.is_none_or(|next| next.range.start > place.range.end)
    }

    /// Whether a list helps after the word before the cursor even if nothing was typed: a name of
    /// the database follows there, and nobody can guess it.
    pub fn asks_for_name(&self, place: &Place) -> bool {
        let last = place.start.checked_sub(1);
        place.expects == Expects::Table || last.is_some_and(|ix| self.any(ix, &["ON", "WHERE", "BY", "SET"]))
    }

    /// The names that `SELECT` gave to its columns, where they can be used.
    pub fn aliases(&self, place: &Place, in_groups: bool) -> Vec<String> {
        let mut mine = (0..place.start).rev().filter(|ix| self.tokens[*ix].group == place.group);
        let Some(by) = mine.find(|ix| self.any(*ix, &["BY", "HAVING", "WHERE", "FROM"])) else { return Vec::new() };
        if !self.is(by, "BY") || !(in_groups || (by > 0 && self.is(by - 1, "ORDER"))) {
            return Vec::new();
        }
        let mine = |ix: &usize| self.tokens[*ix].group == place.group;
        let Some(select) = (0..by).filter(mine).find(|ix| self.is(*ix, "SELECT")) else { return Vec::new() };
        let from = (select..by).filter(mine).find(|ix| self.is(*ix, "FROM")).unwrap_or(by);
        let named = |ix: &usize| self.is_name(*ix) && self.is(*ix - 1, "AS");
        (select + 1..from).filter(mine).filter(named).map(|ix| self.unquoted(ix)).collect()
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

    /// Whether a parenthesis follows already.
    pub fn is_called(&self, place: &Place) -> bool {
        self.str(place.after) == "("
    }
}

/// The function whose parentheses the cursor is in, and which of its parameters is written there.
pub fn call_at(text: &str, cursor: usize, db_type: DatabaseType) -> Vec<(String, usize)> {
    let mut open: Vec<(Option<String>, usize)> = Vec::new();
    let mut before: Option<&str> = None;
    for token in tokens(text, db_type).iter().take_while(|token| token.range.start < cursor) {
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

/// Whether a text creates, changes or drops something, so that what is known may be wrong.
pub fn changes_structure(text: &str, db_type: DatabaseType) -> bool {
    let mut first = true;
    tokens(text, db_type).iter().filter(|t| t.kind != Kind::Comment).any(|token| {
        let word = &text[token.range.clone()];
        let changes = ["CREATE", "ALTER", "DROP", "RENAME", "ATTACH", "DETACH"];
        std::mem::replace(&mut first, word == ";") && changes.iter().any(|change| word.eq_ignore_ascii_case(change))
    })
}
