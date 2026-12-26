//! What the visual query builder holds, and the SELECT it stands for.

use std::collections::{HashMap, HashSet};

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
    pub name: String,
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
}

pub fn needs_value(operator: &str) -> bool {
    !matches!(operator, "IS NULL" | "IS NOT NULL")
}

#[derive(Clone, Debug)]
pub struct QueryModel {
    pub db_type: DatabaseType,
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

    /// Adds a table and joins it to those already there along one foreign key each.
    pub fn add_table(
        &mut self,
        name: &str,
        columns: Vec<ColumnInfo>,
        foreign_keys: &HashMap<String, Vec<ForeignKeyInfo>>,
    ) -> u32 {
        let id = self.new_id();
        let taken: HashSet<String> = self.tables.iter().map(|table| table.label().to_lowercase()).collect();
        let alias = taken.contains(&name.to_lowercase()).then(|| {
            (2..)
                .map(|n| format!("{name}_{n}"))
                .find(|alias| !taken.contains(&alias.to_lowercase()))
                .unwrap_or_default()
        });
        let place = self.tables.len();
        let mut joins = Vec::new();
        for other in &self.tables {
            let ends = |child: (&str, u32), parent: (&str, u32)| self.key_joins(foreign_keys, child, parent);
            let mut along = ends((name, id), (&other.name, other.id));
            if along.is_empty() {
                along = ends((&other.name, other.id), (name, id));
            }
            joins.extend(along);
        }
        self.joins.extend(joins);
        self.tables.push(BuilderTable {
            id,
            name: name.to_string(),
            alias,
            columns,
            x: 20.0 + (place % 4) as f32 * 240.0,
            y: 20.0 + (place / 4) as f32 * 220.0,
        });
        id
    }

    /// The joins of the first foreign key from `child` to `parent`, one for each of its columns. A second key
    /// between the same tables would ask for rows that satisfy both.
    fn key_joins(
        &self,
        foreign_keys: &HashMap<String, Vec<ForeignKeyInfo>>,
        (child, child_id): (&str, u32),
        (parent, parent_id): (&str, u32),
    ) -> Vec<Join> {
        let here = |key: &&ForeignKeyInfo| {
            let schema = key.ref_schema.as_deref().unwrap_or_default();
            key.ref_table == parent && (schema.is_empty() || self.schema.is_empty() || schema == self.schema)
        };
        let keys: Vec<_> = foreign_keys.get(child).into_iter().flatten().filter(here).collect();
        let Some(first) = keys.first() else { return Vec::new() };
        // Some engines leave keys unnamed; only a name says that columns belong together.
        let same =
            |key: &&&ForeignKeyInfo| std::ptr::eq(**key, *first) || (!key.name.is_empty() && key.name == first.name);
        keys.iter()
            .filter(same)
            .map(|key| Join {
                from: ColumnRef { table: child_id, column: key.column.clone() },
                to: ColumnRef { table: parent_id, column: key.ref_column.clone() },
                kind: JoinKind::Inner,
            })
            .collect()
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

    fn condition_sql(&self, field: &Field) -> Option<Result<String, String>> {
        let operator = field.operator?;
        let name = &field.column.column;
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
        let condition = filter_condition(self.db_type, name, info.as_ref(), operator, &field.value);
        // The engine writes the bare column, always before any value.
        let bare = quote_ident(Some(self.db_type), name);
        Some(condition.map(|sql| sql.replacen(&bare, &self.field_sql(field), 1)).ok_or_else(missing))
    }

    fn tables_sql(&self) -> Result<String, String> {
        let table_sql = |table: &BuilderTable| {
            let name = qualified_table_name(Some(self.db_type), Some(self.schema.as_str()), &table.name);
            match &table.alias {
                // Without AS, which Oracle and Tibero refuse here.
                Some(alias) => format!("{name} {}", quote_ident(Some(self.db_type), alias)),
                None => name,
            }
        };
        let mut waiting: Vec<&BuilderTable> = self.tables.iter().collect();
        if waiting.is_empty() {
            return Err("Choose a table to start.".into());
        }
        let first = waiting.remove(0);
        let mut placed = HashSet::from([first.id]);
        let mut sql = format!("FROM {}", table_sql(first));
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
                None => sql.push_str(&format!("\nCROSS JOIN {}", table_sql(table))),
                Some((kind, _)) if joins.iter().any(|(other, _)| other != kind) => {
                    return Err(format!("{} has joins of different types. Give them the same type.", table.label()));
                }
                Some((kind, _)) => {
                    let on = |(_, join): &(JoinKind, &Join)| {
                        format!("{} = {}", self.column_sql(&join.from), self.column_sql(&join.to))
                    };
                    let on = joins.iter().map(on).collect::<Vec<_>>().join(" AND ");
                    sql.push_str(&format!("\n{} {} ON {on}", kind.sql(), table_sql(table)));
                }
            }
            placed.insert(table.id);
            waiting.remove(next);
        }
        Ok(sql)
    }

    /// The statement, or what is still missing.
    pub fn sql(&self) -> Result<String, String> {
        let from = self.tables_sql()?;
        let shown: Vec<&Field> = self.fields.iter().filter(|field| field.output).collect();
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
            of_kind.filter_map(|field| self.condition_sql(field)).collect::<Result<Vec<_>, _>>()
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
        let order = |field: &Field| {
            field.descending.map(|down| format!("{} {}", self.field_sql(field), if down { "DESC" } else { "ASC" }))
        };
        let order: Vec<String> = self.fields.iter().filter_map(order).collect();
        if !order.is_empty() {
            sql.push_str(&format!("\nORDER BY {}", order.join(", ")));
        }
        sql.push(';');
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
