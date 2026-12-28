//! Suggestions while SQL is written.
//!
//! [`context`] finds the word at the cursor and what belongs there, [`words`] knows the language of
//! each database, [`Catalog`] what the database holds, and [`load`] fills it while somebody types.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use anyhow::Result;
use dbx_sql::sql_dialect::quote_table_identifier;
use dbx_types::models::connection::DatabaseType;
use gpui_kit::component::input::{CompletionProvider, Rope, RopeExt as _, highlight_characters, highlight_contains};
use gpui_kit::{App, Task, Window};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    CompletionTriggerKind, TextEdit,
};

mod context;
mod load;
mod words;

pub use context::changes_structure;
use context::{Expects, Place, Source, Statement};
pub use load::{load, with_keys};
use words::{Words, is_reserved};

/// Something in the database that a suggestion needed and that was not known yet.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Need {
    Schemas,
    Objects { schema: String },
    Columns { schema: String, table: String },
}

/// What is known about the database. It grows while somebody types.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    /// Whether the schemas were read. Nothing else can be asked for before.
    pub known: bool,
    /// Schemas, or databases where a statement reaches those.
    pub schemas: Vec<String>,
    /// Where names without a schema belong.
    pub home: String,
    /// The names and kinds of the objects of each schema.
    pub objects: HashMap<String, Vec<(String, String)>>,
    /// The names and types of the columns, by schema and table.
    pub columns: HashMap<(String, String), Vec<(String, String)>>,
    /// Each is read once, also if that fails.
    pub asked: HashSet<Need>,
}

impl Catalog {
    /// The views in the schema that names belong to.
    pub fn views(&self) -> HashSet<String> {
        let objects = self.objects.get(&self.home).into_iter().flatten();
        objects.filter(|(_, kind)| kind.to_uppercase().contains("VIEW")).map(|(name, _)| name.clone()).collect()
    }
}

/// `name` as the database spells it.
fn spelled<'a>(names: impl Iterator<Item = &'a String> + Clone, name: &str) -> Option<&'a String> {
    names.clone().find(|n| *n == name).or_else(|| names.clone().find(|n| same(n, name)))
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

/// How well a name fits what was typed: its beginning, a part of it, or its letters in order.
fn fit(name: &str, typed: &str) -> Option<u8> {
    let (name, typed) = (name.to_lowercase(), typed.to_lowercase());
    if name.starts_with(&typed) {
        return Some(0);
    }
    if name.contains(&typed) {
        return Some(1);
    }
    let mut rest = name.chars();
    let in_order = typed.chars().all(|c| rest.any(|r| r == c));
    (in_order && name.chars().next() == typed.chars().next()).then_some(2)
}

/// The characters of a suggestion that were typed, to be painted.
pub fn matched(item: &CompletionItem) -> Vec<Range<usize>> {
    let typed = item.filter_text.as_deref().unwrap_or_default();
    match highlight_contains(typed, item) {
        found if found.is_empty() => highlight_characters(typed, item),
        found => found,
    }
}

struct Suggestion {
    label: String,
    insert: String,
    detail: String,
    kind: CompletionItemKind,
    range: Range<usize>,
    /// The better fit first, then what the place expects, then the order of the source.
    order: (u8, u8, usize),
    /// Nothing is left to complete.
    complete: bool,
}

/// Collects what fits.
struct Suggestions<'a> {
    db_type: DatabaseType,
    place: &'a Place,
    found: Vec<Suggestion>,
}

