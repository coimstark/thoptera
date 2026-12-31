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
    CompletionTriggerKind, Documentation, MarkupContent, MarkupKind, TextEdit,
};

mod context;
mod guide;
mod joins;
mod load;
mod meaning;
mod problems;
mod templates;
mod words;

use crate::app::{NamedColumn, NamedObject};
use crate::persistence::Snippet;
use context::{Bare, Expects, Name, Place, Source, Statement};
pub use context::{Mention, changes_structure, mentions};
use dbx_core::db::ForeignKeyInfo;
pub use guide::{Guide, render_guide};
pub use load::{load, with_keys};
pub use meaning::{Goto, Knowledge, Meaning};
pub use problems::{Finding, Severity};
pub use templates::{Fields, Template, general as general_templates, parse as parse_template};
pub use words::functions_of;
use words::{NOT_IN_MARIADB, Words, help, is_reserved};

/// Something in the database that a suggestion needed and that was not known yet.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Need {
    Schemas,
    Objects {
        schema: String,
    },
    Columns {
        schema: String,
        table: String,
    },
    /// Which tables refer to which: more than the keys of one table, which come with its columns.
    Keys {
        schema: String,
    },
}

/// What is known about the database. It grows while somebody types.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    /// Whether the schemas were read. Nothing else can be asked for before.
    pub known: bool,
    /// The server is MariaDB, which lacks some functions of MySQL.
    pub mariadb: bool,
    /// Schemas, or databases where a statement reaches those.
    pub schemas: Vec<String>,
    /// Where names without a schema belong.
    pub home: String,
    /// The objects of each schema.
    pub objects: HashMap<String, Vec<NamedObject>>,
    /// The columns, by schema and table.
    pub columns: HashMap<(String, String), Vec<NamedColumn>>,
    /// The foreign keys, by schema and table. Only what the database says, nothing guessed.
    pub keys: HashMap<(String, String), Vec<ForeignKeyInfo>>,
    /// Each is read once, also if that fails.
    pub asked: HashSet<Need>,
}

impl Catalog {
    /// The views in the schema that names belong to.
    pub fn views(&self) -> HashSet<String> {
        let objects = self.objects.get(&self.home).into_iter().flatten();
        objects.filter(|o| o.kind.to_uppercase().contains("VIEW")).map(|o| o.name.clone()).collect()
    }
}

/// The user's own snippets, which every editor suggests.
#[derive(Clone, Debug, Default)]
pub struct OwnSnippets(pub Rc<Vec<Snippet>>);

impl gpui_kit::Global for OwnSnippets {}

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
    if in_order && name.chars().next() == typed.chars().next() {
        return Some(2);
    }
    is_slip(&name, &typed).then_some(SLIP)
}

/// The fit of a name that was typed with one mistake.
const SLIP: u8 = 3;

/// Whether `typed` is the beginning of `name` with one letter too many, missing, wrong or in the
/// wrong place. Short words are left alone: nearly everything is one letter away from them.
fn is_slip(name: &str, typed: &str) -> bool {
    let (name, typed): (Vec<char>, Vec<char>) = (name.chars().collect(), typed.chars().collect());
    if typed.len() < 4 || name.len() + 1 < typed.len() {
        return false;
    }
    let same = name.iter().zip(&typed).take_while(|(a, b)| a == b).count();
    let (name, typed) = (&name[same..], &typed[same..]);
    let goes_on = |name: &[char], typed: &[char]| name.starts_with(typed);
    (typed.len() > 1
        && name.len() > 1
        && name[0] == typed[1]
        && name[1] == typed[0]
        && goes_on(&name[2..], &typed[2..]))
        || (!name.is_empty() && goes_on(&name[1..], typed))
        || (!typed.is_empty() && goes_on(name, &typed[1..]))
        || (!name.is_empty() && !typed.is_empty() && goes_on(&name[1..], &typed[1..]))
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
    /// What it is, as Markdown.
    about: String,
    /// The places in `insert` to fill in.
    fields: Vec<Range<usize>>,
    /// It corrects what was typed instead of completing it.
    corrects: bool,
}

