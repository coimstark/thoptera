//! The checks of `tibero_writes`. What a check reads back comes from the second connection.

use super::*;
use std::pin::Pin;
use thoptera_desktop::components::NavIconKind;
use thoptera_desktop::features::objects::{empty_table_sql, rename_object_sql};

type Check = Pin<Box<dyn Future<Output = ()> + Send>>;

pub fn all(site: &Arc<Site>) -> Vec<(&'static str, Check)> {
    let site = || site.clone();
    vec![
        ("grid", Box::pin(grid(site()))),
        ("grid without a key", Box::pin(grid_without_a_key(site()))),
        ("transactions", Box::pin(transactions(site()))),
        ("editor", Box::pin(editor(site()))),
        ("bound values", Box::pin(bound_values(site()))),
        ("read-only connection", Box::pin(read_only(site()))),
        ("designer", Box::pin(designer(site()))),
        ("suggestions", Box::pin(suggested(site()))),
        ("objects", Box::pin(objects(site()))),
        ("csv", Box::pin(csv(site()))),
        ("files", Box::pin(files(site()))),
        ("sql file", Box::pin(sql_file(site()))),
        ("transfer with postgres", Box::pin(postgres(site()))),
        ("transfer with mariadb", Box::pin(mariadb(site()))),
        ("schemas", Box::pin(schemas(site()))),
        ("lost connection", Box::pin(lost_connection(site()))),
    ]
}

const TEXT: &str = "O'Brien \\ 100% \"q\" & co; -- x\nGrüße 東京 \u{1F98B}";
const AMOUNT: &str = "1234567890123456789012345678.0123456789";

fn at(columns: &[String], name: &str) -> usize {
    columns.iter().position(|column| column == name).unwrap_or_else(|| panic!("{name} is not among the columns"))
}

/// The row of the grid whose column `name` shows `value`.
fn row_of(o: &DataGridSaveStatementOptions, name: &str, value: &str) -> usize {
    let column = at(&o.columns, name);
    o.rows.iter().position(|row| cell_text(&row[column]) == value).expect("the row is in the grid")
}

impl Site {
    async fn save(&self, table: &str, change: impl FnOnce(&mut DataGridSaveStatementOptions)) -> Result<u64, String> {
        save_grid(&self.state, &self.cfg, &self.database, &self.schema, table, change).await
    }

    fn end(&self) -> TransferEndpoint {
        let (connection_id, database, schema) = (self.cfg.id.clone(), self.database.clone(), self.schema.clone());
        TransferEndpoint { connection_id, database, schema }
    }

    async fn apply(&self, statements: Vec<String>) {
        let (state, id, database) = (self.state.clone(), self.cfg.id.clone(), self.database.clone());
        let done = apply_dml_statements(state, id, database, statements.clone()).await;
        assert!(done.is_ok(), "{statements:#?}: {done:?}");
    }
}

async fn suggested(site: Arc<Site>) {
    let columns = "ID NUMBER(10) PRIMARY KEY, NAME VARCHAR2(40)";
    let people = site.create("TABLE", "SGP", &format!("CREATE TABLE $ ({columns})")).await;
    let columns = "ID NUMBER(10) PRIMARY KEY, PERSON NUMBER(10), TOTAL NUMBER(10,2)";
    let key = format!("FOREIGN KEY (PERSON) REFERENCES {people} (ID)");
    let orders = site.create("TABLE", "SGO", &format!("CREATE TABLE $ ({columns}, {key})")).await;
    crate::suggestions::assert_suggestions_run(&site.state, &site.cfg, &site.database, &people, &orders).await;
}

async fn grid(site: Arc<Site>) {
    let columns = "(ID NUMBER(10) PRIMARY KEY, AMOUNT NUMBER(38,10), LABEL VARCHAR2(400), D DATE, TS TIMESTAMP(6), \
                   NOTE CLOB, DATA BLOB, F BINARY_DOUBLE)";
    let table = site.create("TABLE", "GRID", &format!("CREATE TABLE $ {columns}")).await;
    let stored = async |id: i64| {
        let sql = format!(
            "SELECT TO_CHAR(AMOUNT), LABEL, TO_CHAR(D, 'YYYY-MM-DD HH24:MI:SS'), \
             TO_CHAR(TS, 'YYYY-MM-DD HH24:MI:SS.FF6'), TO_CHAR(DBMS_LOB.SUBSTR(NOTE, 100, 1)), \
             DBMS_LOB.GETLENGTH(NOTE), RAWTOHEX(DBMS_LOB.SUBSTR(DATA, 100, 1)), DBMS_LOB.GETLENGTH(DATA), TO_CHAR(CAST(F AS NUMBER)) \
             FROM {table} WHERE ID = {id}"
        );
        site.seen(&sql).await.remove(0)
    };
    let row = |id: i64| {
        let (d, ts) = ("2024-02-29 13:14:15", "2024-02-29 13:14:15.123456");
        vec![json!(id), json!(AMOUNT), json!(TEXT), json!(d), json!(ts), json!("a note"), json!("0x00ff10"), json!(1.5)]
    };
    let empty = [vec![json!(3)], vec![Value::Null; 7]].concat();
    let rows = vec![row(1), row(2), empty];
    assert_eq!(site.save(&table, |o| o.new_rows = rows).await, Ok(3));
    let expected =
        [AMOUNT, TEXT, "2024-02-29 13:14:15", "2024-02-29 13:14:15.123456", "a note", "6", "00FF10", "3", "1.5"];
    assert_eq!(stored(1).await, expected);
    assert_eq!(stored(2).await, expected);
    assert_eq!(stored(3).await, vec!["null"; 9], "empty cells are NULL");

    // Editing: text longer than a literal may be, a value that becomes NULL, and values typed as the grid shows them.
    let long = format!("{}'\\\u{e9}", "long ".repeat(9_000));
    let length = long.chars().count().to_string();
    let bytes = format!("0x{}", "00ff10ab".repeat(5_000));
    let saved = site.save(&table, |o| {
        let (one, two) = (row_of(o, "ID", "1"), row_of(o, "ID", "2"));
        let c = |name: &str| at(&o.columns, name);
        let shown = |row: usize, name: &str| o.rows[row][c(name)].clone();
        o.dirty_rows = vec![
            (
                one,
                vec![
                    (c("AMOUNT"), json!("-0.0000000001")),
                    (c("LABEL"), Value::Null),
                    (c("NOTE"), json!(long)),
                    (c("DATA"), json!(bytes)),
                ],
            ),
            (
                two,
                vec![
                    (c("D"), shown(one, "D")),
                    (c("TS"), shown(one, "TS")),
                    (c("NOTE"), json!("")),
                    (c("LABEL"), json!("NULL")),
                ],
            ),
        ];
    });
    assert!(saved.await.is_ok());
    let one = stored(1).await;
    assert_eq!(one[1], "null");
    assert!(one[0].ends_with(".0000000001") && one[0].starts_with('-'), "{}", one[0]);
    assert_eq!((one[2].as_str(), one[3].as_str()), (expected[2], expected[3]), "untouched columns stay");
    assert_eq!((&one[5], one[7].as_str()), (&length, "20000"));
    let ends = format!(
        "SELECT TO_CHAR(DBMS_LOB.SUBSTR(NOTE, 8, {length} - 7)), RAWTOHEX(DBMS_LOB.SUBSTR(DATA, 4, 19997)) \
         FROM {table} WHERE ID = 1"
    );
    assert_eq!(site.seen(&ends).await, [["long '\\\u{e9}".to_string(), "00FF10AB".into()]].map(Vec::from));
    let two = stored(2).await;
    assert_eq!((two[2].as_str(), two[3].as_str()), (expected[2], expected[3]), "a value as shown is the same value");
    let null = format!("SELECT COUNT(*) FROM {table} WHERE ID = 2 AND LABEL = 'NULL'");
    assert_eq!(site.one(&null).await, "1", "the word NULL is a text");

    // A refused row takes the whole save back.
    let refused = site.save(&table, |o| {
        o.dirty_rows = vec![(row_of(o, "ID", "3"), vec![(at(&o.columns, "LABEL"), json!("half"))])];
        o.new_rows = vec![row(1)];
    });
    assert!(refused.await.is_err(), "a second row 1");
    let half = format!("SELECT COUNT(*) FROM {table} WHERE LABEL = 'half'");
    assert_eq!(site.one(&half).await, "0");

    // A block that also compares the large values reports no number of rows.
    assert!(site.save(&table, |o| o.deleted_rows = vec![row_of(o, "ID", "2")]).await.is_ok());
    let left = site.seen(&format!("SELECT ID FROM {table} ORDER BY ID")).await;
    assert_eq!(left, [["1"], ["3"]].map(|row| row.map(String::from).to_vec()));
}