impl Suggestions<'_> {
    fn add(&mut self, name: &str, label: String, insert: String, detail: String, kind: CompletionItemKind, rank: u8) {
        let Some(fit) = fit(name, &self.place.typed) else { return };
        let order = (fit, rank, self.found.len());
        let complete = same(name, &self.place.typed) && !insert.ends_with("()");
        self.found.push(Suggestion { label, insert, detail, kind, range: self.place.range.clone(), order, complete });
    }

    fn name(&mut self, name: &str, detail: String, kind: CompletionItemKind, rank: u8) {
        self.add(name, name.to_string(), self.written(name), detail, kind, rank);
    }

    /// A name as it has to stand in a statement.
    fn written(&self, name: &str) -> String {
        if self.place.quoted || needs_quotes(self.db_type, name) {
            quote_table_identifier(Some(self.db_type), name)
        } else {
            name.to_string()
        }
    }

    fn objects(&mut self, schema: &str, objects: &[(String, String)], rank: u8) {
        for (name, kind) in objects {
            let icon = match kind.to_uppercase() {
                kind if kind.contains("VIEW") => CompletionItemKind::INTERFACE,
                kind if kind.contains("TABLE") => CompletionItemKind::CLASS,
                _ => CompletionItemKind::FUNCTION,
            };
            let kind = kind.to_lowercase().replace("base table", "table").replace('_', " ");
            let detail = if schema.is_empty() { kind } else { format!("{kind} · {schema}") };
            // Of a schema's objects, only what holds rows is usual after `FROM`.
            let rank = rank + u8::from(icon == CompletionItemKind::FUNCTION);
            self.name(name, detail, icon, rank);
        }
    }
}

fn needs_quotes(db_type: DatabaseType, name: &str) -> bool {
    use DatabaseType::*;
    let plain = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    // Without quotes these servers turn a name into lower or upper case.
    let folded = match db_type {
        Postgres | Redshift | Kingbase | Highgo | Uxdb | Vastbase | Gaussdb | OpenGauss | Sundb => name.to_lowercase(),
        Oracle | OceanbaseOracle | Dameng | Yashandb | Oscar | Xugu | Tibero | SapHana => name.to_uppercase(),
        _ => name.to_string(),
    };
    !plain || folded != name || is_reserved(name)
}

/// What the suggestions for one place came from.
pub struct Answer {
    pub items: Vec<CompletionItem>,
    /// The word that the suggestions replace, up to the cursor.
    pub start: usize,
    /// What has to be read to say more.
    pub needs: Vec<Need>,
}

/// Longer texts are looked at only this far around the cursor.
const REACH: usize = 256 * 1024;
const LONGEST_LIST: usize = 100;

pub struct SqlCompletionProvider {
    db_type: DatabaseType,
    words: Words,
    catalog: Rc<RefCell<Catalog>>,
    /// Reads what is missing, and then asks again.
    ask: crate::features::UiFn1<Vec<Need>>,
    /// The text and cursor of the last question. `None` once the user has done something with the
    /// list: what arrives later must not change it under their hands.
    waiting: RefCell<Option<(Rope, usize, bool)>>,
    /// A character is about to be deleted while the list is open, which goes on with the word.
    deleting: Cell<bool>,
    /// The next question is the last one, and whether that one asked for a list.
    again: Cell<Option<bool>>,
}

impl SqlCompletionProvider {
    pub fn new(
        db_type: DatabaseType,
        catalog: Rc<RefCell<Catalog>>,
        ask: impl Fn(Vec<Need>, &mut Window, &mut App) + 'static,
    ) -> Self {
        let (waiting, deleting, again) = Default::default();
        Self { db_type, words: Words::of(db_type), catalog, ask: std::rc::Rc::new(ask), waiting, deleting, again }
    }

