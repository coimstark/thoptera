//! What the visual query builder holds, and the SELECT it stands for.

use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut};

use dbx_core::db::{ColumnInfo, ForeignKeyInfo};
use dbx_sql::data_grid_sql::{qualified_table_name, quote_ident};
use dbx_types::models::connection::DatabaseType;

use crate::features::data_grid::{filter_condition, grid_column};

/// `COUNT DISTINCT` counts different values; the others are the functions of that name.
pub const AGGREGATES: [&str; 6] = ["COUNT", "COUNT DISTINCT", "SUM", "AVG", "MIN", "MAX"];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ColumnRef {
    pub table: u32,
    pub column: String,
}

#[derive(Clone, Debug)]
pub struct BuilderTable {
    pub id: u32,
    /// Empty where the engine has none, or where the one of the connection is meant.
    pub schema: String,
    pub name: String,
    /// The subquery this stands for, instead of a table of the database.
    pub subquery: Option<u32>,
    pub foreign_keys: Vec<ForeignKeyInfo>,
    /// The name of this copy, when the table is used more than once.
    pub alias: Option<String>,
    pub columns: Vec<ColumnInfo>,
    pub x: f32,
    pub y: f32,
}

impl BuilderTable {
    pub fn label(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinKind {
    Inner,
    Left,
    Right,
}

impl JoinKind {
    pub const ALL: [Self; 3] = [Self::Inner, Self::Left, Self::Right];

    pub fn sql(self) -> &'static str {
        match self {
            Self::Inner => "INNER JOIN",
            Self::Left => "LEFT JOIN",
            Self::Right => "RIGHT JOIN",
        }
    }

    /// The same join with its two tables exchanged.
    fn flipped(self) -> Self {
        match self {
            Self::Inner => Self::Inner,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// `from KIND JOIN to`: a left join keeps every row of `from`.
#[derive(Clone, Debug)]
pub struct Join {
    pub from: ColumnRef,
    pub to: ColumnRef,
    pub kind: JoinKind,
}

/// A line of the criteria: a column that is shown, sorted by or compared.
#[derive(Clone, Debug)]
pub struct Field {
    pub id: u32,
    pub column: ColumnRef,
    pub output: bool,
    pub alias: String,
    pub aggregate: Option<&'static str>,
    /// `Some(true)` sorts downwards.
    pub descending: Option<bool>,
    /// One of the operators of the data grid's filter.
    pub operator: Option<&'static str>,
    pub value: String,
    /// The subquery to compare with, instead of `value`.
    pub subquery: Option<u32>,
}

/// The operators that a subquery can stand behind.
const SUBQUERY_OPERATORS: [&str; 8] = ["=", "!=", ">", ">=", "<", "<=", "IN", "NOT IN"];

pub fn needs_value(operator: &str) -> bool {
    !matches!(operator, "IS NULL" | "IS NOT NULL")
}

/// One SELECT.
#[derive(Clone, Debug)]
pub struct QueryModel {
    pub db_type: DatabaseType,
    /// The schema that new tables are taken from. Each table keeps its own.
    pub schema: String,
    pub tables: Vec<BuilderTable>,
    pub joins: Vec<Join>,
    pub fields: Vec<Field>,
    pub distinct: bool,
    /// Rows need to meet one of the conditions instead of all.
    pub match_any: bool,
    next_id: u32,
}

impl QueryModel {
    pub fn new(db_type: DatabaseType, schema: String) -> Self {
        Self {
            db_type,
            schema,
            tables: Vec::new(),
            joins: Vec::new(),
            fields: Vec::new(),
            distinct: false,
            match_any: false,
            next_id: 0,
        }
    }

    fn new_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    pub fn table(&self, id: u32) -> Option<&BuilderTable> {
        self.tables.iter().find(|table| table.id == id)
    }

    /// Adds a table of the current schema and joins it to those already there along one foreign key each.
    pub fn add_table(
        &mut self,
        name: &str,
        columns: Vec<ColumnInfo>,
        foreign_keys: &HashMap<String, Vec<ForeignKeyInfo>>,
    ) -> u32 {
        let foreign_keys = foreign_keys.get(name).cloned().unwrap_or_default();
        self.place(self.schema.clone(), name, None, columns, foreign_keys)
    }

    fn place(
        &mut self,
        schema: String,
        name: &str,
        subquery: Option<u32>,
        columns: Vec<ColumnInfo>,
        foreign_keys: Vec<ForeignKeyInfo>,
    ) -> u32 {
        let id = self.new_id();
        let taken: HashSet<String> = self.tables.iter().map(|table| table.label().to_lowercase()).collect();
        let mut alias = taken.contains(&name.to_lowercase()).then(|| {
            (2..)
                .map(|n| format!("{name}_{n}"))
                .find(|alias| !taken.contains(&alias.to_lowercase()))
                .unwrap_or_default()
        });
        if subquery.is_some() {
            // It has no name without one.
            alias.get_or_insert_with(|| name.to_string());
        }
        let place = self.tables.len();
        let table = BuilderTable {
            id,
            schema,
            name: name.to_string(),
            subquery,
            foreign_keys,
            alias,
            columns,
            x: 20.0 + (place % 4) as f32 * 240.0,
            y: 20.0 + (place / 4) as f32 * 220.0,
        };
        for other in &self.tables {
            let mut along = key_joins(&table, other);
            if along.is_empty() {
                along = key_joins(other, &table);
            }
            self.joins.extend(along);
        }
        self.tables.push(table);
        id
    }

    pub fn remove_table(&mut self, id: u32) {
        self.tables.retain(|table| table.id != id);
        self.joins.retain(|join| join.from.table != id && join.to.table != id);
        self.fields.retain(|field| field.column.table != id);
    }

    /// Joins two columns of different tables, unless they are joined already.
    pub fn add_join(&mut self, from: ColumnRef, to: ColumnRef) {
        let known = |join: &Join| (join.from == from && join.to == to) || (join.from == to && join.to == from);
        if from.table != to.table && !self.joins.iter().any(known) {
            self.joins.push(Join { from, to, kind: JoinKind::Inner });
        }
    }

    /// Two tables are joined in one way, over however many columns.
    pub fn set_join_kind(&mut self, ix: usize, kind: JoinKind) {
        let Some((from, to)) = self.joins.get(ix).map(|join| (join.from.table, join.to.table)) else { return };
        for join in &mut self.joins {
            if (join.from.table, join.to.table) == (from, to) {
                join.kind = kind;
            } else if (join.from.table, join.to.table) == (to, from) {
                join.kind = kind.flipped();
            }
        }
    }

    pub fn add_field(&mut self, column: ColumnRef, output: bool) -> u32 {
        let id = self.new_id();
        let field = Field {
            id,
            column,
            output,
            alias: String::new(),
            aggregate: None,
            descending: None,
            operator: None,
            value: String::new(),
            subquery: None,
        };
        self.fields.push(field);
        id
    }

    /// Shows a column or stops showing it. A line that also compares, sorts or counts stays.
    pub fn set_shown(&mut self, column: ColumnRef, shown: bool) {
        if !shown {
            self.fields.retain(|field| {
                let plain = field.operator.is_none() && field.descending.is_none() && field.aggregate.is_none();
                field.column != column || !(field.output && plain)
            });
            self.fields.iter_mut().filter(|field| field.column == column).for_each(|field| field.output = false);
        } else if let Some(field) = self.fields.iter_mut().find(|field| field.column == column) {
            field.output = true;
        } else {
            self.add_field(column, true);
        }
    }

    pub fn move_up(&mut self, id: u32) {
        if let Some(ix) = self.fields.iter().position(|field| field.id == id).filter(|ix| *ix > 0) {
            self.fields.swap(ix, ix - 1);
        }
    }

    pub fn shows(&self, column: &ColumnRef) -> bool {
        self.fields.iter().any(|field| field.output && field.column == *column)
    }

    fn column_sql(&self, column: &ColumnRef) -> String {
        let table = self.table(column.table).map(BuilderTable::label).unwrap_or_default();
        format!("{}.{}", quote_ident(Some(self.db_type), table), quote_ident(Some(self.db_type), &column.column))
    }

    fn field_sql(&self, field: &Field) -> String {
        let column = self.column_sql(&field.column);
        match field.aggregate {
            None => column,
            Some("COUNT DISTINCT") => format!("COUNT(DISTINCT {column})"),
            Some(function) => format!("{function}({column})"),
        }
    }

    fn condition_sql(&self, field: &Field, whole: Option<&BuiltQuery>) -> Option<Result<String, String>> {
        let operator = field.operator?;
        let name = &field.column.column;
        if let Some(id) = field.subquery.filter(|_| needs_value(operator)) {
            if !SUBQUERY_OPERATORS.contains(&operator) {
                return Some(Err(format!("Compare {name} with a subquery by =, <, >, IN or NOT IN.")));
            }
            let operator = if operator == "!=" { "<>" } else { operator };
            let subquery = whole.ok_or_else(|| SUBQUERY_GONE.to_string()).and_then(|whole| whole.one_column_sql(id));
            return Some(subquery.map(|sql| format!("{} {operator} (\n{sql}\n)", self.field_sql(field))));
        }
        let missing = || format!("Enter a value to compare {name} with.");
        if needs_value(operator) && field.value.trim().is_empty() {
            return Some(Err(missing()));
        }
        let info = self.table(field.column.table)?.columns.iter().find(|column| column.name == *name);
        let mut info = info.map(grid_column);
        // A count is a number, whatever is counted.
        if let Some(info) = info.as_mut()
            && field.aggregate.is_some_and(|function| function.starts_with("COUNT"))
        {
            info.data_type = "bigint".into();
        }
        let (plain, excluded) = if operator == "NOT IN" { ("IN", true) } else { (operator, false) };
        let condition = filter_condition(self.db_type, name, info.as_ref(), plain, &field.value);
        // The engine writes the bare column, always before any value.
        let bare = quote_ident(Some(self.db_type), name);
        let condition = condition.map(|sql| sql.replacen(&bare, &self.field_sql(field), 1));
        Some(condition.map(|sql| if excluded { format!("NOT ({sql})") } else { sql }).ok_or_else(missing))
    }

    fn tables_sql(&self, whole: Option<&BuiltQuery>) -> Result<String, String> {
        let table_sql = |table: &BuilderTable| {
            let name = match table.subquery {
                Some(id) => format!("(\n{}\n)", whole.ok_or(SUBQUERY_GONE)?.table_sql(id, table, self)?),
                None => qualified_table_name(Some(self.db_type), Some(table.schema.as_str()), &table.name),
            };
            Ok::<_, String>(match &table.alias {
                // Without AS, which Oracle and Tibero refuse here.
                Some(alias) => format!("{name} {}", quote_ident(Some(self.db_type), alias)),
                None => name,
            })
        };
        let mut waiting: Vec<&BuilderTable> = self.tables.iter().collect();
        if waiting.is_empty() {
            return Err("Choose a table to start.".into());
        }
        let first = waiting.remove(0);
        let mut placed = HashSet::from([first.id]);
        let mut sql = format!("FROM {}", table_sql(first)?);
        while !waiting.is_empty() {
            // The joins between a table and those before it, seen from those.
            let joins_of = |table: &BuilderTable| -> Vec<(JoinKind, &Join)> {
                let seen = |join: &Join| {
                    if join.to.table == table.id && placed.contains(&join.from.table) {
                        Some(join.kind)
                    } else if join.from.table == table.id && placed.contains(&join.to.table) {
                        Some(join.kind.flipped())
                    } else {
                        None
                    }
                };
                self.joins.iter().filter_map(|join| Some((seen(join)?, join))).collect()
            };
            let next = waiting.iter().position(|table| !joins_of(table).is_empty()).unwrap_or(0);
            let table = waiting[next];
            let joins = joins_of(table);
            match joins.first() {
                None => sql.push_str(&format!("\nCROSS JOIN {}", table_sql(table)?)),
                Some((kind, _)) if joins.iter().any(|(other, _)| other != kind) => {
                    return Err(format!("{} has joins of different types. Give them the same type.", table.label()));
                }
                Some((kind, _)) => {
                    let on = |(_, join): &(JoinKind, &Join)| {
                        format!("{} = {}", self.column_sql(&join.from), self.column_sql(&join.to))
                    };
                    let on = joins.iter().map(on).collect::<Vec<_>>().join(" AND ");
                    sql.push_str(&format!("\n{} {} ON {on}", kind.sql(), table_sql(table)?));
                }
            }
            placed.insert(table.id);
            waiting.remove(next);
        }
        Ok(sql)
    }

    /// The statement, or what is still missing.
    pub fn sql(&self) -> Result<String, String> {
        Ok(format!("{}{};", self.select_sql(None)?, self.order_sql()))
    }

    fn shown(&self) -> Vec<&Field> {
        self.fields.iter().filter(|field| field.output).collect()
    }

    fn sorted(&self) -> impl Iterator<Item = &Field> {
        self.fields.iter().filter(|field| field.descending.is_some())
    }

    fn order_sql(&self) -> String {
        let order: Vec<String> =
            self.sorted().map(|field| format!("{} {}", self.field_sql(field), direction(field))).collect();
        if order.is_empty() { String::new() } else { format!("\nORDER BY {}", order.join(", ")) }
    }

    /// Everything up to the order. `whole` holds the subqueries this refers to.
    fn select_sql(&self, whole: Option<&BuiltQuery>) -> Result<String, String> {
        let from = self.tables_sql(whole)?;
        let shown = self.shown();
        let used = |field: &&Field| field.output || field.operator.is_some() || field.descending.is_some();
        let groups = self.fields.iter().filter(used).any(|field| field.aggregate.is_some());
        if groups && shown.is_empty() {
            return Err("Choose at least one column to show.".into());
        }

        let select = |field: &&Field| match field.alias.trim() {
            "" => self.field_sql(field),
            alias => format!("{} AS {}", self.field_sql(field), quote_ident(Some(self.db_type), alias)),
        };
        let mut columns: Vec<String> = shown.iter().map(select).collect();
        if columns.is_empty() {
            columns.push("*".into());
        }
        let mut sql =
            format!("SELECT{}\n  {}\n{from}", if self.distinct { " DISTINCT" } else { "" }, columns.join(",\n  "));

        let connective = if self.match_any { "\n  OR " } else { "\n  AND " };
        let conditions = |aggregated: bool| {
            let of_kind = self.fields.iter().filter(|field| field.aggregate.is_some() == aggregated);
            of_kind.filter_map(|field| self.condition_sql(field, whole)).collect::<Result<Vec<_>, _>>()
        };
        let (rows, grouped) = (conditions(false)?, conditions(true)?);
        if self.match_any && !rows.is_empty() && !grouped.is_empty() {
            return Err("Conditions on a function and on a column cannot be alternatives. Match all of them.".into());
        }
        if !rows.is_empty() {
            sql.push_str(&format!("\nWHERE {}", rows.join(connective)));
        }
        if groups {
            let mut by: Vec<String> = Vec::new();
            for field in &self.fields {
                let column = self.column_sql(&field.column);
                let counts = field.aggregate.is_none() && (field.output || field.descending.is_some());
                if counts && !by.contains(&column) {
                    by.push(column);
                }
            }
            if !by.is_empty() {
                sql.push_str(&format!("\nGROUP BY {}", by.join(", ")));
            }
        }
        if !grouped.is_empty() {
            sql.push_str(&format!("\nHAVING {}", grouped.join(connective)));
        }
        Ok(sql)
    }
}

const SUBQUERY_GONE: &str = "A subquery that is used here no longer exists.";

fn direction(field: &Field) -> &'static str {
    if field.descending == Some(true) { "DESC" } else { "ASC" }
}

/// The joins of the first foreign key from `child` to `parent`, one for each of its columns. A second key
/// between the same tables would ask for rows that satisfy both.
fn key_joins(child: &BuilderTable, parent: &BuilderTable) -> Vec<Join> {
    if parent.subquery.is_some() {
        return Vec::new();
    }
    let here = |key: &&ForeignKeyInfo| {
        let schema = key.ref_schema.as_deref().filter(|schema| !schema.is_empty()).unwrap_or(&child.schema);
        key.ref_table == parent.name
            && (schema.is_empty() || parent.schema.is_empty() || schema.eq_ignore_ascii_case(&parent.schema))
    };
    let keys: Vec<_> = child.foreign_keys.iter().filter(here).collect();
    let Some(first) = keys.first() else { return Vec::new() };
    // Some engines leave keys unnamed; only a name says that columns belong together.
    let same = |key: &&&ForeignKeyInfo| std::ptr::eq(**key, *first) || (!key.name.is_empty() && key.name == first.name);
    keys.iter()
        .filter(same)
        .map(|key| Join {
            from: ColumnRef { table: child.id, column: key.column.clone() },
            to: ColumnRef { table: parent.id, column: key.ref_column.clone() },
            kind: JoinKind::Inner,
        })
        .collect()
}

/// One SELECT of the whole, and what it is there for.
#[derive(Clone, Debug)]
pub struct Part {
    pub id: u32,
    /// The query whose rows this one adds to. `None` for the main query and for subqueries.
    pub added_to: Option<u32>,
    /// `UNION ALL` instead of `UNION`.
    pub all: bool,
    pub model: QueryModel,
}

/// The main query, its subqueries and what is added to each by a union. Everything of a [`QueryModel`]
/// is that of the SELECT on the canvas.
#[derive(Clone, Debug)]
pub struct BuiltQuery {
    /// The main query is always the first.
    parts: Vec<Part>,
    active: usize,
    last_id: u32,
}

impl Deref for BuiltQuery {
    type Target = QueryModel;

    fn deref(&self) -> &QueryModel {
        &self.parts[self.active].model
    }
}

impl DerefMut for BuiltQuery {
    fn deref_mut(&mut self) -> &mut QueryModel {
        &mut self.parts[self.active].model
    }
}

impl BuiltQuery {
    pub fn new(db_type: DatabaseType, schema: String) -> Self {
        let model = QueryModel::new(db_type, schema);
        Self { parts: vec![Part { id: 0, added_to: None, all: false, model }], active: 0, last_id: 0 }
    }

    pub fn parts(&self) -> &[Part] {
        &self.parts
    }

    /// The SELECT on the canvas.
    pub fn active(&self) -> &Part {
        &self.parts[self.active]
    }

    /// The query that the SELECT on the canvas belongs to.
    pub fn active_query(&self) -> u32 {
        let part = self.active();
        part.added_to.unwrap_or(part.id)
    }

    pub fn select(&mut self, id: u32) {
        let schema = self.schema.clone();
        if let Some(ix) = self.parts.iter().position(|part| part.id == id) {
            self.active = ix;
            // The list of tables stays the same.
            self.schema = schema;
        }
    }

    pub fn queries(&self) -> impl Iterator<Item = &Part> {
        self.parts.iter().filter(|part| part.added_to.is_none())
    }

    /// A query and what its unions add to it, in order.
    pub fn selects(&self, query: u32) -> Vec<&Part> {
        self.parts.iter().filter(|part| part.id == query || part.added_to == Some(query)).collect()
    }

    pub fn query_name(id: u32) -> String {
        if id == 0 { "Main Query".into() } else { format!("Subquery {id}") }
    }

    fn add_part(&mut self, added_to: Option<u32>) -> u32 {
        self.last_id += 1;
        let id = self.last_id;
        let mut model = QueryModel::new(self.db_type, self.schema.clone());
        // Tables and lines have different numbers in every SELECT.
        model.next_id = id << 16;
        self.parts.push(Part { id, added_to, all: false, model });
        self.active = self.parts.len() - 1;
        id
    }

    /// Starts a subquery, which other queries can then use.
    pub fn add_subquery(&mut self) -> u32 {
        self.add_part(None)
    }

    /// Starts a SELECT whose rows are added to those of the query on the canvas.
    pub fn add_union(&mut self) -> u32 {
        self.add_part(Some(self.active_query()))
    }

    pub fn set_all(&mut self, id: u32, all: bool) {
        self.parts.iter_mut().filter(|part| part.id == id).for_each(|part| part.all = all);
    }

    /// The subqueries that a query refers to itself.
    fn used_by(&self, query: u32) -> HashSet<u32> {
        let selects = self.selects(query);
        let tables = selects.iter().flat_map(|part| part.model.tables.iter().filter_map(|table| table.subquery));
        let values = selects.iter().flat_map(|part| part.model.fields.iter().filter_map(|field| field.subquery));
        tables.chain(values).collect()
    }

    fn leads_to(&self, from: u32, to: u32) -> bool {
        from == to || self.used_by(from).into_iter().any(|next| self.leads_to(next, to))
    }

    /// The subqueries that the query on the canvas can use without containing itself.
    pub fn usable(&self) -> Vec<u32> {
        let here = self.active_query();
        self.queries().map(|part| part.id).filter(|id| *id != 0 && !self.leads_to(*id, here)).collect()
    }

    /// Whether the SELECT can go: the main query stays, and so does a subquery that is used.
    pub fn can_remove(&self, id: u32) -> bool {
        id != 0 && !self.queries().any(|part| part.id != id && self.used_by(part.id).contains(&id))
    }

    /// Removes a SELECT, and with a subquery what was added to it.
    pub fn remove(&mut self, id: u32) {
        if !self.can_remove(id) {
            return;
        }
        let back = self.parts.iter().find(|part| part.id == id).and_then(|part| part.added_to).unwrap_or(0);
        self.select(back);
        self.parts.retain(|part| part.id != id && part.added_to != Some(id));
        self.active = self.parts.iter().position(|part| part.id == back).unwrap_or(0);
    }

    /// Puts a subquery beside the tables of the SELECT on the canvas.
    pub fn add_subquery_table(&mut self, id: u32) -> Option<u32> {
        if !self.usable().contains(&id) {
            return None;
        }
        let columns = self.columns(id).unwrap_or_default();
        Some(self.place(String::new(), &format!("subquery_{id}"), Some(id), columns, Vec::new()))
    }

    /// What a subquery offers to the query that uses it as a table.
    fn columns(&self, id: u32) -> Result<Vec<ColumnInfo>, String> {
        let name = Self::query_name(id);
        let part = self.parts.iter().find(|part| part.id == id).ok_or(SUBQUERY_GONE)?;
        let model = &part.model;
        let mut columns: Vec<ColumnInfo> = Vec::new();
        for field in model.shown() {
            let table = model.table(field.column.table);
            let known = table.and_then(|table| table.columns.iter().find(|known| known.name == field.column.column));
            let mut column = known.cloned().unwrap_or_default();
            column.is_primary_key = false;
            column.name = match (field.alias.trim(), field.aggregate) {
                ("", Some(function)) => {
                    return Err(format!("{name}: give {function} of {} an alias.", field.column.column));
                }
                ("", None) => field.column.column.clone(),
                (alias, _) => alias.to_string(),
            };
            match field.aggregate {
                Some(function) if function.starts_with("COUNT") => column.data_type = "bigint".into(),
                Some("SUM" | "AVG") => column.data_type = "numeric".into(),
                _ => {}
            }
            columns.push(column);
        }
        if columns.is_empty() {
            let all = model.tables.iter().flat_map(|table| table.columns.iter().cloned());
            columns = all.map(|column| ColumnInfo { is_primary_key: false, ..column }).collect();
        }
        let mut seen = HashSet::new();
        match columns.iter().find(|column| !seen.insert(column.name.to_lowercase())) {
            Some(twice) => Err(format!("{name} has two columns named {}. Give one of them an alias.", twice.name)),
            None => Ok(columns),
        }
    }

    /// Shows the present columns on every card that stands for a subquery. To call after each change.
    pub fn refresh_subqueries(&mut self) {
        // Once for each level that they can be nested.
        for _ in 1..self.queries().count() {
            for ix in 0..self.parts.len() {
                for table in 0..self.parts[ix].model.tables.len() {
                    let id = self.parts[ix].model.tables[table].subquery;
                    if let Some(Ok(columns)) = id.map(|id| self.columns(id)) {
                        self.parts[ix].model.tables[table].columns = columns;
                    }
                }
            }
        }
    }

    /// A subquery in the place of `table`, whose columns `user` refers to.
    fn table_sql(&self, id: u32, table: &BuilderTable, user: &QueryModel) -> Result<String, String> {
        let columns = self.columns(id)?;
        let joined = user.joins.iter().flat_map(|join| [&join.from, &join.to]);
        let mut used = user.fields.iter().map(|field| &field.column).chain(joined).filter(|at| at.table == table.id);
        if let Some(lost) = used.find(|at| !columns.iter().any(|column| column.name == at.column)) {
            return Err(format!("{} no longer has the column {}.", Self::query_name(id), lost.column));
        }
        self.inner_sql(id)
    }

    /// A subquery to compare one value with.
    fn one_column_sql(&self, id: u32) -> Result<String, String> {
        let part = self.parts.iter().find(|part| part.id == id).ok_or(SUBQUERY_GONE)?;
        if part.model.shown().len() != 1 {
            return Err(format!("{} must show exactly one column to compare with.", Self::query_name(id)));
        }
        self.inner_sql(id)
    }

    fn inner_sql(&self, id: u32) -> Result<String, String> {
        if self.selects(id).iter().any(|part| part.model.sorted().next().is_some()) {
            return Err(format!("Sort in the query that uses {}: the order inside it has no effect.", {
                Self::query_name(id)
            }));
        }
        self.query_sql(id).map_err(|missing| match missing.starts_with("Subquery") {
            true => missing,
            false => format!("{}: {missing}", Self::query_name(id)),
        })
    }

    /// The whole statement, or what is still missing.
    pub fn sql(&self) -> Result<String, String> {
        Ok(format!("{};", self.query_sql(0)?))
    }

    fn query_sql(&self, id: u32) -> Result<String, String> {
        let selects = self.selects(id);
        let (first, others) = selects.split_first().ok_or(SUBQUERY_GONE)?;
        let mut sql = first.model.select_sql(Some(self))?;
        if others.is_empty() {
            return Ok(sql + &first.model.order_sql());
        }
        let shown = first.model.shown();
        for (ix, part) in others.iter().enumerate() {
            let number = ix + 2;
            let count = part.model.shown().len();
            if shown.is_empty() || count == 0 {
                return Err("Choose the columns of every SELECT of a union.".into());
            }
            if count != shown.len() {
                return Err(format!("SELECT {number} shows {count} columns, and the first one {}.", shown.len()));
            }
            if part.model.sorted().next().is_some() {
                return Err(format!("Sort in the first SELECT, not in SELECT {number}: it orders the whole union."));
            }
            let select =
                part.model.select_sql(Some(self)).map_err(|missing| match missing.starts_with("Subquery") {
                    true => missing,
                    false => format!("SELECT {number}: {missing}"),
                })?;
            sql.push_str(&format!("\n{}\n{select}", if part.all { "UNION ALL" } else { "UNION" }));
        }
        // Only the place of a column means the same in every engine here.
        let mut order = Vec::new();
        for field in first.model.sorted() {
            let place = shown.iter().position(|shown| shown.id == field.id);
            let place = place.ok_or_else(|| format!("Show {} to sort the union by it.", field.column.column))?;
            order.push(format!("{} {}", place + 1, direction(field)));
        }
        if !order.is_empty() {
            sql.push_str(&format!("\nORDER BY {}", order.join(", ")));
        }
        Ok(sql)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns(names: &[(&str, &str)]) -> Vec<ColumnInfo> {
        let column = |(name, kind): &(&str, &str)| ColumnInfo {
            name: name.to_string(),
            data_type: kind.to_string(),
            ..Default::default()
        };
        names.iter().map(column).collect()
    }

    fn key(name: &str, column: &str, table: &str, target: &str) -> ForeignKeyInfo {
        ForeignKeyInfo {
            name: name.into(),
            column: column.into(),
            ref_schema: None,
            ref_table: table.into(),
            ref_column: target.into(),
            on_update: None,
            on_delete: None,
        }
    }

    fn at(table: u32, column: &str) -> ColumnRef {
        ColumnRef { table, column: column.into() }
    }

    fn shop() -> (QueryModel, u32, u32) {
        let keys = HashMap::from([(
            "orders".to_string(),
            vec![key("bill", "customer", "customers", "id"), key("ship", "receiver", "customers", "id")],
        )]);
        let mut model = QueryModel::new(DatabaseType::Postgres, "public".into());
        let customers = model.add_table("customers", columns(&[("id", "integer"), ("name", "text")]), &keys);
        let orders = model.add_table("orders", columns(&[("id", "integer"), ("total", "numeric")]), &keys);
        (model, customers, orders)
    }

    #[test]
    fn tables_are_joined_along_one_foreign_key() {
        let (mut model, customers, orders) = shop();
        assert_eq!(
            model.sql().unwrap(),
            "SELECT\n  *\nFROM \"public\".\"customers\"\n\
             INNER JOIN \"public\".\"orders\" ON \"orders\".\"customer\" = \"customers\".\"id\";"
        );
        // The key points from orders to customers, so "left" keeps the orders, which come second here.
        model.set_join_kind(0, JoinKind::Left);
        assert!(model.sql().unwrap().contains("RIGHT JOIN \"public\".\"orders\""));
        model.add_join(at(orders, "id"), at(customers, "id"));
        assert!(model.sql().unwrap_err().contains("different types"));
        model.set_join_kind(1, JoinKind::Left);
        let sql = model.sql().unwrap();
        assert!(sql.contains("\"customers\".\"id\" AND \"orders\".\"id\" = \"customers\".\"id\""), "{sql}");
        // The same join again, or within one table, changes nothing.
        model.add_join(at(customers, "id"), at(orders, "id"));
        model.add_join(at(customers, "id"), at(customers, "name"));
        assert_eq!(model.joins.len(), 2);

        model.remove_table(customers);
        assert!(model.joins.is_empty());
        assert_eq!(model.sql().unwrap(), "SELECT\n  *\nFROM \"public\".\"orders\";");
    }

    #[test]
    fn tables_of_several_schemas_are_joined_along_their_keys() {
        let mut model = QueryModel::new(DatabaseType::Postgres, "sales".into());
        let abroad = ForeignKeyInfo { ref_schema: Some("hr".into()), ..key("clerk", "clerk", "people", "id") };
        let keys = HashMap::from([("people".to_string(), vec![key("k", "boss", "people", "id")])]);
        model.add_table("people", columns(&[("id", "integer")]), &HashMap::new());
        model.add_table("orders", columns(&[("id", "integer")]), &HashMap::from([("orders".into(), vec![abroad])]));
        assert!(model.joins.is_empty(), "the key means the table of the same name in the other schema");
        model.schema = "hr".into();
        let staff = model.add_table("people", columns(&[("id", "integer")]), &keys);
        model.add_field(at(staff, "id"), true);
        assert_eq!(
            model.sql().unwrap(),
            "SELECT\n  \"people_2\".\"id\"\nFROM \"sales\".\"people\"\nCROSS JOIN \"sales\".\"orders\"\n\
             INNER JOIN \"hr\".\"people\" \"people_2\" ON \"orders\".\"clerk\" = \"people_2\".\"id\";"
        );
        // MySQL calls them databases.
        let mut model = QueryModel::new(DatabaseType::Mysql, "a".into());
        model.add_table("t", Vec::new(), &HashMap::new());
        model.schema = "b".into();
        model.add_table("u", Vec::new(), &HashMap::new());
        assert_eq!(model.sql().unwrap(), "SELECT\n  *\nFROM `a`.`t`\nCROSS JOIN `b`.`u`;");
    }

    #[test]
    fn a_subquery_is_a_table_or_a_value() {
        let none = HashMap::new();
        let mut query = BuiltQuery::new(DatabaseType::Postgres, "public".into());
        let customers = query.add_table("customers", columns(&[("id", "integer"), ("name", "text")]), &none);
        let totals = query.add_subquery();
        let orders = query.add_table("orders", columns(&[("customer", "integer"), ("total", "numeric")]), &none);
        query.add_field(at(orders, "customer"), true);
        query.add_field(at(orders, "total"), true);
        query.fields[1].aggregate = Some("SUM");
        assert!(query.usable().is_empty(), "not in itself");

        query.select(0);
        assert_eq!(query.usable(), [totals]);
        let card = query.add_subquery_table(totals).expect("a card");
        assert!(query.sql().unwrap_err().contains("Subquery 1: give SUM of total an alias"));
        query.select(totals);
        query.fields[1].alias = "spent".into();
        query.select(0);
        query.refresh_subqueries();
        let names = |query: &BuiltQuery| query.tables[1].columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&query), ["customer", "spent"]);
        query.add_join(at(card, "customer"), at(customers, "id"));
        query.add_field(at(card, "spent"), true);
        assert_eq!(
            query.sql().unwrap(),
            "SELECT\n  \"subquery_1\".\"spent\"\nFROM \"public\".\"customers\"\nINNER JOIN (\n\
             SELECT\n  \"orders\".\"customer\",\n  SUM(\"orders\".\"total\") AS \"spent\"\n\
             FROM \"public\".\"orders\"\nGROUP BY \"orders\".\"customer\"\n) \"subquery_1\" \
             ON \"subquery_1\".\"customer\" = \"customers\".\"id\";"
        );
        assert!(!query.can_remove(totals), "it is used");
        query.select(totals);
        query.fields[1].descending = Some(true);
        assert!(query.sql().unwrap_err().contains("Sort in the query that uses Subquery 1"));
        query.fields[1].descending = None;
        query.fields[1].alias = "paid".into();
        assert!(query.sql().unwrap_err().contains("no longer has the column spent"));
        // Two queries cannot contain each other.
        let inner = query.add_subquery();
        assert!(query.usable().contains(&totals));
        query.add_subquery_table(totals);
        query.select(totals);
        assert!(query.usable().is_empty() && query.add_subquery_table(inner).is_none());

        let mut query = BuiltQuery::new(DatabaseType::Mysql, String::new());
        let people = query.add_table("people", columns(&[("id", "int"), ("name", "text")]), &none);
        query.add_field(at(people, "id"), false);
        let sub = query.add_subquery();
        let left = query.add_table("left_ones", columns(&[("id", "int"), ("at", "date")]), &none);
        query.select(0);
        query.fields[0].operator = Some("NOT IN");
        query.fields[0].value = "1, 2".into();
        let sql = query.sql().unwrap();
        assert!(sql.contains("WHERE NOT (`people`.`id` IN (") && sql.ends_with(");"), "{sql}");
        query.fields[0].subquery = Some(sub);
        assert!(query.sql().unwrap_err().contains("exactly one column"));
        query.select(sub);
        query.add_field(at(left, "id"), true);
        query.select(0);
        assert!(query.sql().unwrap().ends_with(
            "FROM `people`\nWHERE `people`.`id` NOT IN (\nSELECT\n  `left_ones`.`id`\nFROM `left_ones`\n);"
        ));
        query.fields[0].operator = Some("CONTAINS");
        assert!(query.sql().unwrap_err().contains("IN or NOT IN"));
    }

    #[test]
    fn a_union_has_the_same_columns_and_one_order() {
        let none = HashMap::new();
        let mut query = BuiltQuery::new(DatabaseType::Oracle, "SHOP".into());
        let staff = query.add_table("STAFF", columns(&[("ID", "NUMBER"), ("NAME", "VARCHAR2")]), &none);
        let second = query.add_union();
        assert_eq!(query.active_query(), 0);
        let guests = query.add_table("GUESTS", columns(&[("NAME", "VARCHAR2")]), &none);
        assert_ne!(staff, guests);
        assert!(query.sql().unwrap_err().contains("columns of every SELECT"));
        query.add_field(at(guests, "NAME"), true);
        query.select(0);
        query.add_field(at(staff, "ID"), true);
        query.add_field(at(staff, "NAME"), true);
        assert!(query.sql().unwrap_err().contains("SELECT 2 shows 1 columns, and the first one 2"));
        query.fields[0].output = false;
        query.fields[1].descending = Some(true);
        query.set_all(second, true);
        assert_eq!(
            query.sql().unwrap(),
            "SELECT\n  \"STAFF\".\"NAME\"\nFROM \"SHOP\".\"STAFF\"\nUNION ALL\n\
             SELECT\n  \"GUESTS\".\"NAME\"\nFROM \"SHOP\".\"GUESTS\"\nORDER BY 1 DESC;"
        );
        query.fields[0].descending = Some(false);
        assert!(query.sql().unwrap_err().contains("Show ID to sort"));
        query.fields[0].descending = None;
        query.select(second);
        query.fields[0].descending = Some(false);
        assert!(query.sql().unwrap_err().contains("not in SELECT 2"));
        query.remove(second);
        assert_eq!((query.parts().len(), query.active().id), (1, 0));
        query.remove(0);
        assert!(query.sql().is_ok(), "the main query stays");
    }

    #[test]
    fn a_table_can_be_used_twice_and_tables_without_a_key_are_crossed() {
        let keys = HashMap::from([("staff".to_string(), vec![key("", "boss", "staff", "id")])]);
        let mut model = QueryModel::new(DatabaseType::Mysql, String::new());
        model.add_table("staff", columns(&[("id", "int")]), &keys);
        let second = model.add_table("staff", columns(&[("id", "int")]), &keys);
        model.add_table("rooms", Vec::new(), &keys);
        model.add_field(at(second, "id"), true);
        assert_eq!(
            model.sql().unwrap(),
            "SELECT\n  `staff_2`.`id`\nFROM `staff`\n\
             INNER JOIN `staff` `staff_2` ON `staff_2`.`boss` = `staff`.`id`\nCROSS JOIN `rooms`;"
        );
    }

    #[test]
    fn functions_group_and_their_conditions_come_after() {
        let (mut model, customers, orders) = shop();
        assert!(QueryModel::new(DatabaseType::Postgres, String::new()).sql().is_err());
        model.add_field(at(customers, "name"), true);
        model.add_field(at(orders, "total"), true);
        model.fields[0].operator = Some("CONTAINS");
        assert!(model.sql().unwrap_err().contains("Enter a value to compare name"));
        model.fields[0].value = "o'50%".into();
        model.fields[1].aggregate = Some("COUNT");
        model.fields[1].alias = "how many".into();
        model.fields[1].descending = Some(true);
        model.fields[1].operator = Some(">");
        model.fields[1].value = "5".into();
        let sql = model.sql().unwrap();
        assert!(
            sql.starts_with("SELECT\n  \"customers\".\"name\",\n  COUNT(\"orders\".\"total\") AS \"how many\""),
            "{sql}"
        );
        assert!(sql.contains("o''50"), "{sql}");
        assert!(
            sql.ends_with(
                "\nGROUP BY \"customers\".\"name\"\nHAVING COUNT(\"orders\".\"total\") > 5\n\
                 ORDER BY COUNT(\"orders\".\"total\") DESC;"
            ),
            "{sql}"
        );
        model.match_any = true;
        assert!(model.sql().is_err(), "WHERE and HAVING are always both needed");
        model.fields[1].output = false;
        model.fields[0].output = false;
        model.match_any = false;
        assert!(model.sql().unwrap_err().contains("at least one column"));
    }
}