async fn grid_without_a_key(site: Arc<Site>) {
    let table = site.create("TABLE", "NOKEY", "CREATE TABLE $ (A NUMBER, D DATE, NOTE VARCHAR2(20))").await;
    let d = "TO_DATE('2024-02-29 01:02:03', 'YYYY-MM-DD HH24:MI:SS')";
    let rows =
        ["'keep'", "'drop'", "'twin'", "'twin'"].map(|note| format!("INSERT INTO {table} VALUES (1, {d}, {note});"));
    site.run(&rows.join("\n")).await;
    let edit = site.save(&table, |o| {
        o.dirty_rows = vec![(row_of(o, "NOTE", "keep"), vec![(at(&o.columns, "NOTE"), json!("kept"))])];
    });
    assert_eq!(edit.await, Ok(1));
    assert_eq!(site.save(&table, |o| o.deleted_rows = vec![row_of(o, "NOTE", "drop")]).await, Ok(1));
    let twin = site.save(&table, |o| o.deleted_rows = vec![row_of(o, "NOTE", "twin")]).await;
    assert!(twin.is_err(), "one of two identical rows: {twin:?}");
    let left = site.seen(&format!("SELECT NOTE FROM {table} ORDER BY NOTE")).await;
    assert_eq!(left.concat(), ["kept", "twin", "twin"]);
}

async fn transactions(site: Arc<Site>) {
    let table = site.create("TABLE", "TX", "CREATE TABLE $ (ID NUMBER PRIMARY KEY)").await;
    let ids = format!("SELECT ID FROM {table} ORDER BY ID");
    let ids = async || site.seen(&ids).await.concat();
    let schema = || Some(site.schema.clone());
    let begin = async || {
        let (state, id, database) = (site.state.clone(), site.cfg.id.clone(), site.database.clone());
        begin_manual_tx(state, id, database, schema()).await.expect("begin")
    };
    let run = async |tx: &String, sql: String| {
        let done = execute_in_manual_tx(site.state.clone(), tx.clone(), site.database.clone(), schema(), sql).await;
        done.and_then(|done| failed_statement(&done).map_or(Ok(done), |failure| Err(format!("{failure:?}"))))
    };

    let tx = begin().await;
    run(&tx, format!("INSERT INTO {table} VALUES (1); INSERT INTO {table} VALUES (2)")).await.expect("insert");
    assert!(ids().await.is_empty(), "nobody else sees rows that were not committed");
    run(&tx, format!("SAVEPOINT HERE; DELETE FROM {table}; ROLLBACK TO SAVEPOINT HERE")).await.expect("savepoint");
    let own = run(&tx, format!("SELECT COUNT(*) FROM {table}")).await.expect("count");
    assert_eq!(cell_text(&own[0].result.rows[0][0]), "2", "the savepoint brought them back");
    commit_manual_tx(site.state.clone(), tx).await.expect("commit");
    assert_eq!(ids().await, ["1", "2"]);

    // A refused statement ends the whole transaction, and the user is told.
    let tx = begin().await;
    let refused =
        run(&tx, format!("DELETE FROM {table}; INSERT INTO {table} VALUES (1); INSERT INTO {table} VALUES (1)"));
    let refused = refused.await.expect_err("a second row 1");
    assert!(refused.contains("rolled back"), "{refused}");
    assert!(commit_manual_tx(site.state.clone(), tx).await.is_err(), "nothing is left to commit");
    assert_eq!(ids().await, ["1", "2"]);

    let tx = begin().await;
    run(&tx, format!("DELETE FROM {table}")).await.expect("delete");
    rollback_manual_tx(site.state.clone(), tx).await.expect("rollback");
    assert_eq!(ids().await, ["1", "2"]);
    // The connection of the transaction goes back to the pool in its normal state.
    site.run(&format!("INSERT INTO {table} VALUES (3)")).await;
    assert_eq!(ids().await, ["1", "2", "3"]);
}

async fn editor(site: Arc<Site>) {
    let table = site.create("TABLE", "EDIT", "CREATE TABLE $ (ID NUMBER PRIMARY KEY, N NUMBER, T VARCHAR2(99))").await;
    let all = format!("SELECT ID, N, T FROM {table} ORDER BY ID");
    let row = |id: &str, n: &str, t: &str| [id, n, t].map(String::from).to_vec();
    let script = format!(
        "-- a comment; with a semicolon\nINSERT INTO {table} VALUES (1, 10, 'a;b');\n\
         INSERT INTO {table} SELECT 2, 20, q'[it's; here]' FROM DUAL;\n\
         UPDATE {table} SET N = N + 1 WHERE ID = 1;\n\
         MERGE INTO {table} T USING (SELECT LEVEL + 1 ID FROM DUAL CONNECT BY LEVEL <= 2) S ON (T.ID = S.ID) \
         WHEN MATCHED THEN UPDATE SET N = 21 WHEN NOT MATCHED THEN INSERT VALUES (S.ID, 30, 'new');\n\
         BEGIN\n  FOR I IN 4..5 LOOP\n    INSERT INTO {table} VALUES (I, I * 10, 'loop');\n  END LOOP;\nEND;\n/\n\
         DELETE FROM {table} WHERE ID = 5;"
    );
    site.run(&script).await;
    let expected = [row("1", "11", "a;b"), row("2", "21", "it's; here"), row("3", "30", "new"), row("4", "40", "loop")];
    assert_eq!(site.seen(&all).await, expected);

    // A script stops at its first failure. What ran before stays, and the user is told which one failed.
    let script =
        format!("DELETE FROM {table} WHERE ID = 4; INSERT INTO {table} VALUES (1, 1, 'x'); DELETE FROM {table}");
    let results = run_all(&site.state, &site.cfg, &site.database, &script).await;
    assert_eq!(failed_statement(&results).map(|(index, _)| index), Some(1));
    assert_eq!(site.seen(&all).await, expected[..3]);
    let affected = run_all(&site.state, &site.cfg, &site.database, &format!("UPDATE {table} SET N = 0")).await;
    assert_eq!(affected[0].result.affected_rows, 3);
}