/// Text of the database inside Markdown: whatever it holds, it stays text.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_punctuation() && !matches!(c, ',' | ':' | ';' | '\'' | '"' | '/' | '?' | '%') {
            out.push('\\');
        }
        out.push(if c.is_control() { ' ' } else { c });
    }
    out
}

/// A meaning with an example under it. In a narrow window only the first line is shown.
fn with_example(meaning: &str, example: &str) -> String {
    if example.is_empty() { meaning.into() } else { format!("{meaning}\n\n```sql\n{example}\n```") }
}

/// Collects what fits.
struct Suggestions<'a> {
    db_type: DatabaseType,
    place: &'a Place,
    found: Vec<Suggestion>,
    /// Tables of the usual schema that a foreign key connects with the statement. They come first.
    linked: HashSet<String>,
}

impl Suggestions<'_> {
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        name: &str,
        label: String,
        insert: String,
        detail: String,
        kind: CompletionItemKind,
        rank: u8,
        about: String,
    ) {
        let Some(fit) = fit(name, &self.place.typed) else { return };
        let order = (fit, rank, self.found.len());
        let complete = same(name, &self.place.typed) && !insert.ends_with("()");
        let (range, fields) = (self.place.range.clone(), Vec::new());
        self.found.push(Suggestion {
            label,
            insert,
            detail,
            kind,
            range,
            order,
            complete,
            about,
            fields,
            corrects: fit == SLIP,
        });
    }

    fn name(&mut self, name: &str, detail: String, kind: CompletionItemKind, rank: u8, about: String) {
        self.add(name, name.to_string(), self.written(name), detail, kind, rank, about);
    }

    /// `typed` can also be meant for a word inside the label.
    fn template(&mut self, template: Template, detail: &str, rank: u8) {
        let Some(fit) = fit(&template.label, &self.place.typed).filter(|fit| *fit < 2) else { return };
        let (insert, fields) = parse_template(&template.body);
        let about = with_example(&template.about, &insert);
        let order = (fit, rank, self.found.len());
        self.found.push(Suggestion {
            label: template.label,
            insert,
            detail: detail.into(),
            kind: CompletionItemKind::SNIPPET,
            range: self.place.range.clone(),
            order,
            complete: false,
            about,
            fields,
            corrects: false,
        });
    }

    /// A name as it has to stand in a statement.
    fn written(&self, name: &str) -> String {
        if self.place.quoted || needs_quotes(self.db_type, name) {
            quote_table_identifier(Some(self.db_type), name)
        } else {
            name.to_string()
        }
    }

    /// A name that the statement itself gives, as it stands there.
    fn as_written(&self, name: &Name) -> String {
        if !self.place.quoted || name.written != name.text {
            name.written.clone()
        } else {
            quote_table_identifier(Some(self.db_type), &folded(self.db_type, &name.text))
        }
    }

    fn own_name(&mut self, name: &Name, detail: String, kind: CompletionItemKind, rank: u8, about: String) {
        let insert = self.as_written(name);
        self.add(&name.text, name.text.clone(), insert, detail, kind, rank, about);
    }

    /// Several names at once. It is found by each of them.
    #[allow(clippy::too_many_arguments)]
    fn list(
        &mut self,
        label: String,
        parts: &[&str],
        insert: String,
        detail: String,
        range: Range<usize>,
        about: String,
    ) {
        let typed = &self.place.typed;
        let Some(fit) = parts.iter().filter_map(|part| fit(part, typed)).min().filter(|fit| *fit < 2) else { return };
        // One name that is typed is meant alone.
        let order = (fit, u8::from(!typed.is_empty()), 0);
        let (kind, fields) = (CompletionItemKind::REFERENCE, Vec::new());
        let (complete, corrects) = (false, false);
        self.found.push(Suggestion { label, insert, detail, kind, range, order, complete, about, fields, corrects });
    }

    fn column(&mut self, column: &NamedColumn, columns: &Columns, of: &str, rank: u8) {
        let (detail, about) = describe(column, of, columns.key(&column.name));
        match columns.given.iter().find(|given| given.text == column.name) {
            Some(given) => self.own_name(given, detail, CompletionItemKind::FIELD, rank, about),
            None => self.name(&column.name, detail, CompletionItemKind::FIELD, rank, about),
        }
    }

    fn objects(&mut self, schema: &str, objects: &[NamedObject], rank: u8, catalog: &Catalog) {
        for object in objects {
            let icon = match object.kind.to_uppercase() {
                kind if kind.contains("VIEW") => CompletionItemKind::INTERFACE,
                kind if kind.contains("TABLE") => CompletionItemKind::CLASS,
                _ => CompletionItemKind::FUNCTION,
            };
            let kind = object.kind.to_lowercase().replace("base table", "table").replace('_', " ");
            let detail = if schema.is_empty() { kind.clone() } else { format!("{kind} · {schema}") };
            // Of a schema's objects, only what holds rows is usual after `FROM`.
            let rank = rank + u8::from(icon == CompletionItemKind::FUNCTION);
            if fit(&object.name, &self.place.typed).is_none() {
                continue;
            }
            let about = about_object(schema, object, catalog);
            self.name(&object.name, detail, icon, rank, about);
            if let Some(added) = self.found.last_mut().filter(|_| self.linked.contains(&object.name)) {
                added.order.2 = 1; // Behind the same table with its condition.
            }
        }
    }
}