    /// The suggestions at `cursor`. `asked_for` says that the user wants a list even if there is
    /// nothing left to complete.
    pub fn answer(&self, text: &Rope, cursor: usize, asked_for: bool) -> Answer {
        let nothing = Answer { items: Vec::new(), start: cursor, needs: Vec::new() };
        let from = match cursor.checked_sub(REACH) {
            Some(from) => text.line_start_offset(text.offset_to_point(from).row),
            None => 0,
        };
        let to = (cursor + REACH).min(text.len());
        let to = (to..=text.len()).find(|at| text.is_char_boundary(*at)).unwrap_or(text.len());
        let part = text.slice(from..to).to_string();
        let Some((statement, place)) = Statement::at(&part, cursor - from, self.db_type) else { return nothing };
        if place.typed.is_empty() && place.qualifier.is_empty() && !asked_for {
            return nothing;
        }
        let mut needs = Needs { catalog: &self.catalog.borrow(), found: Vec::new() };
        let mut found = self.suggest(&statement, &place, &mut needs).found;
        found.sort_by_key(|s| (s.order.0, s.order.1, !s.complete, s.order.2));
        let start = from + place.range.start;
        let needs = needs.found;
        // The word is there already, so Enter and Tab have to mean what they always mean.
        if !asked_for && !place.typed.is_empty() && found.first().is_some_and(|s| s.complete) {
            return Answer { items: Vec::new(), start, needs };
        }
        let mut seen = HashSet::new();
        found.retain(|s| seen.insert((s.label.clone(), s.detail.clone())));
        found.truncate(LONGEST_LIST);
        let position = |offset: usize| text.offset_to_position(from + offset);
        let item = |s: Suggestion| CompletionItem {
            label: s.label,
            detail: Some(s.detail),
            kind: Some(s.kind),
            filter_text: Some(place.typed.clone()),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range: lsp_types::Range { start: position(s.range.start), end: position(s.range.end) },
                new_text: s.insert,
            })),
            ..Default::default()
        };
        Answer { items: found.into_iter().map(item).collect(), start, needs }
    }

    fn suggest<'a>(&self, statement: &Statement, place: &'a Place, needs: &mut Needs) -> Suggestions<'a> {
        let mut out = Suggestions { db_type: self.db_type, place, found: Vec::new() };
        needs.ask(Need::Schemas);
        let visible = statement.visible(place);
        // Ask for them now, so that they are there when a column is typed.
        let columns: Vec<_> = visible.iter().map(|source| needs.columns(statement, source, 0)).collect();
        let home = &needs.catalog.home.clone();
        let catalog = needs.catalog;

        if let Some(qualifier) = place.qualifier.last() {
            let source = visible.iter().position(|s| place.qualifier.len() == 1 && same(s.name(), qualifier));
            if let Some(ix) = source.filter(|_| place.expects != Expects::Table) {
                for (name, kind) in &columns[ix] {
                    out.name(name, kind.clone(), CompletionItemKind::FIELD, 0);
                }
                return out;
            }
            // `schema.`, `database.schema.`, or `schema.table.` and `table.`, whose columns follow.
            if let Some(schema) = spelled(catalog.schemas.iter(), qualifier) {
                needs.ask(Need::Objects { schema: schema.clone() });
                out.objects(schema, catalog.objects.get(schema).map_or(&[], Vec::as_slice), 0);
            }
            if place.expects != Expects::Table {
                for (name, kind) in needs.columns_of(&place.qualifier) {
                    out.name(&name, kind, CompletionItemKind::FIELD, 0);
                }
            }
            return out;
        }

        if place.quoted {
            // Only a name can stand in quotes.
        } else {
            self.words(statement, place, &mut out);
        }
        if place.expects == Expects::Name {
            return out;
        }
        needs.ask(Need::Objects { schema: home.clone() });
        let objects = catalog.objects.get(home).map_or(&[][..], Vec::as_slice);
        let schemas = catalog.schemas.iter().filter(|schema| *schema != home);
        match place.expects {
            Expects::Statement | Expects::Name => {}
            Expects::Table => {
                for named in &statement.named {
                    out.name(named.name(), "WITH".into(), CompletionItemKind::CLASS, 0);
                }
                out.objects(home, objects, 0);
                for schema in schemas {
                    out.name(schema, "schema".into(), CompletionItemKind::MODULE, 1);
                }
            }
            Expects::Value | Expects::Keyword => {
                // After a complete value a keyword is more likely than all of these.
                let rank = if place.expects == Expects::Value { 0 } else { 5 };
                self.columns(&visible, &columns, rank, &mut out);
                if visible.is_empty() {
                    for ((_, table), columns) in &catalog.columns {
                        for (name, kind) in columns {
                            out.name(name, format!("{kind} · {table}"), CompletionItemKind::FIELD, rank + 3);
                        }
                    }
                }
                out.objects(home, objects, rank + 4);
                for schema in schemas {
                    out.name(schema, "schema".into(), CompletionItemKind::MODULE, rank + 5);
                }
            }
        }
        out
    }

    fn columns(&self, visible: &[&Source], columns: &[Vec<(String, String)>], rank: u8, out: &mut Suggestions) {
        let several = |name: &str| columns.iter().filter(|c| c.iter().any(|(n, _)| same(n, name))).count() > 1;
        for (source, columns) in visible.iter().zip(columns) {
            let of = source.name();
            for (name, kind) in columns {
                let detail = if of.is_empty() { kind.clone() } else { format!("{kind} · {of}") };
                if several(name) && !of.is_empty() && !out.place.quoted {
                    let insert = format!("{}.{}", out.written(of), out.written(name));
                    out.add(name, format!("{of}.{name}"), insert, detail, CompletionItemKind::FIELD, rank);
                } else {
                    out.name(name, detail, CompletionItemKind::FIELD, rank);
                }
            }
            if !of.is_empty() {
                out.name(of, source.path.join("."), CompletionItemKind::CLASS, rank + 1);
            }
        }
    }

    fn words(&self, statement: &Statement, place: &Place, out: &mut Suggestions) {
        const STARTS: [&str; 12] = [
            "SELECT", "INSERT", "UPDATE", "DELETE", "WITH", "CREATE", "ALTER", "DROP", "MERGE", "EXPLAIN", "TRUNCATE",
            "CALL",
        ];
        /// What goes on after a table or a column.
        const FOLLOWS: [&str; 50] = [
            "AND",
            "AS",
            "ASC",
            "BETWEEN",
            "COLLATE",
            "CONNECT",
            "CROSS",
            "DESC",
            "ELSE",
            "END",
            "EXCEPT",
            "FETCH",
            "FILTER",
            "FINAL",
            "FOR",
            "FORCE",
            "FROM",
            "FULL",
            "GROUP",
            "HAVING",
            "ILIKE",
            "IN",
            "INNER",
            "INTERSECT",
            "INTO",
            "IS",
            "JOIN",
            "LEFT",
            "LIKE",
            "LIMIT",
            "MINUS",
            "NATURAL",
            "NOT",
            "OFFSET",
            "ON",
            "OR",
            "ORDER",
            "OVER",
            "PARTITION",
            "PREWHERE",
            "RETURNING",
            "RIGHT",
            "SET",
            "START",
            "TABLESAMPLE",
            "THEN",
            "UNION",
            "USING",
            "WHERE",
            "WINDOW",
        ];
        let rank = match place.expects {
            Expects::Keyword | Expects::Name => 0,
            Expects::Statement => 0,
            Expects::Value => 2,
            Expects::Table => 3,
        };
        for (ix, keyword) in self.words.keywords.iter().enumerate() {
            let words: Vec<&str> = keyword.split(' ').collect();
            let (range, there) = statement.range_of_keyword(place, &words);
            // `GROUP BY` can be found by either word, but not by letters across them.
            let of_first = fit(&words[there..].join(" "), &place.typed);
            let of_later = words[there + 1..].iter().filter_map(|word| fit(word, &place.typed)).min();
            let Some(fit) = of_first.or(of_later.filter(|fit| *fit == 0).map(|_| 1)) else { continue };
            if place.expects == Expects::Name && (fit > 0 || !FOLLOWS.contains(&words[0])) {
                continue;
            }
            let starts = STARTS.contains(&words[0]);
            let rare =
                u8::from(ix >= self.words.frequent) + 2 * u8::from(place.expects == Expects::Statement && !starts);
            out.found.push(Suggestion {
                label: keyword.to_string(),
                insert: keyword.to_string(),
                detail: "keyword".into(),
                kind: CompletionItemKind::KEYWORD,
                range,
                // Between the names of one kind and the next there is no room, so the rare ones wait.
                order: (fit, if rare == 0 { rank } else { rank + 1 + rare }, ix),
                complete: words.len() == 1 && same(keyword, &place.typed),
            });
        }
        if matches!(place.expects, Expects::Statement | Expects::Name) {
            return;
        }
        const WITHOUT_PARENTHESES: [&str; 8] = [
            "CURRENT_DATE",
            "CURRENT_TIME",
            "CURRENT_TIMESTAMP",
            "CURRENT_USER",
            "SESSION_USER",
            "LOCALTIME",
            "LOCALTIMESTAMP",
            "CURRENT_CATALOG",
        ];
        for (name, parameters) in &self.words.functions {
            let call = parameters.is_empty() && !WITHOUT_PARENTHESES.contains(name) && !statement.is_called(place);
            let insert = if call { format!("{name}()") } else { name.to_string() };
            let detail = format!("({parameters})");
            out.add(name, name.to_string(), insert, detail, CompletionItemKind::FUNCTION, rank + 1);
        }
    }
}

