//! What needs what in a database. The catalog of the server comes first. Where that does not say what
//! a routine uses, its text is read, and what was found so is marked: a name can mean something else.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::sync::Arc;

use dbx_core::connection::AppState;
use dbx_core::models::connection::{ConnectionConfig, DatabaseType};
use tokio_util::sync::CancellationToken;

use super::catalog::{CatalogObject, Place, read_objects, read_source};
use super::{execute_sql, list_foreign_keys};
use crate::features::query::completion::mentions;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Node {
    pub schema: String,
    pub name: String,
    /// In capitals: `TABLE`, `VIEW`, `FUNCTION`, …
    pub kind: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Known {
    /// The server says so.
    Catalog,
    /// The text of the object names it.
    Text,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Edge {
    /// What needs the other.
    pub from: Node,
    pub to: Node,
    /// How: `foreign key orders_customer`, `reads`, …
    pub how: String,
    pub known: Known,
}

#[derive(Clone, Debug, Default)]
pub struct Graph {
    pub edges: Vec<Edge>,
    /// Everything that was looked at, also what needs nothing.
    pub nodes: Vec<Node>,
    pub problems: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// What the object needs.
    Uses,
    /// What needs the object, and may break without it.
    UsedBy,
}

/// An object that is reached from the first one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reached {
    pub node: Node,
    /// 1 for a direct one.
    pub level: usize,
    /// Through which object it is reached.
    pub through: Node,
    pub how: String,
    pub known: Known,
}

impl Graph {
    /// Everything that is reached from `start`, the direct ones first. Each once, by its shortest way.
    pub fn reach(&self, start: &Node, direction: Direction, indirect: bool) -> Vec<Reached> {
        let mut from: BTreeMap<&Node, Vec<(&Node, &Edge)>> = BTreeMap::new();
        for edge in &self.edges {
            let (near, far) = match direction {
                Direction::Uses => (&edge.from, &edge.to),
                Direction::UsedBy => (&edge.to, &edge.from),
            };
            from.entry(near).or_default().push((far, edge));
        }
        let (mut seen, mut out) = (HashSet::from([start]), Vec::<Reached>::new());
        let mut waiting = VecDeque::from([(start, 0)]);
        while let Some((node, level)) = waiting.pop_front() {
            if level > 0 && !indirect {
                break;
            }
            for (far, edge) in from.get(node).into_iter().flatten() {
                if !seen.insert(far) {
                    // A second reason for a direct one is worth knowing: two keys to the same table.
                    if let Some(known) = out.iter_mut().find(|r| r.node == **far && r.through == *node)
                        && !known.how.contains(&edge.how)
                    {
                        known.how = format!("{}, {}", known.how, edge.how);
                    }
                    continue;
                }
                out.push(Reached {
                    node: (*far).clone(),
                    level: level + 1,
                    through: node.clone(),
                    how: edge.how.clone(),
                    known: edge.known,
                });
                waiting.push_back((far, level + 1));
            }
        }
        out
    }
}

/// The word that this program uses for a kind, whatever the server calls it.
fn kind_of(said: &str) -> String {
    let said = said.trim().to_uppercase().replace(' ', "_");
    match said.as_str() {
        "R" | "P" | "BASE_TABLE" | "USER_TABLE" | "U" => "TABLE",
        "V" | "SYSTEM_VIEW" => "VIEW",
        "M" => "MATERIALIZED_VIEW",
        "S" | "SEQUENCE_OBJECT" => "SEQUENCE",
        "F" => "FOREIGN_TABLE",
        "PACKAGE_BODY" => "PACKAGE",
        "TYPE_BODY" => "TYPE",
        "SQL_STORED_PROCEDURE" => "PROCEDURE",
        "SQL_TRIGGER" => "TRIGGER",
        other if other.contains("FUNCTION") => "FUNCTION",
        other => return other.to_string(),
    }
    .into()
}

/// Statements with seven columns: schema, name and kind of the object that needs, the same of the one
/// it needs, and how. And statements with four: schema, name, kind and text of an object.
struct Questions {
    edges: Vec<(&'static str, String)>,
    texts: Vec<(&'static str, String)>,
    /// Whether every text has to be asked for by itself.
    each: bool,
}

fn text(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn questions(db_type: DatabaseType, place: &Place) -> Questions {
    use DatabaseType::*;
    let schema = text(&place.schema);
    let (mut edges, mut texts, mut each) = (Vec::new(), Vec::new(), false);
    match db_type {
        Postgres | Kingbase | Highgo | Vastbase | OpenGauss | Gaussdb | Uxdb => {
            let users = "NOT IN ('pg_catalog','information_schema','pg_toast')";
            let class = |alias: &str| format!("{alias}n.nspname::text, {alias}.relname::text, {alias}.relkind::text");
            let from = |alias: &str, id: &str| {
                format!(
                    "JOIN pg_class {alias} ON {alias}.oid = {id} JOIN pg_namespace {alias}n ON {alias}n.oid = {alias}.relnamespace"
                )
            };
            let (a, b) = (class("a"), class("b"));
            edges.push(("views", format!(
                "SELECT DISTINCT {a}, {b}, 'reads' FROM pg_depend d JOIN pg_rewrite w ON w.oid = d.objid {} {} WHERE d.classid = 'pg_rewrite'::regclass AND d.refclassid = 'pg_class'::regclass AND a.oid <> b.oid AND an.nspname {users}",
                from("a", "w.ev_class"), from("b", "d.refobjid"))));
            edges.push(("functions of views", format!(
                "SELECT DISTINCT {a}, pn.nspname::text, p.proname::text, 'FUNCTION', 'calls' FROM pg_depend d JOIN pg_rewrite w ON w.oid = d.objid {} JOIN pg_proc p ON p.oid = d.refobjid JOIN pg_namespace pn ON pn.oid = p.pronamespace WHERE d.classid = 'pg_rewrite'::regclass AND d.refclassid = 'pg_proc'::regclass AND an.nspname {users} AND pn.nspname {users}",
                from("a", "w.ev_class"))));
            edges.push((
                "foreign keys",
                format!(
                    "SELECT {a}, {b}, 'foreign key ' || c.conname FROM pg_constraint c {} {} WHERE c.contype = 'f'",
                    from("a", "c.conrelid"),
                    from("b", "c.confrelid")
                ),
            ));
            edges.push(("triggers", format!(
                "SELECT bn.nspname::text, t.tgname::text, 'TRIGGER', {b}, 'fires for' FROM pg_trigger t {} WHERE NOT t.tgisinternal UNION ALL SELECT bn.nspname::text, t.tgname::text, 'TRIGGER', pn.nspname::text, p.proname::text, 'FUNCTION', 'calls' FROM pg_trigger t {} JOIN pg_proc p ON p.oid = t.tgfoid JOIN pg_namespace pn ON pn.oid = p.pronamespace WHERE NOT t.tgisinternal",
                from("b", "t.tgrelid"), from("b", "t.tgrelid"))));
            edges.push(("sequences", format!(
                "SELECT DISTINCT {a}, {b}, 'default of a column' FROM pg_depend d JOIN pg_attrdef x ON x.oid = d.objid {} {} WHERE d.classid = 'pg_attrdef'::regclass AND d.refclassid = 'pg_class'::regclass AND b.relkind = 'S' UNION SELECT DISTINCT {a}, {b}, 'belongs to a column' FROM pg_depend d {} {} WHERE d.classid = 'pg_class'::regclass AND d.refclassid = 'pg_class'::regclass AND d.deptype IN ('a', 'i') AND a.relkind = 'S'",
                from("a", "x.adrelid"), from("b", "d.refobjid"), from("a", "d.objid"), from("b", "d.refobjid"))));
            edges.push((
                "parts of tables",
                format!(
                    "SELECT {a}, {b}, 'part of' FROM pg_inherits i {} {}",
                    from("a", "i.inhrelid"),
                    from("b", "i.inhparent")
                ),
            ));
            texts.push(("functions", format!(
                "SELECT n.nspname::text, p.proname::text, CASE WHEN p.prorettype = 0 THEN 'PROCEDURE' ELSE 'FUNCTION' END, p.prosrc FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace JOIN pg_language l ON l.oid = p.prolang WHERE l.lanname NOT IN ('c', 'internal') AND n.nspname {users}")));
        }
        Mysql | Goldendb => {
            let database = text(&place.database);
            edges.push(("foreign keys", format!(
                "SELECT DISTINCT TABLE_SCHEMA, TABLE_NAME, 'TABLE', REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, 'TABLE', CONCAT('foreign key ', CONSTRAINT_NAME) FROM information_schema.KEY_COLUMN_USAGE WHERE REFERENCED_TABLE_NAME IS NOT NULL AND {database} IN (TABLE_SCHEMA, REFERENCED_TABLE_SCHEMA)")));
            edges.push(("triggers", format!(
                "SELECT TRIGGER_SCHEMA, TRIGGER_NAME, 'TRIGGER', EVENT_OBJECT_SCHEMA, EVENT_OBJECT_TABLE, 'TABLE', 'fires for' FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = {database}")));
            texts.push(("views", format!("SELECT TABLE_SCHEMA, TABLE_NAME, 'VIEW', VIEW_DEFINITION FROM information_schema.VIEWS WHERE TABLE_SCHEMA = {database}")));
            texts.push(("routines", format!("SELECT ROUTINE_SCHEMA, ROUTINE_NAME, ROUTINE_TYPE, ROUTINE_DEFINITION FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = {database}")));
            texts.push(("triggers", format!("SELECT TRIGGER_SCHEMA, TRIGGER_NAME, 'TRIGGER', ACTION_STATEMENT FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = {database}")));
            texts.push(("events", format!("SELECT EVENT_SCHEMA, EVENT_NAME, 'EVENT', EVENT_DEFINITION FROM information_schema.EVENTS WHERE EVENT_SCHEMA = {database}")));
        }
        SqlServer => {
            edges.push(("dependencies", "SELECT DISTINCT OBJECT_SCHEMA_NAME(d.referencing_id), OBJECT_NAME(d.referencing_id), o.type_desc, COALESCE(OBJECT_SCHEMA_NAME(d.referenced_id), d.referenced_schema_name, 'dbo'), d.referenced_entity_name, COALESCE(r.type_desc, 'OBJECT'), 'uses' FROM sys.sql_expression_dependencies d JOIN sys.objects o ON o.object_id = d.referencing_id LEFT JOIN sys.objects r ON r.object_id = d.referenced_id WHERE d.referenced_entity_name IS NOT NULL AND (d.referenced_id IS NULL OR d.referenced_id <> d.referencing_id)".into()));
            edges.push(("foreign keys", "SELECT OBJECT_SCHEMA_NAME(f.parent_object_id), OBJECT_NAME(f.parent_object_id), 'TABLE', OBJECT_SCHEMA_NAME(f.referenced_object_id), OBJECT_NAME(f.referenced_object_id), 'TABLE', 'foreign key ' + f.name FROM sys.foreign_keys f".into()));
            edges.push(("triggers", "SELECT OBJECT_SCHEMA_NAME(t.object_id), t.name, 'TRIGGER', OBJECT_SCHEMA_NAME(t.parent_id), OBJECT_NAME(t.parent_id), p.type_desc, 'fires for' FROM sys.triggers t JOIN sys.objects p ON p.object_id = t.parent_id".into()));
            edges.push(("synonyms", "SELECT SCHEMA_NAME(s.schema_id), s.name, 'SYNONYM', COALESCE(PARSENAME(s.base_object_name, 2), 'dbo'), PARSENAME(s.base_object_name, 1), 'OBJECT', 'stands for' FROM sys.synonyms s".into()));
        }
        Oracle | OceanbaseOracle | Tibero | Dameng => {
            let ours = |a: &str, b: &str| format!("({a} = {schema} OR {b} = {schema})");
            edges.push(("dependencies", format!(
                "SELECT DISTINCT OWNER, NAME, TYPE, REFERENCED_OWNER, REFERENCED_NAME, REFERENCED_TYPE, 'uses' FROM ALL_DEPENDENCIES WHERE {} AND REFERENCED_OWNER NOT IN ('SYS', 'PUBLIC', 'SYSCAT') AND NOT (OWNER = REFERENCED_OWNER AND NAME = REFERENCED_NAME)",
                ours("OWNER", "REFERENCED_OWNER"))));
            edges.push(("foreign keys", format!(
                "SELECT c.OWNER, c.TABLE_NAME, 'TABLE', r.OWNER, r.TABLE_NAME, 'TABLE', 'foreign key ' || c.CONSTRAINT_NAME FROM ALL_CONSTRAINTS c JOIN ALL_CONSTRAINTS r ON r.OWNER = c.R_OWNER AND r.CONSTRAINT_NAME = c.R_CONSTRAINT_NAME WHERE c.CONSTRAINT_TYPE = 'R' AND {}",
                ours("c.OWNER", "r.OWNER"))));
            edges.push(("triggers", format!(
                "SELECT OWNER, TRIGGER_NAME, 'TRIGGER', TABLE_OWNER, TABLE_NAME, 'TABLE', 'fires for' FROM ALL_TRIGGERS WHERE TABLE_NAME IS NOT NULL AND {}",
                ours("OWNER", "TABLE_OWNER"))));
            edges.push((
                "synonyms",
                format!(
                    "SELECT OWNER, SYNONYM_NAME, 'SYNONYM', {}, {}, 'OBJECT', 'stands for' FROM ALL_SYNONYMS WHERE {}",
                    if db_type == Tibero { "ORG_OBJECT_OWNER" } else { "TABLE_OWNER" },
                    if db_type == Tibero { "ORG_OBJECT_NAME" } else { "TABLE_NAME" },
                    ours("OWNER", if db_type == Tibero { "ORG_OBJECT_OWNER" } else { "TABLE_OWNER" })
                ),
            ));
        }
        Sqlite => {
            edges.push(("foreign keys", "SELECT DISTINCT 'main', m.name, 'TABLE', 'main', f.\"table\", 'TABLE', 'foreign key' FROM sqlite_schema m JOIN pragma_foreign_key_list(m.name) f WHERE m.type = 'table'".into()));
            edges.push(("triggers", "SELECT 'main', name, 'TRIGGER', 'main', tbl_name, 'TABLE', 'fires for' FROM sqlite_schema WHERE type = 'trigger'".into()));
            texts.push(("views and triggers", "SELECT 'main', name, upper(type), sql FROM sqlite_schema WHERE type IN ('view', 'trigger') AND sql IS NOT NULL".into()));
        }
        _ => each = true,
    }
    Questions { edges, texts, each }
}

/// Texts that are asked for one by one, at most.
const MOST_TEXTS: usize = 500;

/// Reads what needs what. `progress` gets what is being read.
pub async fn read_graph(
    state: &Arc<AppState>,
    config: &ConnectionConfig,
    place: &Place,
    progress: impl Fn(String),
    cancel: &CancellationToken,
) -> Result<Graph, String> {
    let mut graph = Graph::default();
    let Questions { edges, texts, each } = questions(config.db_type, place);
    let ask = |sql: String| {
        let schema = Some(place.schema.clone()).filter(|schema| !schema.is_empty());
        execute_sql(state.clone(), config.id.clone(), place.database.clone(), schema, sql, None, cancel.clone())
    };
    let cell = |row: &[serde_json::Value], ix: usize| match row.get(ix) {
        Some(serde_json::Value::String(text)) => text.trim_end().to_string(),
        _ => String::new(),
    };
    let node = |row: &[serde_json::Value], at: usize| Node {
        schema: cell(row, at),
        name: cell(row, at + 1),
        kind: kind_of(&cell(row, at + 2)),
    };
    let default_schema = match config.db_type {
        DatabaseType::Sqlite => "main".to_string(),
        DatabaseType::Mysql | DatabaseType::Goldendb => place.database.clone(),
        _ => place.schema.clone(),
    };
    progress("The objects".into());
    let objects = read_objects(state, &config.id, place).await?;
    let nodes = objects.iter().map(|object| Node {
        schema: default_schema.clone(),
        name: object.name.clone(),
        kind: kind_of(&object.kind),
    });
    let mut nodes: BTreeSet<Node> = nodes.collect();
    let mut found: BTreeSet<Edge> = BTreeSet::new();
    for (what, sql) in edges {
        if cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        progress(format!("The {what}"));
        match ask(sql).await {
            Ok(result) => {
                if result.truncated || result.has_more {
                    graph.problems.push(format!("Not all of the {what} were read."));
                }
                found.extend(result.rows.iter().map(|row| Edge {
                    from: node(row, 0),
                    to: node(row, 3),
                    how: cell(row, 6),
                    known: Known::Catalog,
                }));
            }
            Err(problem) => graph.problems.push(format!("The {what} could not be read: {problem}")),
        }
    }
    // One question can know the kind of an object that another does not.
    let known: BTreeMap<(String, String), String> = nodes
        .iter()
        .chain(found.iter().flat_map(|edge| [&edge.from, &edge.to]))
        .filter(|node| node.kind != "OBJECT")
        .map(|node| ((node.schema.clone(), node.name.clone()), node.kind.clone()))
        .collect();
    let named = |mut node: Node| {
        if node.kind == "OBJECT"
            && let Some(kind) = known.get(&(node.schema.clone(), node.name.clone()))
        {
            node.kind = kind.clone();
        }
        node
    };
    let mut found: BTreeSet<Edge> =
        found.into_iter().map(|edge| Edge { from: named(edge.from), to: named(edge.to), ..edge }).collect();
    nodes.extend(found.iter().flat_map(|edge| [edge.from.clone(), edge.to.clone()]));

    let mut sources: Vec<(Node, String)> = Vec::new();
    for (what, sql) in texts {
        progress(format!("The text of the {what}"));
        match ask(sql).await {
            Ok(result) => sources.extend(result.rows.iter().map(|row| (node(row, 0), cell(row, 3)))),
            Err(problem) => graph.problems.push(format!("The text of the {what} could not be read: {problem}")),
        }
    }
    if each {
        let with_text: Vec<&CatalogObject> = objects.iter().filter(|object| object.source_kind().is_some()).collect();
        if with_text.len() > MOST_TEXTS {
            graph.problems.push(format!("Only the text of {MOST_TEXTS} of {} objects was read.", with_text.len()));
        }
        for object in with_text.into_iter().take(MOST_TEXTS) {
            if cancel.is_cancelled() {
                return Err("Cancelled".into());
            }
            progress(format!("The text of {}", object.name));
            match read_source(state, &config.id, place, object).await {
                Ok(source) => {
                    let (schema, name) = (default_schema.clone(), object.name.clone());
                    sources.push((Node { schema, name, kind: kind_of(&object.kind) }, source));
                }
                Err(problem) => graph.problems.push(format!("{}: {problem}", object.name)),
            }
        }
        for table in objects.iter().filter(|object| object.is_table()) {
            let args = (place.database.clone(), place.schema.clone());
            let keys = list_foreign_keys(state.clone(), config.id.clone(), args.0, args.1, table.name.clone()).await;
            // Not every engine has them.
            for key in keys.unwrap_or_default() {
                let node =
                    |name: &str| Node { schema: default_schema.clone(), name: name.into(), kind: "TABLE".into() };
                found.insert(Edge {
                    from: node(&table.name),
                    to: node(&key.ref_table),
                    how: format!("foreign key {}", key.name),
                    known: Known::Catalog,
                });
            }
        }
    }
    let by_name: BTreeMap<(String, String), Vec<&Node>> = nodes.iter().fold(BTreeMap::new(), |mut map, node| {
        map.entry((node.schema.to_lowercase(), node.name.to_lowercase())).or_insert_with(Vec::new).push(node);
        map
    });
    for (from, source) in &sources {
        for mention in mentions(source, config.db_type) {
            let schema = mention.schema.as_ref().unwrap_or(&from.schema).to_lowercase();
            let Some(candidates) = by_name.get(&(schema, mention.name.to_lowercase())) else { continue };
            let routine = |node: &&&Node| matches!(node.kind.as_str(), "FUNCTION" | "PROCEDURE" | "PACKAGE");
            let to = candidates.iter().find(|node| routine(node) == mention.called);
            let Some(to) = to.filter(|to| ***to != *from) else { continue };
            if found.iter().any(|edge| edge.from == *from && edge.to == **to) {
                continue;
            }
            found.insert(Edge { from: from.clone(), to: (**to).clone(), how: "names it".into(), known: Known::Text });
        }
    }
    graph.edges = found.into_iter().collect();
    graph.nodes = nodes.into_iter().collect();
    Ok(graph)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str) -> Node {
        Node { schema: "shop".into(), name: name.into(), kind: "TABLE".into() }
    }

    fn edge(from: &str, to: &str, how: &str) -> Edge {
        Edge { from: node(from), to: node(to), how: how.into(), known: Known::Catalog }
    }

    #[test]
    fn follows_the_way_in_both_directions_and_ends_in_circles() {
        let edges = vec![
            edge("items", "orders", "foreign key a"),
            edge("items", "orders", "foreign key b"),
            edge("orders", "customers", "foreign key c"),
            edge("customers", "orders", "last order"),
            edge("report", "items", "reads"),
        ];
        let graph = Graph { edges, ..Graph::default() };
        let names = |start: &str, direction, indirect| {
            let reached = graph.reach(&node(start), direction, indirect);
            reached.into_iter().map(|r| format!("{} {}", r.level, r.node.name)).collect::<Vec<_>>()
        };
        assert_eq!(names("items", Direction::Uses, false), ["1 orders"]);
        assert_eq!(names("items", Direction::Uses, true), ["1 orders", "2 customers"]);
        assert_eq!(names("orders", Direction::UsedBy, true), ["1 items", "1 customers", "2 report"]);
        assert_eq!(graph.reach(&node("items"), Direction::Uses, false)[0].how, "foreign key a, foreign key b");
    }

    #[test]
    fn kinds_have_one_name() {
        for (said, kind) in
            [("r", "TABLE"), ("PACKAGE BODY", "PACKAGE"), ("SQL_SCALAR_FUNCTION", "FUNCTION"), ("VIEW", "VIEW")]
        {
            assert_eq!(kind_of(said), kind);
        }
    }
}
