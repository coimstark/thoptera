use dbx_types::models::connection::DatabaseType::{self, *};

use super::*;

/// Two schemas with a few tables. Everything was read before.
fn catalog(home: &str) -> Catalog {
    let pairs = |names: &[(&str, &str)]| names.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
    let mut catalog = Catalog { known: true, home: home.into(), ..Catalog::default() };
    catalog.schemas = vec![home.into(), "stock".into()];
    catalog.objects = HashMap::from([
        (
            home.into(),
            pairs(&[
                ("orders", "BASE TABLE"),
                ("products", "BASE TABLE"),
                ("Big Sale", "BASE TABLE"),
                ("order_totals", "VIEW"),
                ("order_price", "FUNCTION"),
            ]),
        ),
        ("stock".into(), pairs(&[("shelves", "BASE TABLE")])),
    ]);
    let key = |schema: &str, table: &str| (schema.to_string(), table.to_string());
    catalog.columns = HashMap::from([
        (key(home, "orders"), pairs(&[("id", "int"), ("product_id", "int"), ("placed_on", "date")])),
        (key(home, "products"), pairs(&[("id", "int"), ("price", "numeric"), ("Größe", "text")])),
        (key("stock", "shelves"), pairs(&[("height", "int")])),
    ]);
    let known = |schema: &str| Need::Objects { schema: schema.into() };
    catalog.asked = HashSet::from([Need::Schemas, known(home), known("stock")]);
    catalog.asked.extend(catalog.columns.keys().map(|(s, t)| Need::Columns { schema: s.clone(), table: t.clone() }));
    catalog
}

fn answer(db_type: DatabaseType, catalog: Catalog, marked: &str) -> (Rope, Answer) {
    let cursor = marked.find('|').expect("a cursor");
    let text = Rope::from(marked.replacen('|', "", 1).as_str());
    let provider = SqlCompletionProvider::new(db_type, Rc::new(RefCell::new(catalog)), |_, _, _| {});
    let answer = provider.answer(&text, cursor, false);
    (text, answer)
}

fn labels_on(db_type: DatabaseType, marked: &str) -> Vec<String> {
    answer(db_type, catalog("shop"), marked).1.items.into_iter().map(|item| item.label).collect()
}

fn labels(marked: &str) -> Vec<String> {
    labels_on(Mysql, marked)
}

/// The text after the suggestion `label` was accepted.
#[track_caller]
fn accept_on(db_type: DatabaseType, marked: &str, label: &str) -> String {
    let (text, answer) = answer(db_type, catalog("shop"), marked);
    let item = answer.items.iter().find(|item| item.label == label);
    let item = item.unwrap_or_else(|| {
        panic!("{marked}: no {label} among {:?}", answer.items.iter().map(|i| &i.label).collect::<Vec<_>>())
    });
    let Some(CompletionTextEdit::Edit(edit)) = &item.text_edit else { panic!("no range") };
    let (start, end) = (text.position_to_offset(&edit.range.start), text.position_to_offset(&edit.range.end));
    let mut text = text.to_string();
    text.replace_range(start..end, &edit.new_text);
    text
}

#[track_caller]
fn accept(marked: &str, label: &str) -> String {
    accept_on(Mysql, marked, label)
}

#[test]
fn a_suggestion_takes_the_place_of_the_whole_word() {
    assert_eq!(accept("sel|", "SELECT"), "SELECT");
    assert_eq!(accept("SELECT * fr|", "FROM"), "SELECT * FROM");
    assert_eq!(accept("SELECT * FROM o|ers", "orders"), "SELECT * FROM orders");
}

#[test]
fn keywords_of_several_words_use_what_is_there() {
    assert_eq!(accept("SELECT 1 FROM orders group b|", "GROUP BY"), "SELECT 1 FROM orders GROUP BY");
    assert_eq!(accept("SELECT 1 FROM orders gro| by id", "GROUP BY"), "SELECT 1 FROM orders GROUP BY id");
    assert_eq!(accept("SELECT 1 FROM orders LEFT j|", "LEFT JOIN"), "SELECT 1 FROM orders LEFT JOIN");
}

#[test]
fn the_place_decides_what_comes_first() {
    for (marked, first) in [
        ("s|", "SELECT"),
        ("SELECT * f|", "FROM"),
        ("SELECT * FROM or|", "orders"),
        ("SELECT * FROM orders WHERE pl|", "placed_on"),
        ("SELECT * FROM orders o WHERE o.id = 1 a|", "AND"),
        ("SELECT * FROM orders o JOIN pr|", "products"),
        ("SELECT * FROM orders, pr|", "products"),
        ("INSERT INTO or|", "orders"),
        ("INSERT INTO orders (pl|", "placed_on"),
        ("UPDATE pr|", "products"),
        ("UPDATE products SET pr|", "price"),
        ("SELECT pl| FROM orders", "placed_on"),
        ("SELECT * FROM orders; sel|", "SELECT"),
        ("SELECT * FROM st|", "stock"),
        ("SELECT (SELECT pr| FROM products) FROM orders", "price"),
        ("SELECT * FROM orders o WHERE EXISTS (SELECT 1 FROM products p WHERE pl|", "placed_on"),
        ("SELECT 1 FROM orders UNION SELECT pr| FROM products", "price"),
    ] {
        assert_eq!(labels(marked).first().map(String::as_str), Some(first), "{marked}: {:?}", labels(marked));
    }
    let seen = labels("SELECT 1 FROM orders UNION SELECT p| FROM products");
    assert!(!seen.iter().any(|l| l == "placed_on"), "columns of the other branch: {seen:?}");
}