fn about_object(schema: &str, object: &NamedObject, catalog: &Catalog) -> String {
    let kind = object.kind.to_lowercase().replace("base table", "table").replace('_', " ");
    let mut about = format!("The {kind} **{}** in {}.", plain(&object.name), plain(schema));
    if !object.comment.trim().is_empty() {
        about.push_str(&format!("\n\n{}", plain(object.comment.trim())));
    }
    if let Some(columns) = catalog.columns.get(&(schema.to_string(), object.name.clone())) {
        let names = columns.iter().take(12).map(|column| plain(&column.name)).collect::<Vec<_>>().join(", ");
        let more = columns.len().saturating_sub(12);
        let more = if more > 0 { format!(" and {more} more") } else { String::new() };
        about.push_str(&format!("\n\nColumns: {names}{more}"));
    }
    about
}

/// A function of the language with its parameters, its meaning and an example.
fn about_function(name: &str, parameters: &str) -> String {
    let (meaning, example) = help(name).unwrap_or_default();
    let written = if WITHOUT_PARENTHESES.contains(&name) { String::new() } else { format!("({parameters})") };
    // The first line is all that a narrow window shows.
    let about = format!("**{}{}** {meaning}", plain(name), plain(&written));
    with_example(about.trim_end(), example)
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

/// The type of a column with what its keys say, and all of it as text.
fn describe(column: &NamedColumn, of: &str, key: Option<&ForeignKeyInfo>) -> (String, String) {
    let mark = match (column.primary, key) {
        (true, _) => "PK ",
        (false, Some(_)) => "FK ",
        _ => "",
    };
    let detail =
        if of.is_empty() { format!("{mark}{}", column.kind) } else { format!("{mark}{} · {of}", column.kind) };
    let name = if of.is_empty() { plain(&column.name) } else { format!("{}.{}", plain(of), plain(&column.name)) };
    let mut about = format!("**{name}** {}", plain(&column.kind));
    let mut facts = Vec::new();
    if column.primary {
        facts.push("Primary key: it identifies a row.".to_string());
    }
    if let Some(key) = key {
        facts.push(format!("Foreign key to {}.{}.", plain(&key.ref_table), plain(&key.ref_column)));
    }
    if column.generated {
        facts.push("The database gives the value itself.".into());
    }
    facts.push(if column.required { "Always has a value.".into() } else { "Can be NULL.".into() });
    about.push_str(&format!("\n\n{}", facts.join(" ")));
    if !column.comment.trim().is_empty() {
        about.push_str(&format!("\n\n{}", plain(column.comment.trim())));
    }
    (detail, about)
}

/// What a database makes of a name without quotes: these turn it into lower or upper case.
fn folded(db_type: DatabaseType, name: &str) -> String {
    use DatabaseType::*;
    match db_type {
        Postgres | Redshift | Kingbase | Highgo | Uxdb | Vastbase | Gaussdb | OpenGauss | Sundb => name.to_lowercase(),
        Oracle | OceanbaseOracle | Dameng | Yashandb | Oscar | Xugu | Tibero | SapHana => name.to_uppercase(),
        _ => name.to_string(),
    }
}

fn needs_quotes(db_type: DatabaseType, name: &str) -> bool {
    let plain = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    !plain || folded(db_type, name) != name || is_reserved(name)
}

/// What the suggestions for one place came from.
pub struct Answer {
    pub items: Vec<CompletionItem>,
    /// The word that the suggestions replace, up to the cursor.
    pub start: usize,
    /// What has to be read to say more.
    pub needs: Vec<Need>,
    /// The list opened by itself, or its best guess corrects what was typed. Enter is a new line
    /// then, unless the user has chosen something in the list.
    pub unasked: bool,
    /// The texts with places to fill in, and how much each of them replaces.
    offers: Vec<Offer>,
}

/// A text of the list that has fields, to recognize it once it was accepted.
#[derive(Clone, Debug)]
pub struct Offer {
    pub text: String,
    pub replaces: usize,
    pub fields: Vec<Range<usize>>,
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
    /// See [`Answer::unasked`].
    pub unasked: Cell<bool>,
    pub offers: RefCell<Vec<Offer>>,
    own: RefCell<Rc<Vec<Snippet>>>,
    /// What is wrong with the text, for the quick fixes.
    pub problems: RefCell<Vec<Finding>>,
    /// Where the last question for a definition leads, if that is not in the text.
    goes_to: RefCell<Option<Goto>>,
}

impl SqlCompletionProvider {
    pub fn new(
        db_type: DatabaseType,
        catalog: Rc<RefCell<Catalog>>,
        ask: impl Fn(Vec<Need>, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            db_type,
            words: Words::of(db_type),
            catalog,
            ask: Rc::new(ask),
            waiting: RefCell::default(),
            deleting: Cell::default(),
            again: Cell::default(),
            unasked: Cell::default(),
            offers: RefCell::default(),
            own: RefCell::default(),
            problems: RefCell::default(),
            goes_to: RefCell::default(),
        }
    }

    /// The suggestions at `cursor`. `asked_for` says that the user wants a list even if there is
    /// nothing left to complete.
    pub fn answer(&self, text: &Rope, cursor: usize, asked_for: bool) -> Answer {
        let nothing =
            || Answer { items: Vec::new(), start: cursor, needs: Vec::new(), unasked: false, offers: Vec::new() };
        let from = match cursor.checked_sub(REACH) {
            Some(from) => text.line_start_offset(text.offset_to_point(from).row),
            None => 0,
        };
        let to = (cursor + REACH).min(text.len());
        let to = (to..=text.len()).find(|at| text.is_char_boundary(*at)).unwrap_or(text.len());
        let part = text.slice(from..to).to_string();
        let Some((statement, place)) = Statement::at(&part, cursor - from, self.db_type) else { return nothing() };
        let bare = place.typed.is_empty() && place.qualifier.is_empty();
        let opens = bare && !asked_for;
        if opens && !(statement.asks_for_name(&place) && statement.is_open(&place)) {
            return nothing();
        }
        let mut needs = Needs { catalog: &self.catalog.borrow(), found: Vec::new() };
        let mut found = self.suggest(&statement, &place, &mut needs).found;
        found.sort_by_key(|s| (s.order.0, s.order.1, !s.complete, s.order.2));
        let start = from + place.range.start;
        let needs = needs.found;
        // The word is there already, so Enter and Tab have to mean what they always mean.
        if !asked_for && !place.typed.is_empty() && found.first().is_some_and(|s| s.complete) {
            return Answer { start, needs, ..nothing() };
        }
        if opens {
            // Only what the database holds: the keywords that could stand here are no help.
            found.retain(|s| !matches!(s.kind, CompletionItemKind::KEYWORD | CompletionItemKind::FUNCTION));
        }
        let unasked = !asked_for && (opens || found.first().is_some_and(|s| s.corrects));
        let mut seen = HashSet::new();
        found.retain(|s| seen.insert((s.label.clone(), s.detail.clone())));
        found.truncate(LONGEST_LIST);
        let offers = found.iter().filter(|s| !s.fields.is_empty());
        let offers =
            offers.map(|s| Offer { text: s.insert.clone(), replaces: s.range.len(), fields: s.fields.clone() });
        let offers = offers.collect();
        let position = |offset: usize| text.offset_to_position(from + offset);
        let item = |s: Suggestion| CompletionItem {
            label: s.label,
            detail: Some(s.detail),
            kind: Some(s.kind),
            documentation: Some(s.about)
                .filter(|about| !about.is_empty())
                .map(|value| Documentation::MarkupContent(MarkupContent { kind: MarkupKind::Markdown, value })),
            filter_text: Some(place.typed.clone()),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range: lsp_types::Range { start: position(s.range.start), end: position(s.range.end) },
                new_text: s.insert,
            })),
            ..Default::default()
        };
        Answer { items: found.into_iter().map(item).collect(), start, needs, unasked, offers }
    }

    fn suggest<'a>(&self, statement: &Statement, place: &'a Place, needs: &mut Needs) -> Suggestions<'a> {
        let mut out = Suggestions { db_type: self.db_type, place, found: Vec::new(), linked: HashSet::new() };
        needs.ask(Need::Schemas);
        let visible = statement.visible(place);
        // Ask for them now, so that they are there when a column is typed.
        let columns: Vec<_> = visible.iter().map(|source| needs.columns(statement, source, 0)).collect();
        let home = &needs.catalog.home.clone();
        let catalog = needs.catalog;

        if let Some(qualifier) = place.qualifier.last() {
            let source = visible.iter().position(|s| place.qualifier.len() == 1 && same(s.name(), qualifier));
            if let Some(ix) = source.filter(|_| place.expects != Expects::Table) {
                for column in &columns[ix].list {
                    out.column(column, &columns[ix], "", 0);
                }
                return out;
            }
            let excluded = (place.qualifier.len() == 1 && same(qualifier, "excluded")).then(|| statement.excluded());
            if let Some(target) = excluded.flatten() {
                let columns = needs.columns(statement, target, 0);
                for column in &columns.list {
                    out.column(column, &columns, "", 0);
                }
                return out;
            }
            // `schema.`, `database.schema.`, or `schema.table.` and `table.`, whose columns follow.
            if let Some(schema) = spelled(catalog.schemas.iter(), qualifier) {
                needs.ask(Need::Objects { schema: schema.clone() });
                out.objects(schema, catalog.objects.get(schema).map_or(&[], Vec::as_slice), 0, catalog);
            }
            if place.expects != Expects::Table {
                let columns = needs.columns_of(&place.qualifier);
                for column in &columns.list {
                    out.column(column, &columns, "", 0);
                }
            }
            return out;
        }

        if place.quoted {
            // Only a name can stand in quotes.
        } else {
            self.words(statement, place, &mut out);
            for own in self.own.borrow().iter().filter(|_| place.expects != Expects::Name) {
                let first = own.sql.trim().lines().next().unwrap_or_default();
                let about = format!("Your snippet {}. It begins with: {}", plain(&own.name), plain(first));
                let template = Template { label: own.name.clone(), about, body: own.sql.clone() };
                out.template(template, "snippet", if place.expects == Expects::Statement { 1 } else { 6 });
            }
        }
        if place.expects == Expects::Name {
            return out;
        }
        if let Some(bare) = statement.bare(place) {
            out.found.retain(|s| s.kind == CompletionItemKind::KEYWORD);
            match bare {
                Bare::Shared(joined, before) => {
                    let of = needs.columns(statement, joined, 0);
                    let others: Vec<_> = before.iter().map(|source| needs.columns(statement, source, 0)).collect();
                    let shared =
                        |c: &&NamedColumn| others.iter().any(|o| o.list.iter().any(|o| same(&o.name, &c.name)));
                    for column in of.list.iter().filter(shared) {
                        out.column(column, &of, "", 0);
                    }
                }
                Bare::Target(target, there) => {
                    let of = needs.columns(statement, target, 0);
                    let given: Vec<&str> = of.list.iter().filter(|c| !c.generated).map(|c| c.name.as_str()).collect();
                    if there.is_empty() && given.len() > 1 && statement.lists_columns(place) {
                        let all = given.iter().map(|name| out.written(name)).collect::<Vec<_>>().join(", ");
                        let about = format!(
                            "Each column of {} that needs a value from you: {}",
                            plain(target.name()),
                            plain(&all)
                        );
                        let (label, detail) = ("all columns".to_string(), format!("{} columns", given.len()));
                        let parts: Vec<&str> = ["all columns"].into_iter().chain(given).collect();
                        out.list(label, &parts, all, detail, place.range.clone(), about);
                    }
                    for column in of.list.iter().filter(|c| !there.iter().any(|name| same(name, &c.name))) {
                        out.column(column, &of, "", 0);
                    }
                }
            }
            return out;
        }
        if let Some((range, of)) = statement.star(place) {
            self.star(range, of, &visible, &columns, &mut out);
        }
        if let Some(parts) = statement.grouped(place).filter(|parts| {
            // A single column is in the list anyway.
            parts.len() > 1 || parts.iter().any(|part| part.contains('('))
        }) {
            let all = parts.join(", ");
            let about = "What SELECT returns without an aggregate such as COUNT or SUM. GROUP BY needs all of it.";
            let range = place.range.clone();
            out.list(all.clone(), &parts, all, "all not aggregated".into(), range, about.into());
        }
        needs.ask(Need::Objects { schema: home.clone() });
        let join = statement.join(place).filter(|_| !place.quoted);
        if let Some(join) = join {
            joins::suggest(join, statement, place, needs, &mut out);
        }
        let objects = catalog.objects.get(home).map_or(&[][..], Vec::as_slice);
        let schemas = catalog.schemas.iter().filter(|schema| *schema != home);
        match place.expects {
            Expects::Name => {}
            Expects::Statement => {
                for template in templates::general(self.db_type) {
                    out.template(template, "template", 1);
                }
                // The tables that begin like the word, with statements made for them.
                let typed = &place.typed;
                let meant = |o: &&NamedObject| typed.chars().count() > 1 && fit(&o.name, typed) == Some(0);
                for object in objects.iter().filter(meant).take(3) {
                    let kind = object.kind.to_uppercase();
                    if !kind.contains("TABLE") && !kind.contains("VIEW") {
                        continue;
                    }
                    let columns = needs.columns_of(std::slice::from_ref(&object.name));
                    let is_table = !kind.contains("VIEW");
                    for template in templates::of_table(self.db_type, &object.name, is_table, &columns.list) {
                        out.template(template, "template", 2);
                    }
                }
            }
            Expects::Table => {
                for named in &statement.named {
                    let about = format!("The query that WITH names {}.", plain(named.name()));
                    let name = Name { text: named.name().into(), written: named.written.clone() };
                    out.own_name(&name, "WITH".into(), CompletionItemKind::CLASS, 0, about);
                }
                out.objects(home, objects, 0, catalog);
                for schema in schemas {
                    out.name(schema, "schema".into(), CompletionItemKind::MODULE, 1, String::new());
                }
            }
            Expects::Value | Expects::Keyword => {
                // After a complete value a keyword is more likely than all of these.
                let rank = if place.expects == Expects::Value { 0 } else { 5 };
                self.columns(&visible, &columns, rank, &mut out);
                for name in statement.aliases(place, self.groups_by_alias()) {
                    let about = format!("The column that SELECT names {}.", plain(&name.text));
                    out.own_name(&name, "name in SELECT".into(), CompletionItemKind::FIELD, rank, about);
                }
                if visible.is_empty() {
                    for ((_, table), columns) in &catalog.columns {
                        for column in columns {
                            let (detail, about) = describe(column, table, None);
                            out.name(&column.name, detail, CompletionItemKind::FIELD, rank + 3, about);
                        }
                    }
                }
                out.objects(home, objects, rank + 4, catalog);
                for schema in schemas {
                    out.name(schema, "schema".into(), CompletionItemKind::MODULE, rank + 5, String::new());
                }
            }
        }
        out
    }

    /// The columns that a `*` stands for. Nothing if some of them are not known.
    fn star(
        &self,
        range: Range<usize>,
        of: Option<Name>,
        visible: &[&Source],
        columns: &[Columns],
        out: &mut Suggestions,
    ) {
        let mine = visible
            .iter()
            .zip(columns)
            .filter(|(source, _)| of.as_ref().is_none_or(|of| same(source.name(), &of.text)));
        let mine: Vec<_> = mine.collect();
        if mine.is_empty() || mine.iter().any(|(_, columns)| columns.list.is_empty()) {
            return;
        }
        let alone = mine.len() == 1 && of.is_none();
        let written = mine.iter().flat_map(|(source, columns)| {
            columns
                .list
                .iter()
                .map(move |column| (source, column, columns.given.iter().find(|g| g.text == column.name)))
        });
        let written: Vec<String> = written
            .map(|(source, column, given)| {
                let name = given.map_or_else(|| out.written(&column.name), |given| given.written.clone());
                if alone { name } else { format!("{}.{name}", source.written) }
            })
            .collect();
        let (all, detail) = (written.join(", "), format!("{} columns", written.len()));
        let about = format!("Writes the names in place of the star: {}", plain(&all));
        out.list("columns instead of *".into(), &[""], all, detail, range, about);
    }

    /// Whether `GROUP BY` can use the names that `SELECT` gives.
    fn groups_by_alias(&self) -> bool {
        use DatabaseType::*;
        matches!(self.db_type, Postgres | Mysql | Sqlite | DuckDb | ClickHouse)
    }

    fn columns(&self, visible: &[&Source], columns: &[Columns], rank: u8, out: &mut Suggestions) {
        let several = |name: &str| columns.iter().filter(|c| c.list.iter().any(|c| same(&c.name, name))).count() > 1;
        for (source, columns) in visible.iter().zip(columns) {
            let of = source.name();
            for column in &columns.list {
                let name = &column.name;
                if several(name) && !of.is_empty() && !out.place.quoted {
                    let (detail, about) = describe(column, of, columns.key(name));
                    let given = columns.given.iter().find(|given| given.text == *name);
                    let written = given.map_or_else(|| out.written(name), |given| given.written.clone());
                    let insert = format!("{}.{written}", source.written);
                    out.add(name, format!("{of}.{name}"), insert, detail, CompletionItemKind::FIELD, rank, about);
                } else {
                    out.column(column, columns, of, rank);
                }
            }
            if !of.is_empty() {
                let path = source.path.join(".");
                let about = if path.is_empty() || path == of {
                    format!("{} of this statement. A dot after it lists its columns.", plain(of))
                } else {
                    format!("{} stands for {} here. A dot after it lists its columns.", plain(of), plain(&path))
                };
                let name = Name { text: of.into(), written: source.written.clone() };
                out.own_name(&name, path, CompletionItemKind::CLASS, rank + 1, about);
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
        let next = statement.next(place);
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
            // What usually goes on from here comes before all others.
            let usual = next.iter().position(|next| next == keyword);
            let ix = usual.unwrap_or(next.len() + ix);
            // `FORM` is rather the usual `FROM` than the beginning of `FORMAT`.
            let place_in_list = if usual.is_some() && fit == SLIP { 1 } else { fit };
            let rare = u8::from(ix >= self.words.frequent + next.len())
                + 2 * u8::from(place.expects == Expects::Statement && !starts);
            out.found.push(Suggestion {
                label: keyword.to_string(),
                insert: keyword.to_string(),
                detail: "keyword".into(),
                kind: CompletionItemKind::KEYWORD,
                range,
                // Between the names of one kind and the next there is no room, so the rare ones wait.
                order: (place_in_list, if rare == 0 { rank } else { rank + 1 + rare }, ix),
                complete: words.len() == 1 && same(keyword, &place.typed),
                about: help(keyword).map(|(meaning, example)| with_example(meaning, example)).unwrap_or_default(),
                fields: Vec::new(),
                corrects: fit == SLIP,
            });
        }
        if matches!(place.expects, Expects::Statement | Expects::Name) {
            return;
        }
        let mariadb = self.catalog.borrow().mariadb;
        for (name, parameters) in &self.words.functions {
            if mariadb && NOT_IN_MARIADB.contains(name) {
                continue;
            }
            let call = parameters.is_empty() && !WITHOUT_PARENTHESES.contains(name) && !statement.is_called(place);
            let insert = if call { format!("{name}()") } else { name.to_string() };
            let detail = format!("({parameters})");
            let about = about_function(name, parameters);
            let label = name.to_string();
            out.add(name, label, insert, detail, CompletionItemKind::FUNCTION, rank + 1, about);
            // After something complete stands a keyword, so a function has to wait.
            if place.expects == Expects::Keyword
                && let Some(added) = out.found.last_mut().filter(|added| added.kind == CompletionItemKind::FUNCTION)
            {
                added.order.0 = added.order.0.max(2);
            }
        }
    }
}

