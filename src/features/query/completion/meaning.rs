//! What a word in a statement means: for the text that shows over it, and for going to where it is
//! defined.

use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use anyhow::Result;
use gpui_kit::component::input::{DefinitionProvider, EditorState, HoverProvider, Rope};
use gpui_kit::{Action, App, Entity, SharedString, Task, Window};
use lsp_types::{
    CodeAction, Hover, HoverContents, LocationLink, MarkupContent, MarkupKind, ShowDocumentParams, TextEdit, Uri,
};

use super::*;

#[derive(Clone, Debug)]
pub enum Meaning {
    /// Something that the database holds.
    Object { schema: String, object: NamedObject },
    /// A column, and the table that has it if that is one of the database.
    Column { of: String, table: Option<(String, String)>, column: NamedColumn, key: Option<ForeignKeyInfo> },
    /// A name that the statement gives, and where it does.
    Own { name: String, stands_for: String, at: Range<usize> },
    /// A function of the language.
    Function(String),
}

/// Opens what the database holds under a name, in the connection of the query in front.
#[derive(Clone, Debug, PartialEq, Eq, Action)]
#[action(namespace = thoptera, no_json)]
pub struct Goto {
    pub schema: String,
    pub name: String,
    pub kind: String,
}

impl SqlCompletionProvider {
    /// The word at `cursor` with its place in the text and what it means, and what has to be read to
    /// say more.
    pub fn meaning(&self, text: &Rope, cursor: usize) -> (Option<(Range<usize>, Meaning)>, Vec<Need>) {
        let whole = text.len() <= 2 * REACH;
        let part = if whole { text.to_string() } else { String::new() };
        // At the first letter of a word the word begins, and does not end.
        let next = part.get(cursor..).and_then(|rest| rest.chars().next());
        let cursor = cursor + next.filter(|c| c.is_alphanumeric() || "_\"`[$#".contains(*c)).map_or(0, char::len_utf8);
        let catalog = self.catalog.borrow();
        let mut needs = Needs { catalog: &catalog, found: Vec::new() };
        needs.ask(Need::Schemas);
        let found = Statement::whole(&part, cursor, self.db_type)
            .filter(|(_, place)| !place.typed.is_empty())
            .and_then(|(statement, place)| {
                let meaning = self.meaning_of(&statement, &place, &mut needs)?;
                Some((place.range, meaning))
            });
        (found, needs.found)
    }