/// Finds columns in the catalog and remembers what is missing there.
struct Needs<'a> {
    catalog: &'a Catalog,
    found: Vec<Need>,
}

impl Needs<'_> {
    fn ask(&mut self, need: Need) {
        let possible = self.catalog.known || need == Need::Schemas;
        if possible && !self.catalog.asked.contains(&need) && !self.found.contains(&need) {
            self.found.push(need);
        }
    }

    /// The columns of `[schema, table]` or `[table]`.
    fn columns_of(&mut self, path: &[String]) -> Vec<(String, String)> {
        let catalog = self.catalog;
        let Some(table) = path.last() else { return Vec::new() };
        let schema = match path.len().checked_sub(2) {
            Some(ix) => match spelled(catalog.schemas.iter(), &path[ix]) {
                Some(schema) => schema,
                None => return Vec::new(),
            },
            None => &catalog.home,
        };
        let Some(objects) = catalog.objects.get(schema) else {
            self.ask(Need::Objects { schema: schema.clone() });
            return Vec::new();
        };
        let Some(table) = spelled(objects.iter().map(|(name, _)| name), table) else { return Vec::new() };
        self.ask(Need::Columns { schema: schema.clone(), table: table.clone() });
        catalog.columns.get(&(schema.clone(), table.clone())).cloned().unwrap_or_default()
    }

    /// The columns of a table, of a query in parentheses or of a query named by `WITH`.
    fn columns(&mut self, statement: &Statement, source: &Source, depth: usize) -> Vec<(String, String)> {
        // A recursive query names itself.
        if depth > 8 {
            return Vec::new();
        }
        let named = statement.named.iter().find(|n| source.path.len() == 1 && same(n.name(), &source.path[0]));
        let source = named.unwrap_or(source);
        if !source.columns.is_empty() {
            return source.columns.iter().map(|name| (name.clone(), "column".into())).collect();
        }
        let Some(body) = &source.body else { return self.columns_of(&source.path) };
        let mut out = Vec::new();
        for output in statement.outputs(body) {
            match output {
                Ok(name) => out.push((name, "column".into())),
                Err(all_of) => out.extend(self.columns(statement, all_of, depth + 1)),
            }
        }
        out
    }
}

impl CompletionProvider for SqlCompletionProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let invoked = trigger.trigger_kind == CompletionTriggerKind::INVOKED;
        let asked_for = self.again.take().unwrap_or(invoked);
        *self.waiting.borrow_mut() = Some((text.clone(), offset, asked_for));
        let answer = self.answer(text, offset, asked_for);
        if !answer.needs.is_empty() {
            (self.ask)(answer.needs, window, cx);
        }
        Task::ready(Ok(CompletionResponse::Array(answer.items)))
    }

    /// One typed character of a word or a dot. A pasted text is complete.
    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        let deleting = self.deleting.take();
        let mut characters = new_text.chars();
        match (characters.next(), characters.next()) {
            (None, _) => deleting,
            // The editor adds the second quote.
            (Some(c), None) => c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '#'),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests;
