//! Suggestions with the catalog of a real server. Each is accepted, and the server runs what it made.
//!
//! A failure names the statement and what was wanted, never the list: it can hold real names.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use dbx_core::connection::AppState;
use dbx_core::models::connection::{ConnectionConfig, DatabaseType};
use gpui_kit::component::input::{Rope, RopeExt as _};
use lsp_types::{CompletionItem, CompletionTextEdit};
use thoptera_desktop::app::{list_completion_columns, list_completion_keys, list_completion_names, list_places};
use thoptera_desktop::features::query::completion::{
    Catalog, Need, SqlCompletionProvider, functions_of, general_templates, parse_template,
};

use super::refusal;

struct Server<'a> {
    state: &'a Arc<AppState>,
    cfg: &'a ConnectionConfig,
    database: &'a str,
    catalog: Catalog,
}

/// The text with the first suggestion that `wanted` accepts, or what is missing in the catalog.
fn accept(
    db_type: DatabaseType,
    catalog: &Catalog,
    marked: &str,
    wanted: impl Fn(&CompletionItem) -> bool,
) -> Result<Option<String>, Vec<Need>> {
    let cursor = marked.find('|').expect("a cursor");
    let text = Rope::from(marked.replacen('|', "", 1).as_str());
    let provider = SqlCompletionProvider::new(db_type, Rc::new(RefCell::new(catalog.clone())), |_, _, _| {});
    let answer = provider.answer(&text, cursor, true);
    if !answer.needs.is_empty() {
        return Err(answer.needs);
    }
    Ok(answer.items.iter().find(|item| wanted(item)).map(|item| {
        let Some(CompletionTextEdit::Edit(edit)) = &item.text_edit else { panic!("no range") };
        let range = text.position_to_offset(&edit.range.start)..text.position_to_offset(&edit.range.end);
        let mut text = text.to_string();
        text.replace_range(range, &edit.new_text);
        text
    }))
}

impl Server<'_> {
    /// Reads what the app would read for `need`.
    async fn read(&mut self, need: Need) {
        let (db_type, id, database) = (self.cfg.db_type, self.cfg.id.clone(), self.database.to_string());
        let state = self.state.clone();
        self.catalog.asked.insert(need.clone());
        match need {
            Need::Schemas => {
                let places = list_places(&state, &id, db_type, &database, "").await.expect("the schemas");
                (self.catalog.known, self.catalog.schemas, self.catalog.home) = (true, places.schemas, places.schema);
                self.catalog.mariadb = places.mariadb;
            }
            Need::Objects { schema } => {
                let read = list_completion_names(state, id, db_type, database, schema.clone()).await;
                self.catalog.objects.insert(schema, read.expect("the names"));
            }
            Need::Columns { schema, table } => {
                let read = list_completion_columns(state, id, db_type, database, schema.clone(), table.clone()).await;
                let (columns, keys) = read.expect("the columns");
                self.catalog.keys.insert((schema.clone(), table.clone()), keys);
                self.catalog.columns.insert((schema, table), columns);
            }
            Need::Keys { schema } => {
                let tables = self.catalog.objects.get(&schema).map_or(0, Vec::len);
                let read = list_completion_keys(state, id, db_type, database, schema.clone(), tables).await;
                for (table, keys) in read.expect("the keys") {
                    self.catalog.keys.insert((schema.clone(), table), keys);
                }
            }
        }
    }

    /// Accepts a suggestion at `|` and lets the server run the statement.
    async fn runs(&mut self, marked: &str, what: &str, wanted: impl Fn(&CompletionItem) -> bool) {
        for _ in 0..12 {
            match accept(self.cfg.db_type, &self.catalog, marked, &wanted) {
                Err(needs) => {
                    for need in needs {
                        self.read(need).await;
                    }
                }
                Ok(accepted) => {
                    let sql = accepted.unwrap_or_else(|| panic!("{marked}: {what} is not suggested"));
                    self.accepts(&sql).await;
                    return;
                }
            }
        }
        panic!("{marked}: the suggestions ask for ever");
    }

    async fn accepts(&self, sql: &str) {
        assert_eq!(refusal(self.state, self.cfg, self.database, sql).await, None, "the server refuses: {sql}");
    }
}

