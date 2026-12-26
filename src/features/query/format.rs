use dbx_sql::sql::split_sql_statements_for_database;
use dbx_types::models::connection::DatabaseType;

/// Returns the SQL statement under `cursor_offset` using DBX's dialect-aware splitter.
/// Falls back to the first non-empty statement or full buffer if the cursor sits past the end.
pub fn extract_statement_at_cursor(sql: &str, cursor_offset: usize, db_type: DatabaseType) -> String {
    let stmts = split_sql_statements_for_database(sql, db_type);
    if stmts.is_empty() {
        return sql.trim().to_string();
    }
    if stmts.len() == 1 {
        return stmts[0].trim().to_string();
    }

    let mut search_from = 0usize;
    for stmt in &stmts {
        let trimmed = stmt.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rel) = sql[search_from..].find(trimmed) {
            let start = search_from + rel;
            let end = start + trimmed.len();
            let stmt_end = sql[end..].find(';').map(|semi| end + semi + 1).unwrap_or(end);
            if cursor_offset <= stmt_end {
                return trimmed.to_string();
            }
            search_from = stmt_end.min(sql.len());
        }
    }

    stmts.last().map(|s| s.trim().to_string()).unwrap_or_default()
}

/// Deterministic, dialect-aware SQL formatter that preserves string literals,
/// quoted identifiers, and comments while aligning major SQL clauses cleanly.
pub fn format_sql(sql: &str, db_type: DatabaseType) -> String {
    let tokens = tokenize_sql(sql);
    if tokens.is_empty() {
        return String::new();
    }

    let mut out = String::with_capacity(sql.len() + 32);
    let mut in_select_list = false;
    let mut paren_depth = 0usize;
    let mut prev_was_newline = true;
    let mut i = 0usize;

    while i < tokens.len() {
        let tok = &tokens[i];
        match tok {
            SqlTok::Comment(c) => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(c.trim_end());
                out.push('\n');
                prev_was_newline = true;
                i += 1;
                continue;
            }
            SqlTok::Punct(';') => {
                trim_trailing_space(&mut out);
                out.push(';');
                out.push('\n');
                in_select_list = false;
                paren_depth = 0;
                prev_was_newline = true;
                i += 1;
                continue;
            }
            SqlTok::Punct('(') => {
                if !prev_was_newline && !out.ends_with(['(', ' ', '\n']) {
                    // keep function call attached: COUNT(x)
                }
                out.push('(');
                paren_depth += 1;
                prev_was_newline = false;
                i += 1;
                continue;
            }
            SqlTok::Punct(')') => {
                trim_trailing_space(&mut out);
                out.push(')');
                paren_depth = paren_depth.saturating_sub(1);
                prev_was_newline = false;
                i += 1;
                continue;
            }
            SqlTok::Punct(',') => {
                trim_trailing_space(&mut out);
                out.push(',');
                if in_select_list && paren_depth == 0 {
                    out.push_str("\n    ");
                    prev_was_newline = true;
                } else {
                    out.push(' ');
                    prev_was_newline = false;
                }
                i += 1;
                continue;
            }
            SqlTok::Punct('.') => {
                trim_trailing_space(&mut out);
                out.push('.');
                prev_was_newline = false;
                i += 1;
                continue;
            }
            SqlTok::Word(w) if paren_depth == 0 => {
                let upper = w.to_ascii_uppercase();
                let next_upper = next_word_upper(&tokens, i + 1);

                // Two-word clauses
                let two_word = next_upper.as_deref().and_then(|n| match (upper.as_str(), n) {
                    ("LEFT", "JOIN")
                    | ("RIGHT", "JOIN")
                    | ("INNER", "JOIN")
                    | ("FULL", "JOIN")
                    | ("CROSS", "JOIN")
                    | ("LEFT", "OUTER")
                    | ("RIGHT", "OUTER")
                    | ("GROUP", "BY")
                    | ("ORDER", "BY")
                    | ("UNION", "ALL")
                    | ("INSERT", "INTO")
                    | ("DELETE", "FROM") => Some(format!("{upper} {n}")),
                    _ => None,
                });

                if let Some(clause) = two_word {
                    in_select_list = false;
                    ensure_line_break(&mut out);
                    out.push_str(&clause);
                    out.push(' ');
                    prev_was_newline = false;
                    i += 2;
                    continue;
                }

                match upper.as_str() {
                    "SELECT" => {
                        ensure_line_break(&mut out);
                        out.push_str("SELECT\n    ");
                        in_select_list = true;
                        prev_was_newline = true;
                        i += 1;
                        continue;
                    }
                    "FROM" | "WHERE" | "HAVING" | "LIMIT" | "OFFSET" | "RETURNING" | "VALUES" | "SET" | "UNION"
                    | "JOIN" | "ON" | "USING" => {
                        in_select_list = false;
                        ensure_line_break(&mut out);
                        if upper == "ON" || upper == "USING" {
                            out.push_str("  ");
                        }
                        out.push_str(&upper);
                        out.push(' ');
                        prev_was_newline = false;
                        i += 1;
                        continue;
                    }
                    "AND" | "OR" if !in_select_list => {
                        ensure_line_break(&mut out);
                        out.push_str("  ");
                        out.push_str(&upper);
                        out.push(' ');
                        prev_was_newline = false;
                        i += 1;
                        continue;
                    }
                    _ => {
                        let rendered = if is_sql_keyword(&upper, db_type) { upper } else { w.clone() };
                        push_token_spaced(&mut out, &rendered, prev_was_newline);
                        prev_was_newline = false;
                        i += 1;
                        continue;
                    }
                }
            }
            SqlTok::Word(w) => {
                let upper = w.to_ascii_uppercase();
                let rendered = if is_sql_keyword(&upper, db_type) { upper } else { w.clone() };
                push_token_spaced(&mut out, &rendered, prev_was_newline);
                prev_was_newline = false;
                i += 1;
                continue;
            }
            SqlTok::Literal(lit) | SqlTok::Operator(lit) => {
                push_token_spaced(&mut out, lit, prev_was_newline);
                prev_was_newline = false;
                i += 1;
                continue;
            }
            SqlTok::Punct(ch) => {
                out.push(*ch);
                prev_was_newline = false;
                i += 1;
                continue;
            }
        }
    }

    let trimmed = out.trim_end();
    if trimmed.is_empty() { String::new() } else { format!("{trimmed}\n") }
}