#[test]
fn a_qualifier_limits_the_list_to_what_it_names() {
    let columns = ["id", "product_id", "placed_on"];
    assert_eq!(labels("SELECT o.| FROM orders o"), columns);
    assert_eq!(labels("SELECT * FROM orders WHERE orders.|"), columns);
    assert_eq!(labels("SELECT * FROM shop.orders AS x WHERE x.|"), columns);
    assert_eq!(labels("SELECT shop.orders.| FROM shop.orders"), columns);
    assert_eq!(labels("SELECT * FROM stock.|"), ["shelves"]);
    assert_eq!(labels("SELECT * FROM stock.shelves WHERE h|")[0], "height");
    assert_eq!(accept("SELECT o.pl| FROM orders o", "placed_on"), "SELECT o.placed_on FROM orders o");
    assert_eq!(accept("SELECT * FROM stock.she|", "shelves"), "SELECT * FROM stock.shelves");
    assert!(labels("SELECT nobody.| FROM orders o").is_empty());
}

#[test]
fn queries_with_names_have_columns() {
    assert_eq!(
        labels("WITH t AS (SELECT id, price AS amount FROM products) SELECT * FROM t WHERE t.|"),
        ["id", "amount"]
    );
    assert_eq!(labels("WITH t (a, b) AS (SELECT 1, 2) SELECT t.| FROM t"), ["a", "b"]);
    assert_eq!(labels("SELECT s.| FROM (SELECT * FROM products) s"), ["id", "price", "Größe"]);
    assert_eq!(labels("WITH totals AS (SELECT 1 AS a) SELECT * FROM to|")[0], "totals");
    // A query that names itself must not go on for ever.
    let _ = labels("WITH RECURSIVE t AS (SELECT * FROM t) SELECT t.| FROM t");
}

#[test]
fn a_column_of_two_tables_is_written_with_its_table() {
    let marked = "SELECT i| FROM orders o JOIN products p";
    assert_eq!(accept(marked, "p.id"), "SELECT p.id FROM orders o JOIN products p");
}

#[test]
fn names_are_quoted_as_the_database_needs_it() {
    assert_eq!(accept_on(Postgres, "SELECT gr| FROM products", "Größe"), "SELECT \"Größe\" FROM products");
    assert_eq!(accept_on(Mysql, "SELECT * FROM bi|", "Big Sale"), "SELECT * FROM `Big Sale`");
    assert_eq!(accept_on(SqlServer, "SELECT * FROM bi|", "Big Sale"), "SELECT * FROM [Big Sale]");
    // These turn a name without quotes into upper case.
    assert_eq!(accept_on(Tibero, "SELECT * FROM or|", "orders"), "SELECT * FROM \"orders\"");
    // The user has opened the quotes, with or without the closing one.
    assert_eq!(accept_on(Postgres, "SELECT * FROM \"or|", "orders"), "SELECT * FROM \"orders\"");
    assert_eq!(accept_on(Postgres, "SELECT * FROM \"or|\"", "orders"), "SELECT * FROM \"orders\"");
}

#[test]
fn nothing_is_suggested_in_text_comments_numbers_and_new_names() {
    for marked in [
        "SELECT 'sel|'",
        "SELECT 'it''s sel|",
        "-- sel|",
        "/* sel|",
        "SELECT 1.|",
        "SELECT 12|",
        "SELECT price AS pr|",
        "SELECT :pr|",
        "SELECT @pr|",
        "|",
        "SELECT |",
    ] {
        assert!(labels(marked).is_empty(), "{marked}: {:?}", labels(marked));
    }
    assert!(labels_on(Postgres, "SELECT '\\' sel|").iter().any(|l| l == "SELECT"), "a backslash is text there");
    assert!(labels_on(Mysql, "SELECT '\\' sel|").is_empty(), "and escapes the quote here");
}

