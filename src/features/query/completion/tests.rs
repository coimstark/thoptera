use dbx_types::models::connection::DatabaseType::{self, *};

use super::*;

/// Two schemas with a few tables. Everything was read before.
fn catalog(home: &str) -> Catalog {
    let objects = |names: &[(&str, &str)]| {
        let object = |(name, kind): &(&str, &str)| NamedObject {
            name: name.to_string(),
            kind: kind.to_string(),
            comment: String::new(),
        };
        names.iter().map(object).collect::<Vec<_>>()
    };
    let columns = |names: &[(&str, &str)]| {
        let column = |(name, kind): &(&str, &str)| NamedColumn {
            name: name.to_string(),
            kind: kind.to_string(),
            primary: *name == "id",
            ..NamedColumn::default()
        };
        names.iter().map(column).collect::<Vec<_>>()
    };
    let mut catalog = Catalog { known: true, home: home.into(), ..Catalog::default() };
    catalog.schemas = vec![home.into(), "stock".into()];
    catalog.objects = HashMap::from([
        (
            home.into(),
            objects(&[
                ("orders", "BASE TABLE"),
                ("products", "BASE TABLE"),
                ("Big Sale", "BASE TABLE"),
                ("order_totals", "VIEW"),
                ("order_price", "FUNCTION"),
            ]),
        ),
        ("stock".into(), objects(&[("shelves", "BASE TABLE")])),
    ]);
    let key = |schema: &str, table: &str| (schema.to_string(), table.to_string());
    catalog.columns = HashMap::from([
        (key(home, "orders"), columns(&[("id", "int"), ("product_id", "int"), ("placed_on", "date")])),
        (key(home, "products"), columns(&[("id", "int"), ("price", "numeric"), ("Größe", "text")])),
        (key("stock", "shelves"), columns(&[("height", "int")])),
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

fn key(name: &str, column: &str, table: &str, ref_column: &str) -> ForeignKeyInfo {
    let (on_update, on_delete, ref_schema) = Default::default();
    let (name, column) = (name.into(), column.into());
    ForeignKeyInfo {
        name,
        column,
        ref_schema,
        ref_table: table.into(),
        ref_column: ref_column.into(),
        on_update,
        on_delete,
    }
}

/// The shop, whose orders refer to its products.
fn linked() -> Catalog {
    let mut catalog = catalog("shop");
    let orders = ("shop".to_string(), "orders".to_string());
    catalog.keys = HashMap::from([(orders, vec![key("orders_product", "product_id", "products", "id")])]);
    catalog.asked.insert(Need::Keys { schema: "shop".into() });
    catalog
}

fn first_of(db_type: DatabaseType, catalog: Catalog, marked: &str) -> (String, String) {
    let item =
        answer(db_type, catalog, marked).1.items.into_iter().next().unwrap_or_else(|| panic!("{marked}: nothing"));
    (item.label, item.detail.unwrap_or_default())
}

#[test]
fn a_foreign_key_gives_the_condition_of_a_join() {
    let known = |label: &str| (label.to_string(), "foreign key".to_string());
    // In both directions, with the names that the statement uses.
    for (marked, condition) in [
        ("SELECT * FROM orders JOIN products ON |", "products.id = orders.product_id"),
        ("SELECT * FROM products p JOIN orders o ON |", "o.product_id = p.id"),
        ("SELECT * FROM products p JOIN orders o ON prod|", "o.product_id = p.id"),
        ("SELECT * FROM orders o LEFT JOIN |", "products ON products.id = o.product_id"),
        ("SELECT * FROM products p JOIN |", "orders ON orders.product_id = p.id"),
    ] {
        assert_eq!(first_of(Mysql, linked(), marked), known(condition), "{marked}");
    }
    // Who types the name gets the table alone first.
    assert_eq!(first_of(Mysql, linked(), "SELECT * FROM orders o JOIN pr|").0, "products");
    let columns = answer(Mysql, linked(), "SELECT o.product_id| FROM orders o").1;
    assert!(columns.items.is_empty());
    let (_, detail) = first_of(Mysql, linked(), "SELECT o.product| FROM orders o");
    assert_eq!(detail, "FK int");
}

#[test]
fn a_key_of_two_columns_is_one_condition() {
    let mut catalog = linked();
    let orders = ("shop".to_string(), "orders".to_string());
    let keys = vec![key("both", "product_id", "products", "id"), key("both", "placed_on", "products", "price")];
    catalog.keys.insert(orders, keys);
    let (label, _) = first_of(Mysql, catalog, "SELECT * FROM orders o JOIN products p ON |");
    assert_eq!(label, "p.id = o.product_id AND p.price = o.placed_on");
}

#[test]
fn a_guess_is_called_a_guess() {
    let marked = "SELECT * FROM orders o JOIN products p ON |";
    let guess = ("p.id = o.product_id".to_string(), "guess by name".to_string());
    assert_eq!(first_of(Mysql, catalog("shop"), marked), guess);
    // Nothing is made up where not even the names fit.
    let labels = labels("SELECT * FROM shop.orders o JOIN stock.shelves s ON |");
    assert!(!labels.iter().any(|label| label.contains(" = ")), "{labels:?}");
}

#[test]
fn a_space_before_a_name_opens_the_list_and_enter_stays_a_new_line() {
    for marked in [
        "SELECT * FROM |",
        "SELECT * FROM orders o JOIN |",
        "UPDATE |",
        "INSERT INTO |",
        "SELECT * FROM orders WHERE |",
        "SELECT * FROM orders ORDER BY |",
        "UPDATE products SET |",
    ] {
        let answer = answer(Mysql, linked(), marked).1;
        assert!(answer.unasked && !answer.items.is_empty(), "{marked}");
        let kinds = [Some(CompletionItemKind::KEYWORD), Some(CompletionItemKind::FUNCTION)];
        assert!(!answer.items.iter().any(|item| kinds.contains(&item.kind)), "{marked}: only names");
    }
    // Between words, after a value and at the start nobody waits for a name.
    for marked in ["SELECT * FROM |orders", "SELECT |", "SELECT * |", "SELECT * FROM orders |", "SELECT 1; |", "|"] {
        assert!(labels(marked).is_empty(), "{marked}: {:?}", labels(marked));
    }
    assert!(!answer(Mysql, linked(), "SELECT * FROM or|").1.unasked, "a typed word is completed with Enter");
}

#[test]
fn one_slip_is_forgiven() {
    for (marked, label) in [
        ("SELCET|", "SELECT"),
        ("SELECT * FORM|", "FROM"),
        ("SELECT * FROM prodcuts|", "products"),
        ("SELECT * FROM prduct|", "products"),
        ("SELECT * FROM ordwrs|", "orders"),
        ("SELECT * FROM orders WHERE plaaced|", "placed_on"),
    ] {
        let answer = answer(Mysql, catalog("shop"), marked).1;
        assert!(answer.items.iter().any(|item| item.label == label), "{marked}: {label}");
        // It may have been right: Enter does not correct it unasked, except where letters in order fit.
        assert!(answer.unasked || marked.contains("prduct"), "{marked}");
    }
    assert!(labels("SELECT * FROM customers|").is_empty(), "another word is no slip");
}

#[test]
fn templates_are_made_for_the_language_and_the_table() {
    let has = |db_type, marked: &str, label: &str| labels_on(db_type, marked).iter().any(|l| l == label);
    assert!(has(Mysql, "del|", "DELETE some rows"));
    assert_eq!(labels("sel|")[0], "SELECT", "the keyword stays first");
    assert!(accept("sel|", "SELECT a page of rows").ends_with("ORDER BY column\nLIMIT 100 OFFSET 0;"));
    assert!(accept_on(Tibero, "sel|", "SELECT a page of rows").contains("ROWNUM <= 100"));
    assert!(accept_on(SqlServer, "sel|", "SELECT a page of rows").contains("OFFSET 0 ROWS FETCH NEXT 100 ROWS ONLY"));
    assert!(accept_on(Tibero, "cre|", "CREATE TABLE with a key").contains("VARCHAR2(100)"));
    assert!(!has(Hive, "cre|", "CREATE TABLE with a key"), "no template where it was not checked");
    // From the real columns and the real key.
    assert_eq!(accept("prod|", "products: select rows"), "SELECT id, price, `Größe`\nFROM products\nWHERE condition;");
    assert_eq!(accept("prod|", "products: delete a row"), "DELETE FROM products\nWHERE id = id;");
    assert_eq!(accept("prod|", "products: update a row"), "UPDATE products\nSET price = value\nWHERE id = id;");
    assert!(!has(Mysql, "order_t|", "order_totals: insert a row"), "a view is only read");
    assert!(!has(Mysql, "SELECT * FROM prod|", "products: select rows"), "only where a statement starts");
}

#[test]
fn no_template_changes_every_row() {
    for db_type in [Postgres, Mysql, Sqlite, SqlServer, Tibero, DuckDb] {
        let mut all = templates::general(db_type);
        let columns = &catalog("shop").columns[&("shop".to_string(), "products".to_string())];
        all.extend(templates::of_table(db_type, "products", true, columns));
        for template in all {
            let (text, fields) = parse_template(&template.body);
            assert!(!text.contains("${") && fields.len() > 1, "{}: {text}", template.label);
            let changes = text.starts_with("UPDATE") || text.starts_with("DELETE");
            assert!(!changes || text.contains("WHERE"), "{}: {text}", template.label);
        }
        // Without a key nothing names one row.
        let keyless: Vec<_> = columns.iter().map(|c| NamedColumn { primary: false, ..c.clone() }).collect();
        let labels: Vec<_> = templates::of_table(db_type, "t", true, &keyless).into_iter().map(|t| t.label).collect();
        assert_eq!(labels, ["t: select rows", "t: insert a row"]);
    }
}

#[test]
fn fields_follow_what_is_written_in_them() {
    let (text, ranges) = parse_template("UPDATE ${table} SET ${a} = ${b};");
    assert_eq!(text, "UPDATE table SET a = b;");
    let mut fields = Fields::new(ranges, 10);
    assert_eq!((fields.current(), fields.progress()), (17..22, (1, 3)));
    assert!(fields.follow(-2, 20), "`cat` instead of `table`");
    assert_eq!(fields.step(true), Some(25..26));
    assert!(!fields.follow(1, 3), "written elsewhere");
    assert_eq!(fields.step(false), Some(17..20));
    assert_eq!(fields.step(false), None);
    fields.step(true);
    fields.step(true);
    assert!(fields.step(true) == Some(31..31) && fields.is_done(), "behind the end of the template");
    assert_eq!(parse_template("SELECT '${'"), ("SELECT '${'".into(), Vec::new()), "not a field");
}

#[test]
fn names_of_select_can_be_used_where_the_database_allows_it() {
    let has = |db_type, marked| labels_on(db_type, marked).iter().any(|l| l == "total");
    assert!(has(Tibero, "SELECT count(*) AS total FROM orders ORDER BY to|"));
    assert!(has(Mysql, "SELECT count(*) AS total FROM orders GROUP BY to|"));
    assert!(!has(Tibero, "SELECT count(*) AS total FROM orders GROUP BY to|"));
    assert!(!has(Mysql, "SELECT count(*) AS total FROM orders WHERE to|"));
}

#[test]
fn what_is_suggested_is_explained() {
    let about = |db_type, catalog: Catalog, marked: &str, label: &str| {
        let items = answer(db_type, catalog, marked).1.items;
        let item = items.into_iter().find(|item| item.label == label).expect(label);
        match item.documentation {
            Some(Documentation::MarkupContent(text)) => text.value,
            other => panic!("{label}: {other:?}"),
        }
    };
    assert!(about(Mysql, linked(), "SELECT * FROM a le|", "LEFT JOIN").contains("Keeps every row of the first table"));
    let count = about(Mysql, linked(), "SELECT cou|", "COUNT");
    assert!(count.starts_with("**COUNT\\(expression\\)** Counts rows"), "{count}");
    let column = about(Mysql, linked(), "SELECT product| FROM orders", "product_id");
    assert!(column.contains("Foreign key to products.id"), "{column}");
    // Whatever a comment holds, it stays text.
    let mut catalog = linked();
    catalog.objects.get_mut("shop").expect("objects")[0].comment = "![x](http://a.b/c) *now*".into();
    let table = about(Mysql, catalog, "SELECT * FROM ord|", "orders");
    assert!(table.contains(r"\!\[x\]\(http:\//a\.b/c\) \*now\*") || table.contains(r"\!\[x\]\("), "{table}");
}

#[test]
fn the_guide_tells_what_comes_next() {
    let guide = |db_type, marked: &str| {
        let cursor = marked.find('|').expect("a cursor");
        let provider = SqlCompletionProvider::new(db_type, Rc::default(), |_, _, _| {});
        provider.guide(&Rope::from(marked.replacen('|', "", 1).as_str()), cursor)
    };
    let next = |marked| match guide(Mysql, marked) {
        Guide::Next(text) => text,
        other => panic!("{marked}: {other:?}"),
    };
    assert_eq!(guide(Mysql, "  |"), Guide::Empty);
    assert!(next("SELECT * FROM orders |").starts_with("WHERE"));
    assert!(next("SELECT * FROM orders JOIN products |").starts_with("ON"));
    assert!(next("SELECT * FROM orders WHERE id |").contains("LIKE"));
    assert!(next("SELECT * FROM orders WHERE id = 1 |").starts_with("AND"));
    assert!(next("UPDATE products |").starts_with("SET"));
    assert_eq!(next("DELETE FROM products |"), "WHERE");
    assert!(next("SELECT * FROM orders ORDER BY id |").starts_with("ASC"));
    let Guide::Next(tibero) = guide(Tibero, "SELECT * FROM orders |") else { panic!("nothing") };
    assert!(!tibero.contains("LIMIT"), "a word that Tibero does not know");
    let call = |marked| match guide(Mysql, marked) {
        Guide::Call { name, current, .. } => (name, current),
        other => panic!("{marked}: {other:?}"),
    };
    assert_eq!(call("SELECT round(price, |"), ("ROUND".into(), 1));
    assert_eq!(call("SELECT round((price + |"), ("ROUND".into(), 0));
    assert_eq!(call("SELECT concat(a, 'x, y', b, |"), ("CONCAT".into(), 1), "the last one repeats");
    assert!(matches!(guide(Mysql, "SELECT round(price, 1) |"), Guide::Next(_)));
}

/// `catalog` as Oracle and Tibero keep names that were written without quotes.
fn upper() -> Catalog {
    let mut catalog = linked();
    let up = |name: &str| name.to_uppercase();
    for object in catalog.objects.values_mut().flatten() {
        object.name = up(&object.name);
    }
    for column in catalog.columns.values_mut().flatten() {
        column.name = up(&column.name);
    }
    for key in catalog.keys.values_mut().flatten() {
        (key.column, key.ref_table, key.ref_column) = (up(&key.column), up(&key.ref_table), up(&key.ref_column));
    }
    catalog.columns = catalog.columns.into_iter().map(|((s, t), c)| ((s, up(&t)), c)).collect();
    catalog.keys = catalog.keys.into_iter().map(|((s, t), k)| ((s, up(&t)), k)).collect();
    catalog
}

/// Statements that people write and that are easily misread, on the databases that know them.
#[test]
fn columns_come_from_what_the_cursor_can_reach() {
    let mut wrong = Vec::new();
    for (db_type, marked, there, not_there) in [
        // A query of its own does not see what stands around it.
        (Postgres, "WITH t AS (SELECT p| FROM products) SELECT * FROM t JOIN orders", "price", "placed_on"),
        (Postgres, "SELECT * FROM orders o JOIN (SELECT p| FROM products) x ON true", "price", "placed_on"),
        (Postgres, "SELECT * FROM orders o JOIN LATERAL (SELECT p| FROM products) x ON true", "placed_on", ""),
        (Postgres, "SELECT * FROM orders o WHERE id IN (SELECT p| FROM products)", "placed_on", ""),
        // Queries with names, wherever they stand.
        (Postgres, "WITH t AS MATERIALIZED (SELECT price FROM products) SELECT t.| FROM t", "price", ""),
        (Postgres, "WITH t AS NOT MATERIALIZED (SELECT price FROM products) SELECT t.| FROM t", "price", ""),
        (Postgres, "INSERT INTO orders WITH t AS (SELECT price FROM products) SELECT t.| FROM t", "price", ""),
        (Postgres, "CREATE VIEW v AS WITH t AS (SELECT price FROM products) SELECT t.| FROM t", "price", ""),
        (Postgres, "EXPLAIN WITH t AS (SELECT price FROM products) SELECT t.| FROM t", "price", ""),
        (Postgres, "SELECT * FROM (WITH t AS (SELECT price FROM products) SELECT t.| FROM t) x", "price", ""),
        // Names given to columns behind a query.
        (Postgres, "SELECT v.| FROM (VALUES (1, 2)) AS v (first, second)", "second", ""),
        (Postgres, "SELECT x.| FROM (SELECT id, price FROM products) x (a, b)", "b", "price"),
        // Joins in parentheses and joins with other words.
        (Postgres, "SELECT p| FROM (orders o JOIN products p ON o.product_id = p.id)", "placed_on", ""),
        (Postgres, "SELECT * FROM (orders o JOIN products p ON o.|)", "placed_on", "price"),
        (Mysql, "SELECT * FROM orders o STRAIGHT_JOIN products p ON p.|", "price", "placed_on"),
        (SqlServer, "SELECT * FROM orders o CROSS APPLY (SELECT p| FROM products) x", "placed_on", ""),
        (SqlServer, "SELECT x.| FROM orders o OUTER APPLY (SELECT price FROM products) x", "price", ""),
        // `FROM` that reads from no table.
        (Postgres, "SELECT EXTRACT(YEAR FROM pl|) FROM orders", "placed_on", ""),
        (Postgres, "SELECT id IS DISTINCT FROM pl| FROM orders", "placed_on", ""),
        // Changes.
        (Postgres, "MERGE INTO orders o USING products p ON o.|", "placed_on", "price"),
        (Postgres, "DELETE FROM orders o USING products p WHERE p.|", "price", "placed_on"),
        (
            Postgres,
            "INSERT INTO orders (id) VALUES (1) ON CONFLICT (id) DO UPDATE SET id = excluded.|",
            "placed_on",
            "price",
        ),
        (Sqlite, "INSERT INTO orders (id) VALUES (1) ON CONFLICT (id) DO UPDATE SET pl|", "placed_on", ""),
        (Postgres, "UPDATE orders SET placed_on = now() RETURNING pl|", "placed_on", ""),
        // Windows and groups.
        (Postgres, "SELECT sum(id) OVER w FROM orders WINDOW w AS (PARTITION BY pl|)", "placed_on", ""),
        (Postgres, "SELECT sum(id) FILTER (WHERE pl|) FROM orders", "placed_on", ""),
        (Postgres, "SELECT 1 FROM orders GROUP BY GROUPING SETS ((pl|), ())", "placed_on", ""),
        (Postgres, "SELECT ARRAY[o.id, o.|] FROM orders o", "placed_on", ""),
        // Text that holds a quote.
        (Tibero, "SELECT q'[it's]', pl| FROM orders", "placed_on", ""),
        (Postgres, "SELECT $$it's$$, pl| FROM orders", "placed_on", ""),
    ] {
        let seen = labels_on(db_type, marked);
        let has = |label: &str| seen.iter().any(|l| l == label);
        if !has(there) || has(not_there) {
            wrong.push(format!("{db_type:?} {marked}\n    wants {there:?} without {not_there:?}: {seen:?}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// What is accepted has to run: a database can take a name for another one if it is quoted.
#[test]
fn what_is_accepted_is_right_for_the_database() {
    let mut wrong = Vec::new();
    for (db_type, catalog, marked, label, text) in [
        (Tibero, upper(), "SELECT * FROM orders o JOIN products p ON |", "p.ID = o.PRODUCT_ID", "p.ID = o.PRODUCT_ID"),
        (
            Tibero,
            upper(),
            "SELECT * FROM orders o JOIN |",
            "PRODUCTS ON PRODUCTS.ID = o.PRODUCT_ID",
            "PRODUCTS ON PRODUCTS.ID = o.PRODUCT_ID",
        ),
        (Tibero, upper(), "SELECT i| FROM orders o JOIN products p", "p.ID", "SELECT p.ID FROM"),
        (Tibero, upper(), "SELECT * FROM orders purchases WHERE pur|", "purchases", "WHERE purchases"),
        (Tibero, upper(), "SELECT i| FROM orders \"o\" JOIN products p", "o.ID", "SELECT \"o\".ID FROM"),
        (
            Postgres,
            linked(),
            "SELECT * FROM orders O JOIN products P ON |",
            "P.id = O.product_id",
            "P.id = O.product_id",
        ),
        (Postgres, linked(), "SELECT i| FROM orders \"O\" JOIN products p", "O.id", "SELECT \"O\".id FROM"),
        // Both tables have it, and here it stands for both.
        (Postgres, linked(), "SELECT * FROM orders JOIN products USING (i|)", "id", "USING (id)"),
        // On the left of `=` a table is not allowed.
        (Postgres, linked(), "UPDATE orders SET i| FROM products", "id", "SET id FROM"),
        (Postgres, linked(), "UPDATE orders SET placed_on = now(), i| FROM products", "id", "now(), id FROM"),
        (Mysql, linked(), "UPDATE orders o JOIN products p ON p.id = o.id SET i|", "o.id", "SET o.id"),
    ] {
        let (rope, answer) = answer(db_type, catalog, marked);
        let Some(item) = answer.items.iter().find(|item| item.label == label) else {
            wrong.push(format!(
                "{db_type:?} {marked}: no {label:?} in {:?}",
                answer.items.iter().map(|i| &i.label).take(12).collect::<Vec<_>>()
            ));
            continue;
        };
        let Some(CompletionTextEdit::Edit(edit)) = &item.text_edit else { panic!("no range") };
        let mut whole = rope.to_string();
        let range = rope.position_to_offset(&edit.range.start)..rope.position_to_offset(&edit.range.end);
        whole.replace_range(range, &edit.new_text);
        if !whole.contains(text) {
            wrong.push(format!("{db_type:?} {marked}: {whole:?} without {text:?}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn a_list_of_columns_is_written_when_it_is_certain() {
    let on_request = |db_type, catalog: Catalog, marked: &str| {
        let cursor = marked.find('|').expect("a cursor");
        let text = Rope::from(marked.replacen('|', "", 1).as_str());
        let provider = SqlCompletionProvider::new(db_type, Rc::new(RefCell::new(catalog)), |_, _, _| {});
        let first = provider
            .answer(&text, cursor, true)
            .items
            .into_iter()
            .find(|i| i.kind == Some(CompletionItemKind::REFERENCE));
        first.map(|item| {
            let Some(CompletionTextEdit::Edit(edit)) = &item.text_edit else { panic!("no range") };
            let range = text.position_to_offset(&edit.range.start)..text.position_to_offset(&edit.range.end);
            let mut text = text.to_string();
            text.replace_range(range, &edit.new_text);
            text
        })
    };
    let mut wrong = Vec::new();
    for (db_type, catalog, marked, wanted) in [
        (Mysql, linked(), "SELECT *| FROM orders", Some("SELECT id, product_id, placed_on FROM orders")),
        (Mysql, linked(), "SELECT o.*| FROM orders o", Some("SELECT o.id, o.product_id, o.placed_on FROM orders o")),
        (Tibero, upper(), "SELECT o.*| FROM orders o", Some("SELECT o.ID, o.PRODUCT_ID, o.PLACED_ON FROM orders o")),
        (
            Mysql,
            linked(),
            "SELECT *| FROM orders o, products p",
            Some("SELECT o.id, o.product_id, o.placed_on, p.id, p.price, p.`Größe` FROM orders o, products p"),
        ),
        (
            Tibero,
            upper(),
            "SELECT *| FROM (SELECT id AS a, price b FROM products)",
            Some("SELECT a, b FROM (SELECT id AS a, price b FROM products)"),
        ),
        // A table that is not known, a multiplication and COUNT(*) stay as they are.
        (Mysql, linked(), "SELECT *| FROM orders, elsewhere", None),
        (Mysql, linked(), "SELECT id *| FROM orders", None),
        (Mysql, linked(), "SELECT count(*|) FROM orders", None),
        (
            Mysql,
            linked(),
            "SELECT id, placed_on, count(*) n FROM orders GROUP BY |",
            Some("SELECT id, placed_on, count(*) n FROM orders GROUP BY id, placed_on"),
        ),
        (
            Tibero,
            upper(),
            "SELECT o.id AS x, UPPER(o.placed_on) y, 1, SUM(id) FROM orders o GROUP BY |",
            Some("SELECT o.id AS x, UPPER(o.placed_on) y, 1, SUM(id) FROM orders o GROUP BY o.id, UPPER(o.placed_on)"),
        ),
        // One column is found without help. The rest is not certain.
        (Mysql, linked(), "SELECT id, count(*) FROM orders GROUP BY |", None),
        (Mysql, linked(), "SELECT id, placed_on, own_total(id) FROM orders GROUP BY |", None),
        (Mysql, linked(), "SELECT id, placed_on, sum(id) OVER (PARTITION BY id) FROM orders GROUP BY |", None),
        (Mysql, linked(), "SELECT id + sum(id), placed_on, product_id FROM orders GROUP BY |", None),
        (Mysql, linked(), "SELECT *, count(*) FROM orders GROUP BY |", None),
        (Mysql, linked(), "INSERT INTO orders (|)", Some("INSERT INTO orders (id, product_id, placed_on)")),
        (Tibero, upper(), "INSERT INTO orders (|", Some("INSERT INTO orders (ID, PRODUCT_ID, PLACED_ON")),
        (Mysql, linked(), "INSERT INTO orders (id, |)", None),
        (Mysql, linked(), "INSERT INTO orders (id) VALUES (|)", None),
    ] {
        let got = on_request(db_type, catalog, marked);
        if got.as_deref() != wanted {
            wrong.push(format!("{db_type:?} {marked}\n    wants {wanted:?}\n    got   {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    // A parenthesis opens the list by itself where only columns can stand.
    let list = answer(Mysql, linked(), "INSERT INTO orders (|)").1;
    assert!(list.unasked && list.items.iter().any(|i| i.label == "placed_on"));
    let list = answer(Mysql, linked(), "SELECT * FROM orders JOIN products USING (|)").1;
    assert_eq!(list.items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["id"]);
    assert!(labels("SELECT upper(|)").is_empty());
    let there = labels("INSERT INTO orders (id, p|)");
    assert!(there.iter().any(|l| l == "placed_on") && !there.iter().any(|l| l == "id"), "{there:?}");
}

/// What a server does not know is found by `tests/support/suggestions.rs`, which asks it.
#[test]
fn functions_of_another_server_are_left_out() {
    let on = |mariadb| {
        let catalog = Catalog { mariadb, ..catalog("shop") };
        answer(Mysql, catalog, "SELECT regexp_l|").1.items.iter().any(|item| item.label == "REGEXP_LIKE")
    };
    assert!(on(false) && !on(true));
    assert!(!functions_of(Sqlite, false).contains(&"GREATEST") && functions_of(Postgres, false).contains(&"GREATEST"));
    assert!(!functions_of(Tibero, false).contains(&"CEILING") && functions_of(Tibero, false).contains(&"CEIL"));
    assert!(!labels_on(Sqlite, "trun|").iter().any(|l| l == "TRUNCATE"));
}

/// What is said about a text, with what is marked, and the first fix.
fn problems_on(db_type: DatabaseType, text: &str) -> Vec<(String, String, String)> {
    let known = Rc::new(RefCell::new(catalog("shop")));
    let provider = SqlCompletionProvider::new(db_type, known, |_, _, _| {});
    let (findings, needs) = provider.findings(text, text.len() + 1);
    assert_eq!(needs, [], "everything is known: {text}");
    let fix = |f: &Finding| f.fixes.first().map(|fix| fix.text.clone()).unwrap_or_default();
    findings.iter().map(|f| (text[f.range.clone()].to_string(), f.message.clone(), fix(f))).collect()
}

fn marked_on(db_type: DatabaseType, text: &str) -> Vec<(String, String)> {
    problems_on(db_type, text).into_iter().map(|(marked, _, fix)| (marked, fix)).collect()
}

#[test]
fn says_what_the_database_does_not_have() {
    let one = |marked: &str, fix: &str| vec![(marked.to_string(), fix.to_string())];
    for db in [Postgres, Mysql, Sqlite, SqlServer, DuckDb] {
        assert_eq!(marked_on(db, "SELECT * FROM ordrs"), one("ordrs", "orders"), "{db:?}");
        assert_eq!(marked_on(db, "SELECT placed_no FROM orders"), one("placed_no", "placed_on"), "{db:?}");
        assert_eq!(marked_on(db, "SELECT o.prodct_id FROM orders o"), one("prodct_id", "product_id"), "{db:?}");
        assert_eq!(
            marked_on(db, "SELECT id FROM orders o JOIN products p ON p.id = o.product_id"),
            one("id", "o.id"),
            "{db:?}"
        );
        assert_eq!(marked_on(db, "UPDATE ordrs SET id = 1 WHERE id = 2"), one("ordrs", "orders"), "{db:?}");
        assert_eq!(marked_on(db, "SELECT id FROM orders WHERE placed_on = NULL"), one("= NULL", "IS NULL"), "{db:?}");
        assert_eq!(
            marked_on(db, "SELECT id FROM orders WHERE placed_on <> NULL"),
            one("<> NULL", "IS NOT NULL"),
            "{db:?}"
        );
    }
    assert_eq!(marked_on(Postgres, "SELECT height FROM shelves"), one("shelves", "stock.shelves"));
    assert_eq!(marked_on(Postgres, "SELECT 1;\nSELECT 'ä', pric FROM products"), one("pric", "price"));
    assert_eq!(marked_on(Postgres, "SELECT x.id FROM orders o"), one("x", ""));
    let found = problems_on(Postgres, "DELETE FROM orders");
    assert_eq!(found[0].1, "Without WHERE this changes every row of the table.");
}

#[test]
fn leaves_alone_what_is_right_or_not_certain() {
    let fine = [
        "SELECT o.id, p.price FROM orders o JOIN products p ON p.id = o.product_id WHERE o.placed_on IS NULL",
        "SELECT id FROM orders JOIN products USING (id)",
        "SELECT o.id, p.price FROM orders o JOIN products p ON p.id = o.product_id ORDER BY id",
        "SELECT count(*) AS n FROM orders GROUP BY product_id HAVING count(*) > 1 ORDER BY n",
        "WITH recent AS (SELECT id, placed_on AS day FROM orders) SELECT day, whatever FROM recent",
        "SELECT x.anything FROM (SELECT count(*) FROM orders) x",
        "SELECT o.id FROM orders o WHERE EXISTS (SELECT 1 FROM products p WHERE p.id = o.product_id AND price > 1)",
        "SELECT ctid, id FROM orders",
        "CREATE TABLE fresh (a int); SELECT a FROM fresh",
        "INSERT INTO orders (id, product_id) VALUES (1, 2)",
        "UPDATE orders SET placed_on = NULL WHERE id = 1",
        "SELECT * FROM pg_stat_activity",
        "SELECT * FROM elsewhere.things",
        "SELECT * FROM generate_series(1, 3) g",
        "SELECT id FROM orders WHERE id = :wanted",
        "this is no statement at all",
        "SELECT id, 'open (' FROM orders -- )",
    ];
    for text in fine {
        assert_eq!(problems_on(Postgres, text), [], "{text}");
    }
    assert_eq!(problems_on(Mysql, "SELECT id FROM orders WHERE id = \"wat\""), []);
    assert_eq!(problems_on(Tibero, "SELECT SYSDATE, ROWNUM FROM DUAL"), []);
}

#[test]
fn grouping_is_checked_where_it_is_strict() {
    let text = "SELECT product_id, placed_on, count(*) FROM orders GROUP BY product_id";
    assert_eq!(marked_on(SqlServer, text), [("placed_on".to_string(), String::new())]);
    assert_eq!(problems_on(Mysql, text), []);
}

#[test]
fn does_not_judge_the_word_that_is_typed() {
    let provider = SqlCompletionProvider::new(Postgres, Rc::new(RefCell::new(catalog("shop"))), |_, _, _| {});
    assert_eq!(provider.findings("SELECT * FROM ord", 17).0, []);
    assert_eq!(provider.findings("SELECT count(* FROM orders", 14).0, []);
    assert_eq!(provider.findings("SELECT * FROM ord", 3).0.len(), 1);
}

#[test]
fn a_word_has_a_meaning() {
    let meaning = |db, marked: &str| {
        let cursor = marked.find('|').expect("a cursor");
        let text = Rope::from(marked.replacen('|', "", 1).as_str());
        let provider = SqlCompletionProvider::new(db, Rc::new(RefCell::new(catalog("shop"))), |_, _, _| {});
        let found = provider.meaning(&text, cursor).0.map(|(_, meaning)| meaning);
        let about = found.as_ref().map(|meaning| provider.about(meaning));
        (found, about.unwrap_or_default())
    };
    for text in [
        "SELECT * FROM |orders",
        "SELECT * FROM ord|ers o",
        "SELECT * FROM shop.orders|",
        "SELECT |orders.id FROM orders",
    ] {
        let (found, about) = meaning(Postgres, text);
        assert!(
            matches!(&found, Some(Meaning::Object { schema, object }) if schema == "shop" && object.name == "orders"),
            "{text}: {found:?}"
        );
        assert!(about.contains("Columns: id"), "{about}");
    }
    for text in [
        "SELECT o.pla|ced_on FROM orders o",
        "SELECT id FROM orders WHERE |placed_on > 1",
        "UPDATE orders SET placed_on| = 1",
    ] {
        let (found, about) = meaning(Mysql, text);
        assert!(
            matches!(&found, Some(Meaning::Column { table: Some((_, table)), column, .. }) if table == "orders" && column.kind == "date"),
            "{text}: {found:?}"
        );
        assert!(about.contains("date"), "{about}");
    }
    let (found, about) = meaning(Postgres, "SELECT |o.id FROM orders o");
    assert!(matches!(found, Some(Meaning::Own { at, .. }) if at == (24..25)));
    assert_eq!(about, "o stands for orders here.");
    let (found, _) = meaning(Postgres, "WITH late AS (SELECT 1 AS n) SELECT n FROM la|te");
    assert!(matches!(found, Some(Meaning::Own { at, .. }) if at == (5..9)));
    let (found, about) = meaning(Postgres, "SELECT coal|esce(id, 1) FROM orders");
    assert!(matches!(found, Some(Meaning::Function(_))), "{found:?}");
    assert!(about.contains("COALESCE"), "{about}");
    let (found, _) = meaning(Postgres, "SELECT order_price|(id) FROM orders");
    assert!(matches!(found, Some(Meaning::Object { object, .. }) if object.kind == "FUNCTION"));
    assert!(meaning(Postgres, "SELECT 'ord|ers'").0.is_none());
}

#[test]
fn a_text_names_tables_and_routines() {
    let named = |text| {
        let one = |m: Mention| {
            format!("{}{}{}", m.schema.map(|s| s + ".").unwrap_or_default(), m.name, if m.called { "()" } else { "" })
        };
        mentions(text, Postgres).into_iter().map(one).collect::<Vec<_>>()
    };
    let text = "SELECT o.id, total(o.id) FROM shop.orders o, items i JOIN \"Big Sale\" s ON s.id = o.id -- FROM nothing\n WHERE x IN (SELECT y FROM late)";
    assert_eq!(named(text), ["total()", "shop.orders", "items", "Big Sale", "late"]);
    assert_eq!(
        named("BEGIN INSERT INTO log(a) VALUES (now()); CALL stock.refill; END"),
        ["log", "now()", "stock.refill()"]
    );
}
