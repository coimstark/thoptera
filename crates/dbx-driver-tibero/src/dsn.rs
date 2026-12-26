use std::sync::LazyLock;

pub const DEFAULT_TIBERO_PORT: u16 = 8629;

/// `TB_DSN_FILE` as Thoptera was started with. The native client later points the variable
/// at its own file, so nothing else may read it.
static INHERITED_DSN_FILE: LazyLock<Option<String>> =
    LazyLock::new(|| std::env::var("TB_DSN_FILE").ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()));

pub fn inherited_dsn_file() -> Option<String> {
    INHERITED_DSN_FILE.clone()
}

/// One `tbdsn.tbr` entry: the name shown to the user and the parenthesised definition.
#[derive(Debug)]
pub struct ResolvedTiberoDsn {
    pub dsn_alias: String,
    pub definition: String,
}

fn validate_tbr_token(label: &str, value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("Tibero {label} must not be empty"));
    }
    if trimmed.len() > 256 {
        return Err(format!("Tibero {label} exceeds maximum length"));
    }
    if trimmed.chars().any(|ch| ch.is_control() || matches!(ch, '(' | ')' | '=' | '\0')) {
        return Err(format!("Tibero {label} contains invalid characters"));
    }
    Ok(trimmed.to_string())
}

/// The definition of `alias` in the text of a `tbdsn.tbr` file: `alias=( ... )`.
fn find_definition(text: &str, alias: &str) -> Option<String> {
    let text: String =
        text.lines().filter(|line| !line.trim_start().starts_with('#')).flat_map(|line| [line, "\n"]).collect();
    let mut rest = text.as_str();
    while let Some(open) = rest.find('(') {
        let name = rest[..open].trim().strip_suffix('=')?.trim();
        let mut depth = 0usize;
        let close = rest[open..].char_indices().find_map(|(at, ch)| {
            match ch {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            (depth == 0).then_some(open + at)
        })?;
        if name.eq_ignore_ascii_case(alias) {
            return Some(rest[open..=close].to_string());
        }
        rest = &rest[close + 1..];
    }
    None
}

/// Takes the entry from a user-supplied `tbdsn.tbr`, or builds one from host, port and database.
pub fn resolve_tibero_dsn(
    host: &str,
    port: u16,
    database: &str,
    configured_alias: Option<&str>,
    configured_dsn_file: Option<&str>,
) -> Result<ResolvedTiberoDsn, String> {
    let configured_alias = configured_alias.map(str::trim).filter(|s| !s.is_empty());
    let explicit_file =
        configured_dsn_file.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).or_else(inherited_dsn_file);

    if let Some(dsn_file) = explicit_file {
        let text = std::fs::read(&dsn_file).map_err(|err| format!("Cannot read Tibero DSN file {dsn_file}: {err}"))?;
        let alias = configured_alias.or(Some(database).filter(|s| !s.trim().is_empty())).unwrap_or("tibero");
        let dsn_alias = validate_tbr_token("DSN alias", alias)?;
        let definition = find_definition(&String::from_utf8_lossy(&text), &dsn_alias)
            .ok_or_else(|| format!("Tibero DSN file {dsn_file} has no complete entry for {dsn_alias}"))?;
        return Ok(ResolvedTiberoDsn { dsn_alias, definition });
    }

    let host = validate_tbr_token("host", host)?;
    let port = if port == 0 { DEFAULT_TIBERO_PORT } else { port };
    let db_name = validate_tbr_token("database / SID", if database.trim().is_empty() { "tibero" } else { database })?;
    let dsn_alias = validate_tbr_token("DSN alias", configured_alias.unwrap_or(&db_name))?;
    let definition = format!("(\n    (INSTANCE=(HOST={host})(PORT={port})(DB_NAME={db_name}))\n)");
    Ok(ResolvedTiberoDsn { dsn_alias, definition })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn builds_an_entry_from_the_connection() {
        let resolved = resolve_tibero_dsn("db.internal", 8629, "TIBERO7", None, None).expect("builds an entry");
        assert_eq!(resolved.dsn_alias, "TIBERO7");
        assert!(resolved.definition.contains("(HOST=db.internal)(PORT=8629)(DB_NAME=TIBERO7)"));
    }

    #[test]
    fn rejects_injection_characters_in_host_or_alias() {
        let err = resolve_tibero_dsn("db)(EVIL=1", 8629, "TIBERO7", None, None).expect_err("rejects parentheses");
        assert!(err.contains("invalid characters"));
    }

    #[test]
    fn takes_only_the_named_entry_from_a_dsn_file() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        write!(file, "# old=((X))\r\none=(\r\n (INSTANCE=(HOST=a)(PORT=1)(DB_NAME=x))\r\n)\r\n\r\nTwo = ((LOAD_BALANCE=Y)(INSTANCE=(HOST=b)(PORT=2)(DB_NAME=y))(INSTANCE=(HOST=c)(PORT=3)(DB_NAME=y)))\ncut=((INSTANCE=(HOST=d)").unwrap();
        let path = file.path().to_str();
        let two = resolve_tibero_dsn("ignored", 0, "db", Some("two"), path).unwrap();
        assert_eq!(two.dsn_alias, "two");
        assert!(two.definition.starts_with("((LOAD_BALANCE") && two.definition.ends_with("(DB_NAME=y)))"));
        assert!(!two.definition.contains("HOST=a"));
        assert!(resolve_tibero_dsn("ignored", 0, "one", None, path).unwrap().definition.contains("HOST=a"));
        for missing in ["old", "cut", "three"] {
            assert!(resolve_tibero_dsn("ignored", 0, "db", Some(missing), path).is_err(), "{missing}");
        }
    }
}