    fn meaning_of(&self, statement: &Statement, place: &Place, needs: &mut Needs) -> Option<Meaning> {
        let own = |source: &Source, stands_for: String| {
            let (name, at) = (source.name().to_string(), statement.called_range(source)?);
            Some(Meaning::Own { name, stands_for, at })
        };
        let named = |name: &str| statement.named.iter().find(|named| same(named.name(), name));
        let here = |range: Option<Range<usize>>| range.as_ref() == Some(&place.range);
        // As a table.
        if let Some(source) = statement.sources.iter().find(|source| here(statement.table_range(source))) {
            if let Some(query) = named(&source.path[0]).filter(|_| source.path.len() == 1) {
                return own(query, "a query of this statement".into());
            }
            if let Some(object) = object_at(&source.path, needs) {
                return Some(object);
            }
            // `UPDATE o SET … FROM orders o`
            let alias = |other: &&Source| other.alias.is_some() && other.name() == source.name();
            let of = statement.sources.iter().filter(|_| source.path.len() == 1).find(alias)?;
            return own(of, of.path.join("."));
        }
        if let Some(query) = statement.named.iter().find(|query| here(statement.called_range(query))) {
            return own(query, "a query of this statement".into());
        }
        let path: Vec<String> = place.qualifier.iter().chain([&place.typed]).cloned().collect();
        let visible = statement.visible(place);
        let source_named = |name: &str| visible.iter().copied().find(|source| same(source.name(), name));
        let of_source = |source: &Source| match &source.alias {
            Some(_) => own(source, if source.path.is_empty() { "a query".into() } else { source.path.join(".") }),
            None => None,
        };
        if statement.qualifies(place) && place.qualifier.is_empty() {
            if let Some(source) = source_named(&place.typed) {
                return of_source(source).or_else(|| object_at(&source.path, needs));
            }
            return object_at(&path, needs);
        }
        if statement.is_called(place) {
            let known = object_at(&path, needs);
            let function = self.words.functions.iter().find(|(name, _)| same(name, &place.typed));
            return known.or(function.map(|(name, _)| Meaning::Function(name.to_string())));
        }
        let column_of = |source: &Source, needs: &mut Needs| {
            let columns = needs.columns(statement, source, 0);
            let column = columns.list.iter().find(|column| same(&column.name, &place.typed))?.clone();
            let query = source.path.len() == 1 && named(&source.path[0]).is_some();
            let table = if query { None } else { needs.table_of(&source.path) };
            let key = columns.key(&column.name).cloned();
            Some(Meaning::Column { of: source.name().into(), table, column, key })
        };
        let column = match place.qualifier.as_slice() {
            [] => visible.iter().find_map(|source| column_of(source, needs)),
            [one] => match source_named(one) {
                Some(source) => column_of(source, needs),
                None => statement.excluded().filter(|_| same(one, "excluded")).and_then(|s| column_of(s, needs)),
            },
            _ => None,
        };
        if column.is_some() {
            return column;
        }
        if place.qualifier.is_empty() {
            if let Some(source) = source_named(&place.typed) {
                return of_source(source).or_else(|| object_at(&source.path, needs));
            }
        } else if let Some((schema, table)) = needs.table_of(&place.qualifier) {
            let columns = needs.columns_of(&place.qualifier);
            if let Some(column) = columns.list.iter().find(|column| same(&column.name, &place.typed)) {
                let key = columns.key(&column.name).cloned();
                let (of, table) = (table.clone(), Some((schema, table)));
                return Some(Meaning::Column { of, table, column: column.clone(), key });
            }
        }
        let function = self.words.functions.iter().find(|(name, _)| same(name, &place.typed));
        let function = function.filter(|(name, _)| WITHOUT_PARENTHESES.contains(name) && !place.quoted);
        function.map(|(name, _)| Meaning::Function(name.to_string())).or_else(|| object_at(&path, needs))
    }

    /// What is said about a word, as Markdown.
    pub fn about(&self, meaning: &Meaning) -> String {
        match meaning {
            Meaning::Object { schema, object } => about_object(schema, object, &self.catalog.borrow()),
            Meaning::Column { of, column, key, .. } => describe(column, of, key.as_ref()).1,
            Meaning::Own { name, stands_for, .. } => format!("{} stands for {} here.", plain(name), plain(stands_for)),
            Meaning::Function(name) => {
                let parameters = self.words.functions.get(name.as_str()).copied().unwrap_or_default();
                about_function(name, parameters)
            }
        }
    }

    /// Shows what the last question for a definition found outside the text.
    pub fn show_document(&self, _: &ShowDocumentParams, window: &mut Window, cx: &mut App) -> bool {
        let Some(goto) = self.goes_to.borrow().clone() else { return false };
        window.dispatch_action(Box::new(goto), cx);
        true
    }
}

fn object_at(path: &[String], needs: &mut Needs) -> Option<Meaning> {
    let (schema, name) = needs.table_of(path)?;
    let object = needs.catalog.objects.get(&schema)?.iter().find(|object| object.name == name)?.clone();
    if object.kind.to_uppercase().contains("TABLE") || object.kind.to_uppercase().contains("VIEW") {
        needs.ask(Need::Columns { schema: schema.clone(), table: name });
    }
    Some(Meaning::Object { schema, object })
}

/// Gives the editor what [`SqlCompletionProvider`] knows about a text.
#[derive(Clone)]
pub struct Knowledge(pub Rc<SqlCompletionProvider>);