/// Every type of a parameter arrives as it was entered.
async fn bound_values(site: Arc<Site>) {
    use ParameterType::*;
    let columns =
        "ID NUMBER PRIMARY KEY, PRICE NUMBER, NAME VARCHAR2(200), DAY DATE, MOMENT TIMESTAMP(6), OK NUMBER(1)";
    let table = site.create("TABLE", "BOUND", &format!("CREATE TABLE $ ({columns})")).await;
    let run = async |sql: &str, entered: &[Entered<'_>]| {
        run_bound(&site.state, &site.cfg, &site.database, "", sql, entered).await
    };
    let row = [
        ("id", WholeNumber, Some("9007199254740993")),
        ("price", Number, Some(AMOUNT)),
        ("name", Text, Some(TEXT)),
        ("day", Date, Some("2024-02-29")),
        ("moment", DateTime, Some("2026-12-31 23:59:59.123456")),
        ("ok", YesNo, Some("yes")),
    ];
    let insert = format!("INSERT INTO {table} VALUES (:id, :price, :name, :day, :moment, :ok)");
    run(&insert, &row).await.expect("a row of values");
    let nothing = row.map(|(name, kind, _)| (name, kind, Some("7").filter(|_| name == "id")));
    run(&insert, &nothing).await.expect("a row of NULL");
    let written = format!(
        "SELECT TO_CHAR(PRICE), NAME, TO_CHAR(DAY, 'YYYY-MM-DD HH24:MI:SS'), \
         TO_CHAR(MOMENT, 'YYYY-MM-DD HH24:MI:SS.FF6'), TO_CHAR(OK) FROM {table} WHERE ID > 7"
    );
    let expected = [AMOUNT, TEXT, "2024-02-29 00:00:00", "2026-12-31 23:59:59.123456", "1"];
    assert_eq!(site.seen(&written).await, [expected.map(String::from).to_vec()]);
    for value in &row {
        let name = value.0;
        let found = run(&format!("SELECT TO_CHAR(ID) FROM {table} WHERE {name} = :{name}"), &[*value]).await;
        let found = found.unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(found.rows, vec![vec![serde_json::json!("9007199254740993")]], "{name}");
    }
    let empty = format!("SELECT COUNT(*) FROM {table} WHERE ID = 7 AND PRICE IS NULL AND NAME IS NULL AND DAY IS NULL");
    assert_eq!(site.one(&empty).await, "1");
}

async fn read_only(site: Arc<Site>) {
    let table = site.create("TABLE", "RO", "CREATE TABLE $ (ID NUMBER PRIMARY KEY)").await;
    let mut cfg = site.cfg.clone();
    (cfg.id, cfg.read_only) = (format!("{}-read-only", cfg.id), true);
    connect_connection(site.state.clone(), cfg.clone()).await.expect("connect");
    let name = &site.name("NEVER");
    for sql in [
        format!("INSERT INTO {table} VALUES (1)"),
        format!("BEGIN INSERT INTO {table} VALUES (1); END;"),
        format!("SELECT 1 FROM DUAL; DELETE FROM {table}"),
        format!("CREATE TABLE {name} (ID NUMBER)"),
        format!("DROP TABLE {table}"),
    ] {
        assert!(refusal(&site.state, &cfg, &site.database, &sql).await.is_some(), "{sql}");
    }
    assert_eq!(site.one(&format!("SELECT COUNT(*) FROM {table}")).await, "0");
    let (db, schema) = (&site.database, &site.schema);
    let saved = save_grid(&site.state, &cfg, db, schema, &table, |o| o.new_rows = vec![vec![json!(1)]]).await;
    assert!(saved.is_err(), "the grid");
    assert_eq!(site.one(&format!("SELECT COUNT(*) FROM {table}")).await, "0");
}

