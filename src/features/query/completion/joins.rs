//! Which tables belong together, and by which columns.
//!
//! What the database says with a foreign key is marked as such. Where it says nothing, columns whose
//! names fit are offered as what they are: a guess.

use std::collections::BTreeMap;

use dbx_core::db::ForeignKeyInfo;
use lsp_types::CompletionItemKind;

use super::context::{Join, Place, Source, Statement};
use super::{Need, Needs, Suggestions, fit, plain, same};

/// A foreign key from the first table to the second, with its pairs of columns.
struct Link {
    pairs: Vec<(String, String)>,
}

/// The foreign keys among `keys` that lead to `table` in `schema`. One can have several columns.
fn links(keys: &[ForeignKeyInfo], own_schema: &str, schema: &str, table: &str) -> Vec<Link> {
    let mut found: BTreeMap<&str, Vec<(String, String)>> = BTreeMap::new();
    for key in keys {
        let in_schema = key.ref_schema.as_deref().filter(|s| !s.is_empty()).unwrap_or(own_schema);
        // SQLite does not always tell the column.
        if key.ref_table == table && in_schema == schema && !key.ref_column.is_empty() {
            found.entry(&key.name).or_default().push((key.column.clone(), key.ref_column.clone()));
        }
    }
    found.into_values().map(|pairs| Link { pairs }).collect()
}

/// `customers` as somebody writes it in `customer_id`.
fn singular(table: &str) -> String {
    let table = table.to_lowercase();
    if let Some(stem) = table.strip_suffix("ies") {
        return format!("{stem}y");
    }
    match table.strip_suffix('s') {
        Some(stem) if !stem.ends_with('s') => stem.into(),
        _ => table,
    }
}

pub(super) fn suggest(join: Join, statement: &Statement, place: &Place, needs: &mut Needs, out: &mut Suggestions) {
    let is_table = |source: &&Source| {
        source.body.is_none()
            && !(source.path.len() == 1 && statement.named.iter().any(|n| same(n.name(), &source.path[0])))
    };
    match join {
        Join::Table => {
            for source in statement.before(place).into_iter().filter(is_table) {
                tables(source, needs, out);
            }
        }
        Join::Condition => {
            let Some((target, others)) = statement.joined(place).filter(|(target, _)| is_table(target)) else { return };
            for other in others.into_iter().rev().filter(is_table) {
                conditions(target, other, needs, out);
            }
        }
    }
}

/// `left` and `right` as they have to stand in the statement.
fn condition(out: &Suggestions, left: &str, right: &str, pairs: &[(String, String)]) -> String {
    let part = |(a, b): &(String, String)| format!("{left}.{} = {right}.{}", out.written(a), out.written(b));
    pairs.iter().map(part).collect::<Vec<_>>().join(" AND ")
}

/// The tables that a foreign key connects with `source`, with their condition.
fn tables(source: &Source, needs: &mut Needs, out: &mut Suggestions) {
    let Some((schema, table)) = needs.table_of(&source.path) else { return };
    needs.ask(Need::Columns { schema: schema.clone(), table: table.clone() });
    needs.ask(Need::Keys { schema: schema.clone() });
    let catalog = needs.catalog;
    let mut found = Vec::new();
    for key in catalog.keys.get(&(schema.clone(), table.clone())).into_iter().flatten() {
        let other = (key.ref_schema.clone().filter(|s| !s.is_empty()).unwrap_or(schema.clone()), key.ref_table.clone());
        if !found.contains(&other) {
            found.push(other);
        }
    }
    let mut referring: Vec<_> = catalog.keys.keys().filter(|other| !found.contains(other)).cloned().collect();
    referring.sort();
    found.extend(referring);
    // Joined with itself it needs another name, which only the user can give.
    for (other_schema, other) in found.into_iter().filter(|other| *other != (schema.clone(), table.clone())) {
        let keys = |schema: &str, table: &str| {
            catalog.keys.get(&(schema.to_string(), table.to_string())).map_or(&[][..], Vec::as_slice)
        };
        let to = links(keys(&schema, &table), &schema, &other_schema, &other).into_iter();
        let to = to.map(|link| link.pairs.into_iter().map(|(a, b)| (b, a)).collect::<Vec<_>>());
        let from = links(keys(&other_schema, &other), &other_schema, &schema, &table).into_iter();
        for pairs in to.chain(from.map(|link| link.pairs)) {
            let on = condition(out, &out.written(&other), &source.written, &pairs);
            let written = if other_schema == catalog.home {
                out.linked.insert(other.clone());
                out.written(&other)
            } else {
                format!("{}.{}", out.written(&other_schema), out.written(&other))
            };
            let text = format!("{written} ON {on}");
            let about = format!(
                "{} with its condition. A foreign key of the database connects it with {}.",
                plain(&other),
                plain(&table)
            );
            // Whoever types a name may want nothing but the table.
            let rank = u8::from(!out.place.typed.is_empty());
            out.add(&other, text.clone(), text, "foreign key".into(), CompletionItemKind::REFERENCE, rank, about);
            if let Some(added) = out.found.last_mut() {
                added.order.2 = 0;
            }
        }
    }
}