impl Knowledge {
    /// What the word at `offset` means, once the database has said what is needed for that.
    fn meaning(
        &self,
        text: &Rope,
        offset: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Option<(Range<usize>, Meaning)>> {
        const PATIENCE: usize = 30;
        let (provider, text) = (self.0.clone(), text.clone());
        let (found, needs) = provider.meaning(&text, offset);
        if needs.is_empty() {
            return Task::ready(found);
        }
        (provider.ask)(needs, window, cx);
        window.spawn(cx, async move |cx| {
            let mut last = found;
            for _ in 0..PATIENCE {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let (found, needs) = provider.meaning(&text, offset);
                last = found;
                if !needs.is_empty() {
                    // Each answer can lead to another question: the schemas first, then their tables.
                    let _ = cx.update(|window, cx| (provider.ask)(needs, window, cx));
                } else if last.is_some() {
                    break;
                }
            }
            last
        })
    }
}

impl HoverProvider for Knowledge {
    fn hover(&self, text: &Rope, offset: usize, window: &mut Window, cx: &mut App) -> Task<Result<Option<Hover>>> {
        let (provider, text) = (self.0.clone(), text.clone());
        let meaning = self.meaning(&text, offset, window, cx);
        cx.spawn(async move |_| {
            Ok(meaning.await.map(|(range, meaning)| Hover {
                contents: HoverContents::Markup(MarkupContent {
                    kind: MarkupKind::Markdown,
                    value: provider.about(&meaning),
                }),
                range: Some(lsp_types::Range {
                    start: text.offset_to_position(range.start),
                    end: text.offset_to_position(range.end),
                }),
            }))
        })
    }
}

impl DefinitionProvider for Knowledge {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<LocationLink>>> {
        let (provider, text) = (self.0.clone(), text.clone());
        let meaning = self.meaning(&text, offset, window, cx);
        cx.spawn(async move |_| {
            let Some((word, meaning)) = meaning.await else { return Ok(Vec::new()) };
            let position = |range: &Range<usize>| lsp_types::Range {
                start: text.offset_to_position(range.start),
                end: text.offset_to_position(range.end),
            };
            let (goto, target) = match meaning {
                Meaning::Own { at, .. } => (None, at),
                Meaning::Object { schema, object } => {
                    (Some(Goto { schema, name: object.name, kind: object.kind }), word.clone())
                }
                Meaning::Column { table: Some((schema, name)), .. } => {
                    let kind = provider.catalog.borrow().objects.get(&schema).and_then(|objects| {
                        objects.iter().find(|object| object.name == name).map(|object| object.kind.clone())
                    });
                    (Some(Goto { schema, name, kind: kind.unwrap_or_default() }), word.clone())
                }
                Meaning::Column { .. } | Meaning::Function(_) => return Ok(Vec::new()),
            };
            provider.goes_to.replace(goto);
            Ok(vec![LocationLink {
                origin_selection_range: Some(position(&word)),
                target_uri: "thoptera:definition".parse::<Uri>()?,
                target_range: position(&target),
                target_selection_range: position(&target),
            }])
        })
    }
}

impl gpui_kit::component::input::CodeActionProvider for Knowledge {
    fn id(&self) -> SharedString {
        "sql".into()
    }

    fn code_actions(
        &self,
        state: Entity<EditorState>,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<CodeAction>>> {
        let text = state.read(cx).text();
        let problems = self.0.problems.borrow();
        let touched = problems.iter().filter(|p| p.range.start <= range.end && range.start <= p.range.end);
        let action = |fix: &problems::Fix| {
            let range = lsp_types::Range {
                start: text.offset_to_position(fix.range.start),
                end: text.offset_to_position(fix.range.end),
            };
            let edit = TextEdit { range, new_text: fix.text.clone() };
            Ok(CodeAction {
                title: fix.title.clone(),
                data: Some(serde_json::to_value(edit)?),
                ..CodeAction::default()
            })
        };
        Task::ready(touched.flat_map(|problem| &problem.fixes).map(action).collect())
    }

    fn perform_code_action(
        &self,
        state: Entity<EditorState>,
        action: CodeAction,
        _: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<()>> {
        let edit =
            action.data.ok_or_else(|| anyhow::anyhow!("no edit")).and_then(|edit| Ok(serde_json::from_value(edit)?));
        Task::ready(edit.map(|edit: TextEdit| {
            state.update(cx, |state, cx| state.apply_lsp_edits(&vec![edit], window, cx));
        }))
    }
}