async fn designer(site: Arc<Site>) {
    let parent = site.create("TABLE", "PAR", "CREATE TABLE $ (A NUMBER, B NUMBER, PRIMARY KEY (A, B))").await;
    let columns = "(ID NUMBER PRIMARY KEY, A NUMBER, B NUMBER, CODE VARCHAR2(9 CHAR) DEFAULT 'x' NOT NULL, OLD DATE)";
    let table = site.create("TABLE", "CHI", &format!("CREATE TABLE $ {columns}")).await;
    site.run(&format!("INSERT INTO {table} (ID, CODE) VALUES (1, 'c')")).await;
    let args = || (site.state.clone(), site.cfg.id.clone(), site.database.clone(), site.schema.clone(), table.clone());
    let structure = async || {
        let (state, id, database, schema, table) = args();
        let read = load_table_structure(state, id, database, schema, table).await.expect("structure");
        assert!(read.problems.is_empty(), "{:?}", read.problems);
        read
    };
    let drafts = async || {
        let columns = structure().await.columns.into_iter().enumerate();
        columns.map(|(ix, column)| column_draft(ix, column, DatabaseType::Tibero)).collect::<Vec<_>>()
    };
    let plan = async |columns: Vec<_>, indexes, keys| {
        let plan = plan_table_changes(DatabaseType::Tibero, &site.schema, &table, columns, indexes, keys).sql;
        assert!(plan.warnings.is_empty() && !plan.statements.is_empty(), "{plan:?}");
        site.apply(plan.statements).await;
    };

    // Columns: nothing to do at first, then one added, one changed, one renamed and one dropped.
    let untouched = plan_column_changes(DatabaseType::Tibero, &site.schema, &table, drafts().await).sql;
    assert!(untouched.statements.is_empty(), "{:?}", untouched.statements);
    let mut columns = drafts().await;
    let mut added = columns[1].clone();
    (added.id, added.name, added.original, added.original_position) = ("new:1".into(), "ADDED".into(), None, None);
    (added.data_type, added.default_value) = ("NUMBER(12,2)".into(), "7".into());
    added.comment = "it's new".into();
    let of = |name: &str| columns.iter().position(|column| column.name == name).expect("column");
    let (code, old, b) = (of("CODE"), of("OLD"), of("B"));
    columns[code].data_type = "VARCHAR2(20 CHAR)".into();
    columns[code].is_nullable = true;
    columns[old].marked_for_drop = true;
    columns[b].name = "B2".into();
    columns.push(added);
    plan(columns, vec![], vec![]).await;
    let now = structure().await.columns;
    let names: Vec<_> = now.iter().map(|column| column.name.as_str()).collect();
    assert_eq!(names, ["ID", "A", "B2", "CODE", "ADDED"]);
    assert!(now[3].is_nullable && now[3].data_type.ends_with("(20 CHAR)"), "{:?}", now[3]);
    assert_eq!(now[4].comment.as_deref(), Some("it's new"));
    assert_eq!(site.one(&format!("SELECT ADDED FROM {table}")).await, "7");

    // An index and a foreign key over two columns.
    let index_name = site.announce("INDEX", "IX").await;
    let key_name = site.name("FK");
    let mut key = foreign_key_groups(&[dbx_core::db::ForeignKeyInfo {
        name: key_name.clone(),
        column: "A".into(),
        ref_schema: Some(site.schema.clone()),
        ref_table: parent.clone(),
        ref_column: "A".into(),
        on_update: None,
        on_delete: Some("CASCADE".into()),
    }])
    .remove(0);
    (key.column, key.ref_column, key.original) = ("A, B2".into(), "A, B".into(), None);
    let index = planned_index("new".into(), index_name.clone(), "CODE, A", true);
    plan(vec![], vec![index], vec![key]).await;
    site.confirm("INDEX", &index_name).await;
    let now = structure().await;
    let index = now.indexes.iter().find(|index| index.name == index_name).expect("the index");
    assert!(index.is_unique && index.columns == ["CODE", "A"], "{index:?}");
    let keys = foreign_key_groups(&now.foreign_keys);
    assert_eq!(keys.len(), 1, "{keys:?}");
    assert_eq!((keys[0].name.as_str(), keys[0].column.as_str()), (key_name.as_str(), "A, B2"));
    assert_eq!(keys[0].on_delete, "CASCADE");
    // The suggestions of a query read the keys of the whole schema at once.
    let started = Instant::now();
    let (state, id) = (&site.state, &site.cfg.id);
    let of_schema =
        dbx_core::schema::list_foreign_keys_for_database_core(state, id, &site.database, &site.schema).await;
    let of_schema = of_schema.expect("the keys of the schema");
    println!("the keys of {} tables in {} ms", of_schema.len(), started.elapsed().as_millis());
    let at_once = foreign_key_groups(&of_schema[&table]);
    assert_eq!(at_once.len(), 1);
    assert_eq!((&at_once[0].name, &at_once[0].column), (&keys[0].name, &keys[0].column));
    assert_eq!((&at_once[0].ref_table, &at_once[0].ref_column), (&keys[0].ref_table, &keys[0].ref_column));
    assert!(site.refused(&format!("UPDATE {table} SET A = 5, B2 = 5")).await.contains("COIM_TEST"), "no such parent");

    // A check: added, changed under its name, and dropped.
    let check_name = site.name("CK");
    let check = async |from: Option<&str>, to: Option<&str>| {
        let condition =
            |text| CheckConstraintDraft { name: check_name.clone(), condition: parse_check_condition(text) };
        let change = CheckConstraintChange { original: from.map(String::from), target: to.map(condition) };
        let sql = build_check_constraint_change_sql(DatabaseType::Tibero, &site.schema, &table, &change);
        site.apply(sql.expect("planned")).await;
    };
    check(None, Some("ADDED > 0")).await;
    site.refused(&format!("UPDATE {table} SET ADDED = -1")).await;
    check(Some(&check_name), Some("ADDED > -5")).await;
    site.run(&format!("UPDATE {table} SET ADDED = -1")).await;
    let checks = structure().await.constraints;
    let listed: Vec<_> = checks.iter().filter(|check| check.name == check_name).collect();
    assert!(listed.len() == 1 && listed[0].definition.contains("-5"), "{checks:?}");
    check(Some(&check_name), None).await;
    site.run(&format!("UPDATE {table} SET ADDED = -9")).await;

    // The index and the key go away. The table of the same names in the catalog stays.
    let index = IndexDraft::drop_existing(index);
    let mut key = keys[0].clone();
    key.marked_for_drop = true;
    plan(vec![], vec![index], vec![key]).await;
    let now = structure().await;
    assert!(now.indexes.iter().all(|index| index.name != index_name) && now.foreign_keys.is_empty(), "both are gone");
    assert_eq!(site.one(&format!("SELECT COUNT(*) FROM {table}")).await, "1");
}