/// `people (id, name)` and `orders (id, person, total)` have a foreign key from `person` to `people`,
/// and no rows with a number from 90 on.
pub async fn assert_suggestions_run(
    state: &Arc<AppState>,
    cfg: &ConnectionConfig,
    database: &str,
    people: &str,
    orders: &str,
) {
    let mut server = Server { state, cfg, database, catalog: Catalog::default() };
    // As most people write them: many servers keep another spelling.
    let (p, o) = (people.to_lowercase(), orders.to_lowercase());
    let labelled = |wanted: &'static str| move |item: &CompletionItem| item.label.eq_ignore_ascii_case(wanted);
    let detailed = |wanted: &'static str| move |item: &CompletionItem| item.detail.as_deref() == Some(wanted);
    let of_people =
        |item: &CompletionItem| item.detail.as_deref() == Some("foreign key") && item.label.to_lowercase().contains(&p);

    let key = "the foreign key";
    server.runs(&format!("SELECT * FROM {o} b JOIN {p} m ON |"), key, detailed("foreign key")).await;
    server.runs(&format!("SELECT * FROM {o} JOIN {p} ON |"), key, detailed("foreign key")).await;
    server.runs(&format!("SELECT * FROM {o} b JOIN |"), key, of_people).await;
    let joined = format!("FROM {o} b JOIN {p} m ON m.id = b.person");
    server.runs(&format!("SELECT i| {joined}"), "m.id", labelled("m.id")).await;
    server.runs(&format!("SELECT m.na| {joined}"), "name", labelled("name")).await;
    server.runs(&format!("SELECT *| {joined}"), "the columns", labelled("columns instead of *")).await;
    server.runs(&format!("SELECT b.*| {joined}"), "the columns", labelled("columns instead of *")).await;
    let grouped = format!("SELECT m.name, b.person, COUNT(*) {joined} GROUP BY |");
    server.runs(&grouped, "the group", detailed("all not aggregated")).await;
    server.runs(&format!("SELECT * FROM {o} JOIN {p} USING (|)"), "id", labelled("id")).await;
    // Names that only the statement knows.
    let sums = format!("SELECT person AS buyer, SUM(total) AS amount FROM {o} GROUP BY person");
    server.runs(&format!("{sums} ORDER BY am|"), "amount", labelled("amount")).await;
    server.runs(&format!("SELECT s.| FROM ({sums}) s"), "buyer", labelled("buyer")).await;
    server.runs(&format!("SELECT buy| FROM ({sums}) s"), "buyer", labelled("buyer")).await;
    server.runs(&format!("WITH s AS ({sums}) SELECT * FROM s WHERE am| > 1"), "amount", labelled("amount")).await;
    server.runs(&format!("WITH sums (who, much) AS ({sums}) SELECT * FROM su|"), "sums", labelled("sums")).await;
    server.runs(&format!("SELECT * FROM {o} WHERE tot| > 1"), "total", labelled("total")).await;
    let inner = format!("SELECT * FROM {p} m WHERE EXISTS (SELECT 1 FROM {o} b WHERE b.person = m.i|)");
    server.runs(&inner, "id", labelled("id")).await;

    // Changes, of rows that are made here.
    server.runs(&format!("INSERT INTO {o} (|) VALUES (90, NULL, 5)"), "the list", labelled("all columns")).await;
    server.runs(&format!("INSERT INTO {o} (id, tot|) VALUES (91, 6)"), "total", labelled("total")).await;
    server.runs(&format!("UPDATE {o} SET tot| = 7 WHERE id = 90"), "total", labelled("total")).await;
    server.runs(&format!("UPDATE {o} SET person = NULL, tot| = 8 WHERE id = 91"), "total", labelled("total")).await;
    server.runs(&format!("DELETE FROM {o} WHERE i| >= 90"), "id", labelled("id")).await;

    // The templates, with these tables in their fields. The ones that make objects run elsewhere.
    let creates = cfg.db_type != DatabaseType::Tibero;
    for template in general_templates(cfg.db_type) {
        let makes = template.body.starts_with("CREATE TABLE");
        if makes && !creates || template.body.starts_with("CREATE INDEX") {
            continue;
        }
        let (table, other) = if template.body.contains("a.other_id") { (&o, &p) } else { (&p, &o) };
        let body = template.body.replace("a.other_id", "a.person").replace("b.other_id", "b.person");
        let table = if makes { "made_by_template" } else { table };
        let body = [
            ("${table}", table),
            ("${other_table}", other),
            ("${columns}", "id, name"),
            ("${values}", "92, 'x'"),
            ("${column} = ${value}", "name = 'y'"),
            ("${column}", "name"),
            ("${condition}", "id >= 92"),
        ]
        .into_iter()
        .fold(body, |body, (field, value)| body.replace(field, value));
        server.accepts(&parse_template(&body).0).await;
        if makes {
            server.accepts("DROP TABLE made_by_template").await;
        }
    }
    assert_functions_are_known(state, cfg, database, server.catalog.mariadb).await;
}