#[derive(Debug, Clone)]
enum SqlTok {
    Word(String),
    Literal(String),
    Operator(String),
    Comment(String),
    Punct(char),
}

fn next_word_upper(tokens: &[SqlTok], idx: usize) -> Option<String> {
    match tokens.get(idx) {
        Some(SqlTok::Word(w)) => Some(w.to_ascii_uppercase()),
        _ => None,
    }
}

fn ensure_line_break(out: &mut String) {
    trim_trailing_space(out);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn trim_trailing_space(out: &mut String) {
    while out.ends_with(' ') {
        out.pop();
    }
}

fn push_token_spaced(out: &mut String, tok: &str, prev_was_newline: bool) {
    if !prev_was_newline && !out.is_empty() && !out.ends_with([' ', '\n', '(', '.']) {
        out.push(' ');
    }
    out.push_str(tok);
}

fn tokenize_sql(sql: &str) -> Vec<SqlTok> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = sql.chars().collect();
    let mut i = 0usize;
    let n = chars.len();

    while i < n {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        // Line comment
        if ch == '-' && chars.get(i + 1) == Some(&'-') {
            let start = i;
            i += 2;
            while i < n && chars[i] != '\n' {
                i += 1;
            }
            tokens.push(SqlTok::Comment(chars[start..i].iter().collect()));
            continue;
        }
        // Block comment
        if ch == '/' && chars.get(i + 1) == Some(&'*') {
            let start = i;
            i += 2;
            while i + 1 < n && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(n);
            tokens.push(SqlTok::Comment(chars[start..i].iter().collect()));
            continue;
        }
        // Quoted string or identifier
        if matches!(ch, '\'' | '"' | '`') {
            let quote = ch;
            let start = i;
            i += 1;
            while i < n {
                if chars[i] == '\\' && quote == '\'' && i + 1 < n {
                    i += 2;
                    continue;
                }
                if chars[i] == quote {
                    if chars.get(i + 1) == Some(&quote) {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            tokens.push(SqlTok::Literal(chars[start..i].iter().collect()));
            continue;
        }
        if matches!(ch, '(' | ')' | ',' | ';' | '.') {
            tokens.push(SqlTok::Punct(ch));
            i += 1;
            continue;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '$' {
            let start = i;
            i += 1;
            while i < n && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '$') {
                i += 1;
            }
            tokens.push(SqlTok::Word(chars[start..i].iter().collect()));
            continue;
        }
        // Multi-char operators
        let two = chars.get(i + 1).copied();
        if matches!(
            (ch, two),
            ('<', Some('>'))
                | ('!', Some('='))
                | ('<', Some('='))
                | ('>', Some('='))
                | (':', Some(':'))
                | ('|', Some('|'))
                | ('-', Some('>'))
                | ('=', Some('>'))
        ) {
            tokens.push(SqlTok::Operator(format!("{ch}{}", two.unwrap_or(' '))));
            i += 2;
            continue;
        }
        tokens.push(SqlTok::Operator(ch.to_string()));
        i += 1;
    }
    tokens
}

fn is_sql_keyword(upper: &str, db_type: DatabaseType) -> bool {
    if matches!(
        upper,
        "SELECT"
            | "FROM"
            | "WHERE"
            | "JOIN"
            | "LEFT"
            | "RIGHT"
            | "INNER"
            | "OUTER"
            | "FULL"
            | "CROSS"
            | "ON"
            | "USING"
            | "AS"
            | "AND"
            | "OR"
            | "NOT"
            | "IN"
            | "IS"
            | "NULL"
            | "TRUE"
            | "FALSE"
            | "GROUP"
            | "BY"
            | "HAVING"
            | "ORDER"
            | "ASC"
            | "DESC"
            | "LIMIT"
            | "OFFSET"
            | "INSERT"
            | "INTO"
            | "VALUES"
            | "UPDATE"
            | "SET"
            | "DELETE"
            | "CREATE"
            | "ALTER"
            | "DROP"
            | "TABLE"
            | "VIEW"
            | "INDEX"
            | "PRIMARY"
            | "KEY"
            | "FOREIGN"
            | "REFERENCES"
            | "DISTINCT"
            | "UNION"
            | "ALL"
            | "CASE"
            | "WHEN"
            | "THEN"
            | "ELSE"
            | "END"
            | "WITH"
            | "EXISTS"
            | "BETWEEN"
            | "LIKE"
            | "CAST"
            | "COALESCE"
            | "RETURNING"
            | "BEGIN"
            | "COMMIT"
            | "ROLLBACK"
            | "EXPLAIN"
    ) {
        return true;
    }
    matches!(db_type, DatabaseType::Postgres | DatabaseType::Gaussdb | DatabaseType::Kingbase)
        && matches!(upper, "ILIKE" | "INTERVAL" | "NOW" | "ANALYZE" | "JSONB")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statement_at_cursor_selects_active_statement_and_respects_strings() {
        let sql = "SELECT 'a;b' AS x;\nSELECT id, total FROM invoices WHERE status = 'pending';\nDELETE FROM tmp;";
        let second_pos = sql.find("invoices").expect("invoices present");
        let extracted = extract_statement_at_cursor(sql, second_pos, DatabaseType::Postgres);
        assert!(extracted.contains("SELECT id, total FROM invoices"), "got: {extracted}");
        assert!(!extracted.contains("DELETE FROM tmp"));
    }

    #[test]
    fn sql_formatter_aligns_clauses_and_preserves_string_literals() {
        let raw = "select i.id, c.company, i.status from public.invoices as i join public.customers as c on c.id = i.customer_id where i.status <> 'paid' and i.note = 'from here where there' order by i.issued_at desc limit 50;";
        let formatted = format_sql(raw, DatabaseType::Postgres);
        assert!(
            formatted.contains("SELECT\n    i.id,\n    c.company,\n    i.status\nFROM public.invoices AS i"),
            "got:\n{formatted}"
        );
        assert!(formatted.contains("'from here where there'"), "string literal altered: {formatted}");
        assert!(formatted.contains("WHERE i.status <> 'paid'\n  AND i.note = 'from here where there'"));
    }
}