async fn objects(site: Arc<Site>) {
    let columns = "(ID NUMBER(5) PRIMARY KEY, LABEL VARCHAR2(20) NOT NULL)";
    let table = site.create("TABLE", "OBJ", &format!("CREATE TABLE $ {columns}")).await;
    site.run(&format!("INSERT INTO {table} VALUES (1, 'one'); INSERT INTO {table} VALUES (2, 'two')")).await;
    let view = site.create("VIEW", "VW", &format!("CREATE VIEW $ AS SELECT ID FROM {table} WHERE ID > 1")).await;
    let sequence = site.create("SEQUENCE", "SEQ", "CREATE SEQUENCE $ START WITH 7 INCREMENT BY 2").await;
    let body = format!("AS\nBEGIN\n  DELETE FROM {table} WHERE ID = P;\nEND;\n/");
    let procedure = site.create("PROCEDURE", "PROC", &format!("CREATE PROCEDURE $ (P IN NUMBER) {body}")).await;
    let body =
        format!("BEGIN\n  :NEW.LABEL := UPPER(:NEW.LABEL);\n  :NEW.ID := NVL(:NEW.ID, {sequence}.NEXTVAL);\nEND;\n/");
    let trigger = format!("CREATE TRIGGER $ BEFORE INSERT ON {table} FOR EACH ROW\n{body}");
    let trigger = site.create("TRIGGER", "TRG", &trigger).await;
    site.run(&format!("INSERT INTO {table} (LABEL) VALUES ('seven'); BEGIN {procedure}(1); END;")).await;
    let all = site.seen(&format!("SELECT ID, LABEL FROM {table} ORDER BY ID")).await;
    assert_eq!(all.concat(), ["2", "two", "7", "SEVEN"]);

    // What the application shows of them.
    let place = || (site.state.clone(), site.cfg.id.clone(), site.database.clone(), site.schema.clone());
    let (state, id, database, schema) = place();
    let listed = thoptera_desktop::app::list_objects(state, id, database, schema).await.expect("objects");
    for name in [&table, &view, &sequence, &procedure, &trigger] {
        assert_eq!(listed.iter().filter(|object| object.name == *name).count(), 1, "{name} is listed once");
    }
    let (state, id, database, schema) = place();
    let structure = load_table_structure(state, id, database, schema, table.clone()).await.expect("structure");
    assert!(structure.problems.is_empty(), "{:?}", structure.problems);
    assert!(structure.triggers.iter().any(|found| found.name == trigger), "{:?}", structure.triggers);
    assert!(structure.ddl.contains(&table), "{}", structure.ddl);

    let item = |name: &str, kind: &str| ObjectDetailItem {
        name: name.into(),
        schema: site.schema.clone(),
        kind_label: kind.into(),
        icon: if kind == "Procedure" { NavIconKind::ObjFunction } else { NavIconKind::ObjTable },
        comment: String::new(),
        detail_sql_or_meta: String::new(),
    };
    let change = async |items: Vec<(ObjectDetailItem, String)>| {
        let statements = items.iter().map(|(item, sql)| ObjectStatement::new(DatabaseType::Tibero, item, sql.clone()));
        let (state, id, database, _) = place();
        let done = change_objects(state, id, database, statements.collect()).await;
        assert!(done.is_ok(), "{items:?}: {done:?}");
    };
    let db = DatabaseType::Tibero;

    // A copy, a new name, no rows, and gone.
    let copy = site.announce("TABLE", "COPY").await;
    let schema = Some(site.schema.clone());
    let (state, _, database, _) = place();
    let done = duplicate_table(state, site.cfg.clone(), database, schema, table.clone(), copy.clone(), true).await;
    assert_eq!(done, Ok(()));
    site.confirm("TABLE", &copy).await;
    assert_eq!(site.seen(&format!("SELECT ID, LABEL FROM {copy} ORDER BY ID")).await.concat(), all.concat());
    site.refused(&format!("INSERT INTO {copy} VALUES (2, 'x')")).await;
    let renamed = site.announce("TABLE", "NAMED").await;
    let of_copy = item(&copy, "Table");
    let sql = rename_object_sql(db, &of_copy, &renamed).expect("rename");
    change(vec![(of_copy, sql)]).await;
    site.confirm("TABLE", &renamed).await;
    assert_eq!(site.find(&copy).await, Ok(None));
    assert_eq!(site.one(&format!("SELECT COUNT(*) FROM {renamed}")).await, "2");
    let named = item(&renamed, "Table");
    change(vec![(named.clone(), empty_table_sql(db, &named).expect("empty"))]).await;
    assert_eq!(site.one(&format!("SELECT COUNT(*) FROM {renamed}")).await, "0");
    assert_eq!(site.one(&format!("SELECT COUNT(*) FROM {table}")).await, "2", "the original keeps its rows");
    let gone = [named, item(&view, "View"), item(&procedure, "Procedure")];
    change(gone.map(|item| (item.clone(), drop_object_sql(db, &item).expect("drop"))).to_vec()).await;
    for name in [&renamed, &view, &procedure] {
        assert_eq!(site.find(name).await, Ok(None), "{name} is gone");
    }
    assert!(site.find(&table).await.is_ok_and(|found| found.is_some()));
}

async fn csv(site: Arc<Site>) {
    let table = site.announce("TABLE", "CSV").await;
    let first = site.dir.join("first.csv");
    let text = "\u{feff}ID,AMOUNT,ZIP,DUE,NOTE\n1,1234567890123456.78,00731,2024-02-29,\"two\nlines, \"\"q\"\" \\ 'x' 東京\"\n2,,40115,,\n";
    std::fs::write(&first, text).expect("write");
    let plan = plan_import(site.state.clone(), site.end(), table.clone(), first).await.expect("plan");
    assert!(!plan.table_exists);
    let ddl = plan.create_table_sql().expect("ddl").expect("a new table");
    assert!(ddl.contains(&site.schema), "the table is created in the chosen schema");
    let done = run_import(site.state.clone(), plan).await.unwrap_or_else(|error| panic!("{ddl}\n{error}"));
    site.confirm("TABLE", &table).await;
    assert_eq!(done.rows_imported, 2);
    let rows = format!("SELECT ID, TO_CHAR(AMOUNT), ZIP, TO_CHAR(DUE, 'YYYY-MM-DD'), NOTE FROM {table} ORDER BY ID");
    let expected = [
        ["1", "1234567890123456.78", "00731", "2024-02-29", "two\nlines, \"q\" \\ 'x' 東京"],
        ["2", "null", "40115", "null", "null"],
    ];
    assert_eq!(site.seen(&rows).await, expected.map(|row| row.map(String::from).to_vec()), "{ddl}");

    let second = site.dir.join("second.csv");
    let many: String = (3..=1500).map(|id| format!("{id:05},{id},x\n")).collect();
    std::fs::write(&second, format!("zip,Id,Unknown\n{many}")).expect("write");
    let plan = plan_import(site.state.clone(), site.end(), table.clone(), second).await.expect("plan");
    assert!(plan.table_exists);
    assert_eq!(run_import(site.state.clone(), plan).await.expect("append").rows_imported, 1498);
    let sum = format!("SELECT COUNT(*), SUM(ID), MIN(TO_CHAR(ZIP)) FROM {table}");
    assert_eq!(site.seen(&sum).await.concat(), ["1500", "1125750", "00003"]);

    let out = site.dir.join("out.csv");
    let (state, id, database) = (site.state.clone(), site.cfg.id.clone(), site.database.clone());
    let done = export_table_csv(state, id, database, Some(site.schema.clone()), table.clone(), out.clone()).await;
    assert_eq!(done, Ok(1500));
    let written = std::fs::read_to_string(out).expect("read");
    for part in ["1234567890123456.78", "00731", "\"two\nlines, \"\"q\"\" \\ 'x' 東京\"", "01500"] {
        assert!(written.contains(part), "{part} is missing:\n{}", &written[..300]);
    }
}