/// Asks for every suggested function without parameters. Most refuse that, but an unknown one is
/// refused in the words that a name which nobody uses gets.
async fn assert_functions_are_known(state: &Arc<AppState>, cfg: &ConnectionConfig, database: &str, mariadb: bool) {
    let from = if cfg.db_type == DatabaseType::Tibero { " FROM DUAL" } else { "" };
    let ask = async |name: &str| {
        let answer = refusal(state, cfg, database, &format!("SELECT {name}(){from}")).await;
        answer.map(|answer| answer.to_uppercase().replace(name, "?"))
    };
    let unknown = ask("COIM_NO_SUCH_NAME").await.expect("nobody has this function");
    assert_ne!(ask("COALESCE").await.as_ref(), Some(&unknown), "the answers tell nothing");
    let mut missing = Vec::new();
    for name in functions_of(cfg.db_type, mariadb) {
        if ask(name).await.as_ref() != Some(&unknown) {
            continue;
        }
        // PostgreSQL gives the same answer when only the parameters are wrong.
        if cfg.db_type == DatabaseType::Postgres {
            let find = format!("SELECT 1 / COUNT(*) FROM pg_proc WHERE proname = '{}'", name.to_lowercase());
            if refusal(state, cfg, database, &find).await.is_none() {
                continue;
            }
        }
        // Conditions, which Tibero does not know as values.
        let condition = match name {
            "JSON_EQUAL" => "JSON_EQUAL('{}', '{}')",
            "JSON_EXISTS" => r#"JSON_EXISTS('{"a": 1}', '$.a')"#,
            "LNNVL" => "LNNVL(1 = 2)",
            "REGEXP_LIKE" => "REGEXP_LIKE('a', 'a')",
            _ => "",
        };
        if cfg.db_type == DatabaseType::Tibero && !condition.is_empty() {
            let sql = format!("SELECT 1 FROM DUAL WHERE {condition}");
            if refusal(state, cfg, database, &sql).await.is_none() {
                continue;
            }
        }
        missing.push(name);
    }
    assert!(missing.is_empty(), "this server does not know {missing:?}");
}

/// The tables for [`assert_suggestions_run`].
pub async fn assert_suggestions_run_on_new_tables(state: &Arc<AppState>, cfg: &ConnectionConfig, database: &str) {
    for sql in [
        "CREATE TABLE sg_people (id INT PRIMARY KEY, name VARCHAR(40))",
        "CREATE TABLE sg_orders (id INT PRIMARY KEY, person INT, total DECIMAL(10,2), \
            FOREIGN KEY (person) REFERENCES sg_people (id))",
        "INSERT INTO sg_people VALUES (1, 'Ann')",
        "INSERT INTO sg_orders VALUES (1, 1, 10.5)",
    ] {
        assert_eq!(refusal(state, cfg, database, sql).await, None, "{sql}");
    }
    assert_suggestions_run(state, cfg, database, "sg_people", "sg_orders").await;
    for table in ["sg_orders", "sg_people"] {
        assert_eq!(refusal(state, cfg, database, &format!("DROP TABLE {table}")).await, None);
    }
}