/// `FROM boats b` and Enter: the name is what the person chose, not the beginning of `BY`.
#[test]
fn a_short_name_of_a_table_or_column_is_not_completed() {
    for marked in [
        "SELECT * FROM orders o|",
        "SELECT * FROM shop.orders b|",
        "SELECT * FROM orders o JOIN products p|",
        "SELECT * FROM orders cu|",
        "SELECT * FROM orders, products pr|",
        "SELECT * FROM (SELECT 1 FROM orders) s|",
        "SELECT count(*) n|",
        "SELECT sum(o.price) pri|",
        "SELECT o.price p|",
        "UPDATE products p|",
    ] {
        assert!(labels(marked).is_empty(), "{marked}: {:?}", labels(marked));
    }
    for (marked, first) in [
        ("SELECT * FROM orders wh|", "WHERE"),
        ("SELECT * FROM orders o w|", "WHERE"),
        ("SELECT * FROM orders le|", "LEFT JOIN"),
        ("UPDATE products se|", "SET"),
        ("SELECT count(*) fr|", "FROM"),
    ] {
        assert_eq!(labels(marked).first().map(String::as_str), Some(first), "{marked}: {:?}", labels(marked));
    }
}

#[test]
fn a_complete_word_leaves_enter_to_the_editor() {
    for marked in ["SELECT|", "select|", "SELECT * FROM orders|", "SELECT * FROM orders WHERE id|"] {
        assert!(labels(marked).is_empty(), "{marked}: {:?}", labels(marked));
    }
}

#[test]
fn each_database_has_its_own_language() {
    let has = |db_type, marked, label: &str| labels_on(db_type, marked).iter().any(|l| l == label);
    for (marked, label) in [
        ("SELECT sysd|", "SYSDATE"),
        ("SELECT * FROM du|", "DUAL"),
        ("SELECT aggr_|", "AGGR_CONCAT"),
        ("SELECT nv|", "NVL"),
        ("SELECT * FROM orders WHERE rown|", "ROWNUM"),
        ("SELECT 1 FROM dual con|", "CONNECT BY"),
    ] {
        assert!(has(Tibero, marked, label), "{marked}: {:?}", labels_on(Tibero, marked));
    }
    assert!(!has(Tibero, "SELECT * FROM orders lim|", "LIMIT"));
    assert!(!has(SqlServer, "SELECT * FROM orders lim|", "LIMIT"));
    assert!(has(SqlServer, "SELECT to|", "TOP") && has(SqlServer, "SELECT getd|", "GETDATE"));
    assert!(has(Postgres, "SELECT * FROM orders lim|", "LIMIT") && has(Postgres, "SELECT 1 WHERE a il|", "ILIKE"));
    assert!(!has(Postgres, "SELECT sysd|", "SYSDATE"));
    assert!(has(Mysql, "SELECT ifn|", "IFNULL"));
    assert_eq!(accept_on(Postgres, "SELECT now|", "NOW"), "SELECT NOW()", "complete, yet without parentheses");
}

#[test]
fn only_what_the_statement_names_is_read() {
    let mut known = catalog("shop");
    known.columns.clear();
    known.asked.retain(|need| !matches!(need, Need::Columns { .. }));
    let needs = |marked| answer(Mysql, known.clone(), marked).1.needs;
    let columns = |table: &str| Need::Columns { schema: "shop".into(), table: table.into() };
    assert_eq!(needs("SELECT p| FROM ORDERS"), [columns("orders")]);
    assert_eq!(needs("SELECT p|"), []);
    assert_eq!(answer(Mysql, Catalog::default(), "sel|").1.needs, [Need::Schemas]);
    assert_eq!(answer(Mysql, Catalog::default(), "sel|").1.items[0].label, "SELECT", "keywords wait for nothing");
}

#[test]
fn a_change_of_the_structure_is_noticed() {
    assert!(changes_structure("select 1; -- x\n create table t (a int)", Postgres));
    assert!(!changes_structure("select 'create'; update t set drop_it = 1", Postgres));
}

/// Texts put together at random must neither end the app nor give a range outside the text.
#[test]
fn any_text_is_survived() {
    let parts = [
        "SELECT", "FROM", "orders", "o", ".", ",", "(", ")", "'", "\"", "`", "[", "]", "--", "/*", "*/", "\n", " ",
        " ", "ß", "日本", "🏕", "\\", ";", "$$", "WITH", "AS", "UNION", "GROUP", "BY", "1", "1e5", ":", "@", "#", "*",
        "id", "JOIN",
    ];
    let mut random = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = |end: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random % end as u64) as usize
    };
    for _ in 0..4000 {
        let text: String = (0..next(24)).map(|_| parts[next(parts.len())]).collect();
        let cursors: Vec<usize> = (0..=text.len()).filter(|at| text.is_char_boundary(*at)).collect();
        let cursor = cursors[next(cursors.len())];
        let db_type = [Postgres, Mysql, SqlServer, Tibero, Sqlite][next(5)];
        let marked = format!("{}|{}", &text[..cursor], &text[cursor..]);
        let (rope, answer) = answer(db_type, catalog("shop"), &marked);
        for item in answer.items {
            let Some(CompletionTextEdit::Edit(edit)) = item.text_edit else { panic!("no range") };
            let (start, end) = (rope.position_to_offset(&edit.range.start), rope.position_to_offset(&edit.range.end));
            assert!(start <= cursor && cursor <= end && end <= text.len(), "{marked}: {start}..{end}");
        }
    }
}