/// More rows than one page go out through one cursor, and come back the same.
async fn files(site: Arc<Site>) {
    let columns = "(ID NUMBER PRIMARY KEY, PRICE NUMBER, NOTE VARCHAR2(200), DAY DATE, MOMENT TIMESTAMP(6))";
    let source = site.create("TABLE", "OUT", &format!("CREATE TABLE $ {columns}")).await;
    let target = site.create("TABLE", "BACK", &format!("CREATE TABLE $ {columns}")).await;
    site.run(&format!(
        "INSERT INTO {source} SELECT LEVEL, LEVEL + 0.0000000001, 'row ' || LEVEL, DATE '2024-02-29', NULL \
         FROM DUAL CONNECT BY LEVEL <= 5000; \
         INSERT INTO {source} VALUES (9007199254740993, {AMOUNT}, 'a;b, \"c\" | ''d'' 東京', NULL, \
         TIMESTAMP '2026-12-31 23:59:59.123456')"
    ))
    .await;
    let sums = async |table: &str| {
        let sql = format!(
            "SELECT COUNT(*), TO_CHAR(SUM(ID)), TO_CHAR(SUM(PRICE)), COUNT(DISTINCT NOTE), \
             TO_CHAR(MIN(DAY), 'YYYY-MM-DD HH24:MI:SS'), COUNT(DAY), TO_CHAR(MAX(MOMENT), 'YYYY-MM-DD HH24:MI:SS.FF6') \
             FROM {table}"
        );
        site.seen(&sql).await.concat()
    };
    let expected = sums(&source).await;
    assert_eq!(expected[0], "5001");
    let read = |filter: &str| {
        let (cfg, schema) = (site.cfg.clone(), site.schema.clone());
        Statement::table(cfg, site.database.clone(), schema, &source, filter)
    };
    for format in [FileFormat::Csv, FileFormat::JsonLines, FileFormat::Xlsx] {
        let path = site.dir.join(format!("all.{}", format.extension()));
        let options = ExportOptions { format, null_text: "\\N".into(), ..Default::default() };
        let rows = Rows::Statement(Box::new(read("")));
        let done = export_rows(site.state.clone(), rows, options, path.clone(), |_| {}, CancellationToken::new()).await;
        assert_eq!(done.expect("export").rows, 5001);
        let settings = ImportSettings { replace: true, ..Default::default() };
        let plan =
            plan_import_with(site.state.clone(), site.end(), target.clone(), path, settings).await.expect("plan").0;
        assert!(plan.table_exists);
        let done = run_import(site.state.clone(), plan).await.unwrap_or_else(|error| panic!("{format:?}: {error}"));
        assert_eq!(done.rows_imported, 5001);
        assert_eq!(sums(&target).await, expected, "{format:?}");
    }
    let some = Rows::Statement(Box::new(read("ID <= 2 -- the first").with_columns(&["NOTE".into(), "ID".into()])));
    let path = site.dir.join("some.csv");
    let done =
        export_rows(site.state.clone(), some, Default::default(), path.clone(), |_| {}, CancellationToken::new());
    assert_eq!(done.await.expect("export").rows, 2);
    let mut lines: Vec<_> = std::fs::read_to_string(path).expect("read").lines().map(str::to_string).collect();
    lines.sort();
    assert_eq!(lines, ["NOTE,ID", "row 1,1", "row 2,2"]);
}

async fn sql_file(site: Arc<Site>) {
    let columns = "(ID NUMBER PRIMARY KEY, AMOUNT NUMBER(38,10), LABEL VARCHAR2(400), D DATE, TS TIMESTAMP(6), NOTE CLOB, DATA BLOB)";
    let table = site.create("TABLE", "DUMP", &format!("CREATE TABLE $ {columns}")).await;
    let view = site.create("VIEW", "DVW", &format!("CREATE VIEW $ AS SELECT ID FROM {table}")).await;
    let index = site.create("INDEX", "DIX", &format!("CREATE INDEX $ ON {table} (LABEL)")).await;
    let sequence = site.create("SEQUENCE", "DSQ", "CREATE SEQUENCE $ START WITH 5").await;
    let row = |id: i64| {
        let note = json!("n\\'\n;".repeat(3_000));
        let (d, ts) = (json!("2024-02-29 13:14:15"), json!("2024-02-29 13:14:15.123456"));
        vec![json!(id), json!(AMOUNT), json!(TEXT), d, ts, note, json!(format!("0x{}", "00ff10ab".repeat(1_500)))]
    };
    let empty = [vec![json!(2)], vec![Value::Null; 6]].concat();
    assert_eq!(site.save(&table, |o| o.new_rows = vec![row(1), empty]).await.map(drop), Ok(()));
    let rows = format!(
        "SELECT ID, TO_CHAR(AMOUNT), LABEL, TO_CHAR(D, 'YYYY-MM-DD HH24:MI:SS'), TO_CHAR(TS, 'YYYY-MM-DD HH24:MI:SS.FF6'), \
         DBMS_LOB.GETLENGTH(NOTE), TO_CHAR(DBMS_LOB.SUBSTR(NOTE, 50, 14951)), DBMS_LOB.GETLENGTH(DATA), \
         RAWTOHEX(DBMS_LOB.SUBSTR(DATA, 4, 5997)) FROM {table} ORDER BY ID"
    );
    let before = site.seen(&rows).await;

    // Only the objects of this check are exported.
    let file = site.dir.join("dump.sql");
    let picked = [("TABLE", &table), ("VIEW", &view), ("SEQUENCE", &sequence)];
    let request = json!({
        "exportId": "x", "connectionId": site.cfg.id, "database": site.database, "schema": site.schema,
        "filePath": file, "includeStructure": true, "includeData": true, "includeObjects": true,
        "failOnError": true, "batchSize": 100,
        "selectedObjects": picked.map(|(kind, name)| json!({ "objectType": kind, "name": name })),
    });
    let request = serde_json::from_value(request).expect("request");
    dbx_core::database_export::export_database_sql_core(&site.state, &request, |_| {}).await.expect("export");
    let dump = std::fs::read_to_string(&file).expect("read");
    for name in [&table, &view, &index, &sequence] {
        assert!(dump.contains(name), "{name} is not in the file");
    }

    for (kind, name) in [("VIEW", &view), ("SEQUENCE", &sequence), ("TABLE", &table)] {
        site.run(&format!("DROP {kind} {name}{}", if kind == "TABLE" { " PURGE" } else { "" })).await;
    }
    for (kind, suffix) in [("TABLE", "DUMP"), ("VIEW", "DVW"), ("INDEX", "DIX"), ("SEQUENCE", "DSQ")] {
        site.announce(kind, suffix).await;
    }
    let (state, id, database) = (site.state.clone(), site.cfg.id.clone(), site.database.clone());
    let schema = Some(site.schema.clone());
    let done = import_sql_file(state, id, database, schema, file, CancellationToken::new()).await;
    let short: String = dump.chars().take(1_500).collect();
    assert!(done.is_ok(), "{done:?}\n{short}");
    for (kind, name) in [("TABLE", &table), ("VIEW", &view), ("INDEX", &index), ("SEQUENCE", &sequence)] {
        site.confirm(kind, name).await;
    }
    assert_eq!(site.seen(&rows).await, before);
    assert_eq!(site.one(&format!("SELECT COUNT(*) FROM {view}")).await, "2");
}