/// The columns of something a statement reads from.
#[derive(Clone, Default)]
struct Columns {
    list: Vec<NamedColumn>,
    keys: Vec<ForeignKeyInfo>,
    /// Those that the statement itself names.
    given: Vec<Name>,
}

impl Columns {
    fn key(&self, column: &str) -> Option<&ForeignKeyInfo> {
        self.keys.iter().find(|key| key.column == column)
    }

    fn name(&mut self, name: Name) {
        self.list.push(NamedColumn { name: name.text.clone(), kind: "column".into(), ..NamedColumn::default() });
        self.given.push(name);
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

    /// The schema and the name of `[schema, table]` or `[table]` as the database spells them.
    fn table_of(&mut self, path: &[String]) -> Option<(String, String)> {
        let catalog = self.catalog;
        let table = path.last()?;
        let schema = match path.len().checked_sub(2) {
            Some(ix) => spelled(catalog.schemas.iter(), &path[ix])?,
            None => &catalog.home,
        };
        let Some(objects) = catalog.objects.get(schema) else {
            self.ask(Need::Objects { schema: schema.clone() });
            return None;
        };
        let table = spelled(objects.iter().map(|object| &object.name), table)?;
        Some((schema.clone(), table.clone()))
    }

    fn columns_of(&mut self, path: &[String]) -> Columns {
        let Some((schema, table)) = self.table_of(path) else { return Columns::default() };
        self.ask(Need::Columns { schema: schema.clone(), table: table.clone() });
        let place = (schema, table);
        let list = self.catalog.columns.get(&place).cloned().unwrap_or_default();
        Columns { list, keys: self.catalog.keys.get(&place).cloned().unwrap_or_default(), given: Vec::new() }
    }

    /// The columns of a table, of a query in parentheses or of a query named by `WITH`.
    fn columns(&mut self, statement: &Statement, source: &Source, depth: usize) -> Columns {
        // A recursive query names itself.
        if depth > 8 {
            return Columns::default();
        }
        let named = statement.named.iter().find(|n| source.path.len() == 1 && same(n.name(), &source.path[0]));
        let mut out = Columns::default();
        // `FROM t x (a, b)` gives the names of the last one that names them.
        let source = if source.columns.is_empty() { named.unwrap_or(source) } else { source };
        if !source.columns.is_empty() {
            source.columns.iter().cloned().for_each(|name| out.name(name));
            return out;
        }
        let Some(body) = &source.body else { return self.columns_of(&source.path) };
        for output in statement.outputs(body) {
            match output {
                Ok(name) => out.name(name),
                // The result of a query has no keys, whatever its columns are in the table.
                Err(all_of) => {
                    let of = self.columns(statement, all_of, depth + 1);
                    out.given.extend(of.given);
                    out.list.extend(of.list.into_iter().map(|column| NamedColumn {
                        primary: false,
                        generated: false,
                        ..column
                    }))
                }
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
        if let Some(own) = cx.try_global::<OwnSnippets>() {
            *self.own.borrow_mut() = own.0.clone();
        }
        let answer = self.answer(text, offset, asked_for);
        self.unasked.set(answer.unasked);
        self.offers.replace(answer.offers);
        if !answer.needs.is_empty() {
            (self.ask)(answer.needs, window, cx);
        }
        Task::ready(Ok(CompletionResponse::Array(answer.items)))
    }

    /// One typed character of a word, a dot, or the space before a name. A pasted text is complete.
    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        let deleting = self.deleting.take();
        let mut characters = new_text.chars();
        match (characters.next(), characters.next()) {
            (None, _) => deleting,
            // The editor adds the second parenthesis, and the second quote.
            (Some('('), None | Some(')')) => characters.next().is_none(),
            (Some(c), None) => c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '#' | ' '),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests;