/// How the rows of two tables belong together.
fn conditions(target: &Source, other: &Source, needs: &mut Needs, out: &mut Suggestions) {
    let (Some(a), Some(b)) = (needs.table_of(&target.path), needs.table_of(&other.path)) else { return };
    let (of_target, of_other) = (needs.columns_of(&target.path), needs.columns_of(&other.path));
    let to = links(&of_target.keys, &a.0, &b.0, &b.1).into_iter().map(|link| link.pairs);
    let from = links(&of_other.keys, &b.0, &a.0, &a.1).into_iter();
    let from = from.map(|link| link.pairs.into_iter().map(|(x, y)| (y, x)).collect::<Vec<_>>());
    let known: Vec<_> = to.chain(from).collect();
    let place_is_empty = out.place.typed.is_empty();
    let mut add = |pairs: &[(String, String)], detail: &str, rank: u8, about: String| {
        let text = condition(out, &target.written, &other.written, pairs);
        // It is found by the whole of it and by each of its columns.
        let parts = pairs.iter().flat_map(|(x, y)| [x.as_str(), y.as_str()]);
        let typed = &out.place.typed;
        let best = parts.chain([target.name(), other.name()]).filter(|part| fit(part, typed).is_some_and(|f| f < 2));
        let Some(name) = best.min_by_key(|part| fit(part, typed)).map(str::to_owned) else { return };
        out.add(&name, text.clone(), text, detail.into(), CompletionItemKind::REFERENCE, rank, about);
        // A condition is never what was typed already.
        if let Some(added) = out.found.last_mut() {
            added.complete = false;
        }
    };
    for pairs in &known {
        let about = format!("A foreign key of the database connects {} and {} this way.", plain(&a.1), plain(&b.1));
        add(pairs, "foreign key", 0, about);
    }
    if !known.is_empty() || a == b {
        return;
    }
    let mut guessed = Vec::new();
    for x in &of_target.list {
        for y in &of_other.list {
            let refers = |id: &str, column: &str, table: &str| {
                same(id, "id") && column.to_lowercase() == format!("{}_id", singular(table))
            };
            let fits = refers(&x.name, &y.name, &a.1)
                || refers(&y.name, &x.name, &b.1)
                || (same(&x.name, &y.name) && x.name.to_lowercase().ends_with("_id"));
            if fits && x.kind.eq_ignore_ascii_case(&y.kind) {
                guessed.push([(x.name.clone(), y.name.clone())]);
            }
        }
    }
    let rank = u8::from(!place_is_empty);
    for pairs in &guessed {
        let about = format!(
            "A guess: only the names fit. The database has no foreign key between {} and {}, so check whether these \
             columns mean the same.",
            plain(&a.1),
            plain(&b.1)
        );
        add(pairs, "guess by name", rank, about);
    }
}