async fn postgres(site: Arc<Site>) {
    let bin = find_postgres_bin().expect("PostgreSQL server binaries (set THOPTERA_TEST_PG_BIN)");
    let data = site.dir.join("pgdata");
    let run = |program: &str, args: &[&str]| {
        let done = Command::new(bin.join(program)).arg("-D").arg(&data).args(args).stdout(Stdio::null()).status();
        assert!(done.is_ok_and(|status| status.success()), "{program}");
    };
    run("initdb", &["-U", "postgres", "-A", "trust", "--encoding=UTF8", "--no-sync"]);
    let port = reserve_free_port();
    let (log, options) = (site.dir.join("pg.log"), format!("-p {port} -k {} -F", site.dir.display()));
    run("pg_ctl", &["-l", &log.to_string_lossy(), "-o", &options, "start"]);
    let pg_ctl = bin.join("pg_ctl");
    let _server = PgGuard { pg_ctl: &pg_ctl, data_dir: &data };
    wait_for_tcp(port, "PostgreSQL");
    let mut cfg = default_connection_config(DatabaseType::Postgres, "PostgreSQL");
    (cfg.host, cfg.port, cfg.username) = ("127.0.0.1".into(), port, "postgres".into());
    cfg.database = Some("postgres".into());
    connect_connection(site.state.clone(), cfg.clone()).await.expect("connect");
    run_all(&site.state, &cfg, "postgres", "CREATE SCHEMA back").await;
    let columns = "id bigint PRIMARY KEY, amount numeric(38,10), label varchar(200) NOT NULL, note text, day date, \
                   at timestamp(6), flag boolean, data bytea, ratio double precision";
    let values = "decode('00ff10', 'hex')";
    let text = "convert_from(decode('$', 'hex'), 'UTF8')";
    there_and_back(
        &site,
        &cfg,
        "postgres",
        ["public", "back"],
        "\"",
        "PG",
        columns,
        values,
        text,
        "encode(data, 'hex')",
    )
    .await;
}

async fn mariadb(site: Arc<Site>) {
    let dir = site.dir.join("maria");
    std::fs::create_dir(&dir).expect("directory");
    let (_server, port) = tokio::task::spawn_blocking(move || start_mariadb(&dir, "", &[])).await.expect("MariaDB");
    let mut cfg = default_connection_config(DatabaseType::Mysql, "MariaDB");
    (cfg.host, cfg.port) = ("127.0.0.1".into(), port);
    (cfg.username, cfg.password) = ("app".into(), "synthetic".into());
    cfg.database = Some("shop".into());
    connect_connection(site.state.clone(), cfg.clone()).await.expect("connect");
    run_all(&site.state, &cfg, "shop", "CREATE DATABASE back").await;
    let columns = "id bigint PRIMARY KEY AUTO_INCREMENT, amount decimal(38,10), label varchar(200) NOT NULL, note longtext, day date, \
                   at datetime(6), flag boolean, data longblob, ratio double";
    there_and_back(
        &site,
        &cfg,
        "shop",
        ["shop", "back"],
        "`",
        "MY",
        columns,
        "X'00ff10'",
        "CONVERT(X'$' USING utf8mb4)",
        "LOWER(HEX(data))",
    )
    .await;
}

/// Copies a table to Tibero, looks at it there, copies it back to an empty place, and compares.
#[allow(clippy::too_many_arguments)]
async fn there_and_back(
    site: &Site,
    cfg: &ConnectionConfig,
    database: &str,
    places: [&str; 2],
    quote: &str,
    suffix: &str,
    columns: &str,
    bytes: &str,
    text: &str,
    hex: &str,
) {
    let columns_are_numbered = columns.contains("AUTO_INCREMENT");
    let table = site.announce("TABLE", suffix).await;
    let named = |place: &str| format!("{quote}{place}{quote}.{quote}{table}{quote}");
    let label: String = TEXT.bytes().map(|byte| format!("{byte:02x}")).collect();
    let label = text.replace('$', &label);
    let ts = "'2024-02-29 13:14:15.123456'";
    let mut script = format!("CREATE TABLE {} ({columns});\n", named(places[0]));
    script += &format!(
        "INSERT INTO {} VALUES (9223372036854775807, {AMOUNT}, {label}, {label}, '2024-02-29', {ts}, true, {bytes}, 0.1);\n",
        named(places[0])
    );
    script += &format!(
        "INSERT INTO {} VALUES (-9223372036854775808, NULL, '-', NULL, NULL, NULL, NULL, NULL, NULL);\n",
        named(places[0])
    );
    let many: Vec<_> = (1..=2500).map(|id| format!("({id}, {id}.5, 'row {id}')")).collect();
    script += &format!("INSERT INTO {} (id, amount, label) VALUES {};", named(places[0]), many.join(","));
    assert_eq!(failed_statement(&run_all(&site.state, cfg, database, &script).await), None);

    let place = |place: &str| match cfg.db_type {
        DatabaseType::Postgres => {
            TransferEndpoint { connection_id: cfg.id.clone(), database: database.into(), schema: place.into() }
        }
        _ => TransferEndpoint { connection_id: cfg.id.clone(), database: place.into(), schema: String::new() },
    };
    let copy = async |from: TransferEndpoint, to: TransferEndpoint, replace: bool| {
        run_database_transfer(site.state.clone(), from, to, vec![table.clone()], replace, HashMap::new()).await
    };
    let done = copy(place(places[0]), site.end(), false).await;
    if site.find(&table).await.is_ok_and(|found| found.is_some()) {
        site.confirm("TABLE", &table).await;
    }
    assert_eq!(done.map(|done| done.rows_transferred), Ok(2502));

    let found = site.seen(&format!("SELECT * FROM {table} WHERE ROWNUM = 1")).await;
    assert_eq!(found[0].len(), 9);
    let (state, id) = (site.state.clone(), site.cfg.id.clone());
    let columns =
        get_columns(state, id, site.database.clone(), site.schema.clone(), table.clone()).await.expect("columns");
    let types: Vec<_> = columns.iter().map(|column| format!("{} {}", column.name, column.data_type)).collect();
    println!("      {suffix}: {}", types.join(", "));
    let c: Vec<_> = columns.iter().map(|column| format!("\"{}\"", column.name)).collect();
    let row = format!(
        "SELECT TO_CHAR({}), TO_CHAR({}), {}, TO_CHAR({}), TO_CHAR({}, 'YYYY-MM-DD'), \
         TO_CHAR({}, 'YYYY-MM-DD HH24:MI:SS.FF6'), {}, RAWTOHEX(DBMS_LOB.SUBSTR({}, 9, 1)) \
         FROM {table} WHERE {} > 9000",
        c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7], c[0]
    );
    let row = site.seen(&row).await.remove(0);
    let expected = ["9223372036854775807", AMOUNT, TEXT, TEXT, "2024-02-29", "2024-02-29 13:14:15.123456"];
    assert_eq!(row[..6], expected);
    assert!(["1", "true"].contains(&row[6].to_lowercase().as_str()), "{}", row[6]);
    assert_eq!(row[7], "00FF10");
    assert!(columns[0].is_primary_key && !columns[2].is_nullable, "{types:?}");

    // Replacing must not leave rows of the first copy.
    assert_eq!(copy(place(places[0]), site.end(), true).await.map(|done| done.rows_transferred), Ok(2502));
    assert_eq!(site.one(&format!("SELECT COUNT(*) FROM {table}")).await, "2502");

    assert_eq!(copy(site.end(), place(places[1]), false).await.map(|done| done.rows_transferred), Ok(2502));
    let texts = "CAST(id AS CHAR(30)), CAST(amount AS CHAR(60)), label, note, CAST(at AS CHAR(40))";
    let rows = async |place: &str| {
        let sql = format!("SELECT {texts}, {hex} FROM {} ORDER BY id", named(place));
        let read = run_all(&site.state, cfg, database, &sql).await;
        assert_eq!(failed_statement(&read), None);
        let rows: Vec<Vec<_>> = read[0].result.rows.iter().map(|row| row.iter().map(cell_text).collect()).collect();
        rows
    };
    // Tibero has no type for a date without a time, and none for a boolean: the kinds differ, the values do not.
    let (sent, back) = (rows(places[0]).await, rows(places[1]).await);
    let same = |row: &Vec<String>| row.iter().map(|cell| exact(cell)).collect::<Vec<_>>();
    assert_eq!(sent.len(), back.len());
    for (sent, back) in sent.iter().zip(&back) {
        assert_eq!(same(sent), same(back));
    }

    // A numbered column goes on after the numbers that were copied.
    if columns_are_numbered {
        site.run(&format!("INSERT INTO {table} ({}) VALUES ('next')", c[2])).await;
        let next = format!("SELECT TO_CHAR({}) FROM {table} WHERE {} = 'next'", c[0], c[2]);
        assert_eq!(site.one(&next).await, "9223372036854775808");
    }
}

/// `1.50` and `1.5` are the same number.
fn exact(cell: &str) -> String {
    let cell = cell.trim();
    let number = cell.contains('.') && cell.chars().all(|c| c.is_ascii_digit() || "-.".contains(c));
    if number { cell.trim_end_matches('0').trim_end_matches('.').into() } else { cell.into() }
}

async fn schemas(site: Arc<Site>) {
    let table = site.create("TABLE", "HOME", "CREATE TABLE $ (ID NUMBER)").await;
    let all = list_schemas(site.state.clone(), site.cfg.id.clone(), site.database.clone()).await;
    let all = all.unwrap_or_else(|_| panic!("schemas"));
    let other = all.into_iter().find(|name| *name != site.schema && !name.starts_with("PUBLIC")).unwrap();
    let run = async |schema: &str, sql: String| {
        let (state, id, database) = (site.state.clone(), site.cfg.id.clone(), site.database.clone());
        execute_multi_sql(state, id, database, Some(schema.into()), sql, None, CancellationToken::new())
            .await
            .and_then(|done| failed_statement(&done).map_or(Ok(done), |(_, failure)| Err(failure)))
    };
    // A name without a schema belongs to the chosen one. In another schema it must fail, not reach this table.
    let insert = format!("INSERT INTO {table} VALUES (1)");
    for _ in 0..3 {
        assert!(run(&other, insert.clone()).await.is_err(), "a table of another schema");
        assert!(run(&site.schema, insert.clone()).await.is_ok());
    }
    let current = "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM DUAL";
    let at_once = (0..12).map(|n| if n % 2 == 0 { &site.schema } else { &other });
    let run = &run;
    let at_once = at_once.map(|schema| async move { (run(schema, current.into()).await, schema) });
    for (read, schema) in futures::future::join_all(at_once).await {
        assert!(read.is_ok_and(|read| cell_text(&read[0].result.rows[0][0]) == *schema), "a query in its schema");
    }
    let (state, id, database) = (site.state.clone(), site.cfg.id.clone(), site.database.clone());
    let tx = begin_manual_tx(state.clone(), id, database.clone(), Some(other.clone())).await.expect("begin");
    let done = execute_in_manual_tx(state.clone(), tx.clone(), database, Some(other.clone()), insert.clone()).await;
    assert!(done.is_err() || done.is_ok_and(|done| failed_statement(&done).is_some()), "a transaction elsewhere");
    assert!(rollback_manual_tx(state, tx).await.is_err(), "the refused statement already ended it");
    site.run(&insert).await;
    assert_eq!(site.one(&format!("SELECT COUNT(*) FROM {table}")).await, "4", "only what was sent to this schema");

    // The catalog of the other schema does not know the table either, and a grid of it can change nothing.
    let (state, id, database) = (site.state.clone(), site.cfg.id.clone(), site.database.clone());
    let columns = get_columns(state, id, database, other.clone(), table.clone()).await;
    assert!(columns.is_err() || columns.is_ok_and(|columns| columns.is_empty()), "columns of another schema");
    let saved =
        save_grid(&site.state, &site.cfg, &site.database, &other, &table, |o| o.new_rows = vec![vec![json!(9)]]);
    assert!(saved.await.is_err(), "a grid of another schema");
    assert_eq!(site.one(&format!("SELECT COUNT(*) FROM {table}")).await, "4");
}

async fn lost_connection(site: Arc<Site>) {
    let table = site.create("TABLE", "LOST", "CREATE TABLE $ (ID NUMBER PRIMARY KEY, N NUMBER)").await;
    site.run(&format!("INSERT INTO {table} VALUES (1, 0)")).await;
    let network = async |cut: bool| {
        site.cut.store(cut, Ordering::Relaxed);
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    let begin = async |cfg: &ConnectionConfig| {
        begin_manual_tx(site.state.clone(), cfg.id.clone(), site.database.clone(), None).await.expect("begin")
    };
    let within = async |tx: &String, sql: String| {
        execute_in_manual_tx(site.state.clone(), tx.clone(), site.database.clone(), None, sql).await
    };

    // The network goes away before COMMIT is sent.
    let tx = begin(&site.cfg).await;
    within(&tx, format!("INSERT INTO {table} VALUES (2, 0)")).await.expect("insert");
    network(true).await;
    let committed = commit_manual_tx(site.state.clone(), tx).await;
    assert!(committed.is_err(), "a commit that did not arrive is not a success");
    network(false).await;
    site.run("SELECT 1 FROM DUAL").await;
    assert_eq!(site.one(&format!("SELECT COUNT(*) FROM {table}")).await, "1");

    // The network goes away while the server works: the row is held by the other connection.
    let holder = begin(&site.reader).await;
    within(&holder, format!("UPDATE {table} SET N = N WHERE ID = 1")).await.expect("lock");
    let waiting = {
        let (site, sql) = (site.clone(), format!("UPDATE {table} SET N = N + 1 WHERE ID = 1"));
        tokio::spawn(async move { refusal(&site.state, &site.cfg, &site.database, &sql).await })
    };
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!waiting.is_finished(), "the statement waits for the lock");
    network(true).await;
    network(false).await;
    let refused = tokio::time::timeout(Duration::from_secs(60), waiting).await.expect("in time").expect("task");
    println!("      the user reads: {}", refused.expect("a lost statement is an error"));
    rollback_manual_tx(site.state.clone(), holder).await.expect("release");
    tokio::time::sleep(Duration::from_secs(3)).await;
    let n = site.one(&format!("SELECT N FROM {table} WHERE ID = 1")).await;
    assert!(n == "0" || n == "1", "sent once, so never applied twice: {n}");
    println!("      after the connection was lost the server had applied it {n} times");
    site.run(&format!("UPDATE {table} SET N = 5 WHERE ID = 1")).await;
    assert_eq!(site.one(&format!("SELECT N FROM {table} WHERE ID = 1")).await, "5", "works again");
}
