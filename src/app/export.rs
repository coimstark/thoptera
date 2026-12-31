//! Writes rows into files: of a table, of a query, or those that are on the screen. Rows go from the
//! server to the file one after the other, so their number does not matter. A file appears under its
//! name only when it is complete.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use dbx_core::connection::AppState;
use dbx_core::database_export::{BuildExportInsertStatementsOptions, build_export_insert_statements};
use dbx_core::models::connection::{ConnectionConfig, DatabaseType};
use dbx_core::query_result_export::{QueryResultExportRequest, RowReceiver, StagedExportTarget, read_query_result};
use dbx_core::table_export::ExportStatus;
use dbx_formats::csv_export::needs_formula_guard;
use dbx_formats::xlsx_export::{
    StreamingXlsxWriter, finish_streaming_xlsx_workbook, start_streaming_xlsx_workbook_with_options,
};
use dbx_sql::data_grid_sql::qualified_table_name;
use dbx_sql::sql_dialect::quote_table_identifier;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::local_engine::{self, LocalEngine};
use super::profile::{ValueKind, value_kind};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileFormat {
    #[default]
    Csv,
    Tsv,
    Xlsx,
    Json,
    JsonLines,
    Parquet,
    Sql,
    Markdown,
}

impl FileFormat {
    pub const ALL: [Self; 8] =
        [Self::Csv, Self::Tsv, Self::Xlsx, Self::Json, Self::JsonLines, Self::Parquet, Self::Sql, Self::Markdown];

    pub fn title(self) -> &'static str {
        match self {
            Self::Csv => "CSV",
            Self::Tsv => "TSV",
            Self::Xlsx => "Excel (.xlsx)",
            Self::Json => "JSON",
            Self::JsonLines => "JSON Lines",
            Self::Parquet => "Parquet",
            Self::Sql => "SQL (INSERT)",
            Self::Markdown => "Markdown",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Tsv => "tsv",
            Self::Xlsx => "xlsx",
            Self::Json => "json",
            Self::JsonLines => "jsonl",
            Self::Parquet => "parquet",
            Self::Sql => "sql",
            Self::Markdown => "md",
        }
    }

    pub fn is_delimited(self) -> bool {
        matches!(self, Self::Csv | Self::Tsv)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportOptions {
    pub format: FileFormat,
    /// The first line has the names of the columns.
    pub header: bool,
    /// Of CSV.
    pub delimiter: char,
    /// How CSV and TSV write `NULL`. An empty text is then written in quotes, so that both stay apart.
    pub null_text: String,
    /// A mark at the start, by which Excel recognizes UTF-8.
    pub byte_order_mark: bool,
    /// Puts `'` before a text that a spreadsheet would run as a formula. This changes the value.
    pub guard_formulas: bool,
    /// The table of `INSERT` statements, if it is not that of the rows.
    pub table: String,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: FileFormat::Csv,
            header: true,
            delimiter: ',',
            null_text: String::new(),
            byte_order_mark: false,
            guard_formulas: false,
            table: String::new(),
        }
    }
}

/// What is exported.
#[derive(Clone, Debug)]
pub enum Rows {
    /// Those that are here.
    Here { columns: Vec<String>, types: Vec<String>, rows: Vec<Vec<Value>> },
    /// All that a statement returns.
    Statement(Box<Statement>),
}

/// A statement that reads, and where it runs.
#[derive(Clone, Debug)]
pub struct Statement {
    pub config: ConnectionConfig,
    pub database: String,
    pub schema: String,
    pub sql: String,
}

impl Statement {
    /// The rows of a table. `filter` stands without `WHERE`.
    pub fn table(config: ConnectionConfig, database: String, schema: String, table: &str, filter: &str) -> Self {
        let named = Some(schema.as_str()).filter(|schema| !schema.is_empty());
        let from = qualified_table_name(Some(config.db_type), named, table);
        let sql = match filter.trim() {
            "" => format!("SELECT * FROM {from}"),
            // A line comment in the filter would swallow the parenthesis.
            filter => format!("SELECT * FROM {from} WHERE ({filter}\n)"),
        };
        Self { config, database, schema, sql }
    }

    /// The same rows with these columns only.
    pub fn with_columns(self, columns: &[String]) -> Self {
        let names = columns.iter().map(|name| quote_table_identifier(Some(self.config.db_type), name));
        let names = names.collect::<Vec<_>>().join(", ");
        Self { sql: self.sql.replacen("SELECT *", &format!("SELECT {names}"), 1), ..self }
    }
}

/// Reads every row of a statement and hands it over. `progress` gets the number so far.
pub async fn read_rows(
    state: &AppState,
    statement: &Statement,
    receiver: &dyn RowReceiver,
    progress: impl Fn(u64) + Send + Sync,
    cancel: CancellationToken,
) -> Result<u64, String> {
    let request: QueryResultExportRequest = serde_json::from_value(serde_json::json!({
        "exportId": uuid::Uuid::new_v4().to_string(),
        "connectionId": statement.config.id,
        "database": statement.database,
        "schema": Some(&statement.schema).filter(|schema| !schema.is_empty()),
        "sql": statement.sql,
        "queryBaseSql": statement.sql,
        "databaseType": statement.config.db_type,
        "useAgentCursor": dbx_core::agent_manager::AgentManager::is_agent_type(&statement.config.db_type),
        "filePath": "",
        "format": "json",
        "pageSize": 2000,
        // No answer for so long is a failure. Rows that keep coming may take as long as they need.
        "timeoutSecs": 300,
    }))
    .map_err(|error| error.to_string())?;
    let last = Mutex::new((0, false));
    let report = |event: dbx_core::table_export::TableExportProgress| {
        *last.lock().expect("a counter") =
            (event.rows_exported, matches!(event.status, ExportStatus::Cancelled | ExportStatus::Error));
        progress(event.rows_exported);
    };
    Box::pin(read_query_result(state, &request, Some(cancel.clone()), report, receiver)).await?;
    let (rows, stopped) = *last.lock().expect("a counter");
    if stopped || cancel.is_cancelled() { Err("Cancelled".into()) } else { Ok(rows) }
}

/// Rows that are kept in memory.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeptRows {
    pub columns: Vec<String>,
    pub types: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

struct Keeper(Mutex<KeptRows>, usize);

impl RowReceiver for Keeper {
    fn columns(&self, names: &[String], types: &[String]) -> Result<(), String> {
        let mut kept = self.0.lock().expect("one reader");
        (kept.columns, kept.types) = (names.to_vec(), types.to_vec());
        Ok(())
    }

    fn row(&self, row: &[Value]) -> Result<(), String> {
        let mut kept = self.0.lock().expect("one reader");
        if kept.rows.len() == self.1 {
            return Err(format!("There are more than {} rows. Use a filter, or a statement with fewer.", self.1));
        }
        kept.rows.push(row.to_vec());
        Ok(())
    }
}

/// Reads every row of a statement into memory. More than `most` is an error: a part would look like the whole.
pub async fn keep_rows(
    state: &Arc<AppState>,
    statement: &Statement,
    most: usize,
    progress: impl Fn(u64) + Send + Sync,
    cancel: CancellationToken,
) -> Result<KeptRows, String> {
    super::connect_connection(state.clone(), statement.config.clone()).await?;
    let keeper = Keeper(Mutex::default(), most);
    let read = read_rows(state, statement, &keeper, progress, cancel).await?;
    let kept = keeper.0.into_inner().expect("one reader");
    if kept.rows.len() as u64 != read {
        return Err(format!("{} of {read} rows arrived.", kept.rows.len()));
    }
    Ok(kept)
}

/// Where a cell is, for a message.
fn place(row: u64, column: &str) -> String {
    format!("row {row}, column {column}")
}

fn failed(error: impl std::fmt::Display) -> String {
    format!("The file could not be written: {error}")
}

/// One field of CSV or TSV. `NULL` and an empty text stay apart.
fn push_field(line: &mut String, value: &Value, options: &ExportOptions, delimiter: char) {
    let mut text = match value {
        Value::Null => return line.push_str(&options.null_text),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    if options.guard_formulas && value.is_string() && needs_formula_guard(&text) {
        text.insert(0, '\'');
    }
    let quoted = text == options.null_text
        || text.is_empty()
        || text.contains([delimiter, '"', '\n', '\r'])
        || text.starts_with(char::is_whitespace)
        || text.ends_with(char::is_whitespace);
    if quoted {
        line.push('"');
        line.push_str(&text.replace('"', "\"\""));
        line.push('"');
    } else {
        line.push_str(&text);
    }
}

/// The names as keys of an object: a second column of the same name must not replace the first.
fn unique(names: &[String]) -> Vec<String> {
    let mut found: Vec<String> = Vec::with_capacity(names.len());
    for name in names {
        let numbered = (2..).map(|n| format!("{name}_{n}"));
        let free = std::iter::once(name.clone()).chain(numbered).find(|name| !found.contains(name));
        found.push(free.expect("an unused name exists"));
    }
    found
}

/// The digits before and after the point that a column needs.
#[derive(Clone, Copy, Default)]
struct Digits(usize, usize);

enum Output {
    Text(BufWriter<File>),
    Xlsx(Option<Box<StreamingXlsxWriter<BufWriter<File>>>>),
}

struct Writing {
    options: ExportOptions,
    db_type: Option<DatabaseType>,
    schema: String,
    path: PathBuf,
    names: Vec<String>,
    types: Vec<String>,
    output: Output,
    line: String,
    pending: Vec<Vec<Value>>,
    digits: Vec<Digits>,
    rows: u64,
    /// In bytes.
    longest_line: usize,
    /// Texts without a letter, which an Excel file cannot tell from `NULL`.
    empty_texts: u64,
}

const INSERTED_AT_ONCE: usize = 100;
/// Excel holds no more in a cell. DBX would cut it.
const EXCEL_CELL: usize = 32_767;

impl Writing {
    fn new(path: &Path, options: ExportOptions, db_type: Option<DatabaseType>, schema: String) -> Result<Self, String> {
        let output = match options.format {
            FileFormat::Xlsx => Output::Xlsx(None),
            _ => Output::Text(BufWriter::with_capacity(1 << 18, File::create(path).map_err(failed)?)),
        };
        Ok(Self {
            options,
            db_type,
            schema,
            path: path.to_path_buf(),
            names: Vec::new(),
            types: Vec::new(),
            output,
            line: String::new(),
            pending: Vec::new(),
            digits: Vec::new(),
            rows: 0,
            longest_line: 0,
            empty_texts: 0,
        })
    }

    fn put(&mut self, text: &str) -> Result<(), String> {
        match &mut self.output {
            Output::Text(file) => file.write_all(text.as_bytes()).map_err(failed),
            Output::Xlsx(_) => Ok(()),
        }
    }

    fn delimiter(&self) -> char {
        if self.options.format == FileFormat::Tsv { '\t' } else { self.options.delimiter }
    }

    fn start(&mut self, names: &[String], types: &[String]) -> Result<(), String> {
        self.names = names.to_vec();
        self.types = types.to_vec();
        self.types.resize(names.len(), String::new());
        self.digits = vec![Digits::default(); names.len()];
        match self.options.format {
            FileFormat::Csv | FileFormat::Tsv => {
                if self.options.byte_order_mark {
                    self.put("\u{feff}")?;
                }
                if self.options.header {
                    let (mut line, delimiter) = (String::new(), self.delimiter());
                    for (ix, name) in names.iter().enumerate() {
                        if ix > 0 {
                            line.push(delimiter);
                        }
                        push_field(&mut line, &Value::String(name.clone()), &self.options, delimiter);
                    }
                    line.push('\n');
                    self.put(&line)?;
                }
            }
            FileFormat::Json => {
                self.names = unique(names);
                self.put("[")?;
            }
            FileFormat::JsonLines => self.names = unique(names),
            FileFormat::Markdown => {
                let cells = names.iter().map(|name| markdown(name)).collect::<Vec<_>>().join(" | ");
                let rule = vec!["---"; names.len()].join(" | ");
                self.put(&format!("| {cells} |\n| {rule} |\n"))?;
            }
            FileFormat::Xlsx => {
                let file = BufWriter::new(File::create(&self.path).map_err(failed)?);
                let sheet = Some("Export");
                let book = start_streaming_xlsx_workbook_with_options(
                    file,
                    sheet,
                    names,
                    &self.types,
                    &[],
                    &[],
                    None,
                    false,
                    true,
                    false,
                )?;
                // Excel keeps 15 digits of a number, so longer ones are written as text.
                self.output = Output::Xlsx(Some(Box::new(book.with_bigint_as_text(true))));
            }
            FileFormat::Sql | FileFormat::Parquet => {}
        }
        Ok(())
    }

    fn write(&mut self, row: &[Value]) -> Result<(), String> {
        self.rows += 1;
        match self.options.format {
            FileFormat::Csv | FileFormat::Tsv => {
                let mut line = std::mem::take(&mut self.line);
                line.clear();
                let delimiter = self.delimiter();
                for (ix, value) in row.iter().enumerate() {
                    if ix > 0 {
                        line.push(delimiter);
                    }
                    push_field(&mut line, value, &self.options, delimiter);
                }
                line.push('\n');
                self.longest_line = self.longest_line.max(line.len());
                self.put(&line)?;
                self.line = line;
                Ok(())
            }
            FileFormat::Json | FileFormat::JsonLines => {
                let cells = self.names.iter().cloned().zip(row.iter().cloned());
                let object = serde_json::to_string(&Value::Object(cells.collect())).map_err(failed)?;
                let before = match (self.options.format, self.rows) {
                    (FileFormat::JsonLines, _) => "",
                    (_, 1) => "\n",
                    _ => ",\n",
                };
                let after = if self.options.format == FileFormat::JsonLines { "\n" } else { "" };
                self.put(&format!("{before}{object}{after}"))
            }
            FileFormat::Markdown => {
                let cells = row.iter().map(|value| match value {
                    Value::Null => String::new(),
                    Value::String(text) => markdown(text),
                    other => markdown(&other.to_string()),
                });
                let cells = cells.collect::<Vec<_>>().join(" | ");
                self.put(&format!("| {cells} |\n"))
            }
            FileFormat::Xlsx => {
                self.empty_texts += row.iter().filter(|value| value.as_str() == Some("")).count() as u64;
                let long = row.iter().position(|value| {
                    value
                        .as_str()
                        .is_some_and(|text| text.len() > EXCEL_CELL && text.encode_utf16().count() > EXCEL_CELL)
                });
                if let Some(at) = long {
                    let place = place(self.rows, self.names.get(at).map_or("", String::as_str));
                    return Err(format!(
                        "Excel holds at most {EXCEL_CELL} characters in a cell, and {place} has more. Choose another format."
                    ));
                }
                match &mut self.output {
                    Output::Xlsx(Some(book)) => book.write_row(row).map_err(failed),
                    _ => Err(failed("the workbook was not started")),
                }
            }
            FileFormat::Sql => {
                self.pending.push(row.to_vec());
                if self.pending.len() >= INSERTED_AT_ONCE { self.insert() } else { Ok(()) }
            }
            // As CSV on the way, in which every value is quoted and `NULL` is not.
            FileFormat::Parquet => {
                let mut line = std::mem::take(&mut self.line);
                line.clear();
                for (ix, value) in row.iter().enumerate() {
                    if ix > 0 {
                        line.push(',');
                    }
                    let text = match value {
                        Value::Null => continue,
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    };
                    if let Some(digits) = self.digits.get_mut(ix) {
                        let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
                        digits.0 = digits.0.max(whole.trim_start_matches(['-', '+', '0']).len());
                        digits.1 = digits.1.max(fraction.len());
                        if text.contains(['e', 'E']) {
                            digits.0 = usize::MAX / 2; // Its digits are not all written.
                        }
                    }
                    line.push('"');
                    line.push_str(&text.replace('"', "\"\""));
                    line.push('"');
                }
                line.push('\n');
                self.put(&line)?;
                self.line = line;
                Ok(())
            }
        }
    }

    fn insert(&mut self) -> Result<(), String> {
        let rows = std::mem::take(&mut self.pending);
        if rows.is_empty() {
            return Ok(());
        }
        let statements = build_export_insert_statements(BuildExportInsertStatementsOptions {
            database_type: self.db_type,
            identifier_quote: None,
            schema: Some(self.schema.clone()).filter(|schema| !schema.is_empty()),
            table_name: Some(self.options.table.clone()),
            qualified_table_name: None,
            columns: self.names.clone(),
            column_types: self.types.iter().map(|name| Some(name.clone()).filter(|name| !name.is_empty())).collect(),
            column_extras: Vec::new(),
            spatial_columns: Vec::new(),
            spatial_values: Vec::new(),
            rows,
            batch_size: Some(INSERTED_AT_ONCE),
            preserve_original_language: false,
        })?;
        for statement in statements {
            self.put(&statement)?;
            self.put("\n")?;
        }
        Ok(())
    }

    /// Ends the file. Returns the types a Parquet file gets.
    fn finish(&mut self) -> Result<Vec<String>, String> {
        self.insert()?;
        if self.options.format == FileFormat::Json {
            self.put("\n]\n")?;
        }
        match &mut self.output {
            Output::Text(file) => file.flush().map_err(failed)?,
            Output::Xlsx(book) => {
                let book = book.take().ok_or_else(|| failed("the workbook was not started"))?;
                finish_streaming_xlsx_workbook(*book)?.flush().map_err(failed)?;
            }
        }
        Ok(self.types.iter().zip(&self.digits).map(|(name, digits)| parquet_type(name, *digits)).collect())
    }
}

fn markdown(text: &str) -> String {
    text.replace('\\', "\\\\").replace('|', "\\|").replace("\r\n", "<br>").replace(['\n', '\r'], "<br>")
}

/// The type of DuckDB that holds the values of a column without a loss.
fn parquet_type(name: &str, Digits(whole, fraction): Digits) -> String {
    let lower = name.trim().to_ascii_lowercase();
    match value_kind(name) {
        ValueKind::Number if ["float", "double", "real", "binary_"].iter().any(|word| lower.contains(word)) => {
            "DOUBLE".into()
        }
        ValueKind::Number if fraction == 0 && whole <= 18 => "BIGINT".into(),
        ValueKind::Number if whole.saturating_add(fraction) <= 38 => format!("DECIMAL(38, {fraction})"),
        ValueKind::Time if lower.contains("timestamptz") || lower.contains("with time zone") => {
            "TIMESTAMP WITH TIME ZONE".into()
        }
        ValueKind::Time if lower.contains("timestamp") || lower.contains("datetime") => "TIMESTAMP".into(),
        ValueKind::Time if lower == "date" => "DATE".into(),
        ValueKind::Plain if lower.starts_with("bool") => "BOOLEAN".into(),
        // A time of day, and numbers with more than 38 digits, stay exact as text.
        _ => "VARCHAR".into(),
    }
}

/// Makes the Parquet file of the values in `csv`. Returns the columns that had to stay text.
async fn write_parquet(
    engine: &LocalEngine,
    csv: &Path,
    names: &[String],
    types: &[String],
    longest_line: usize,
    cancel: &CancellationToken,
) -> Result<(PathBuf, Vec<String>), String> {
    let names = unique(names);
    let fields: Vec<_> = (0..names.len()).map(|ix| format!("'c{ix}': 'VARCHAR'")).collect();
    // DuckDB would reserve sixteen times the longest line that it allows.
    let longest = longest_line.max(1 << 21) + 1;
    let source = format!(
        "read_csv({}, auto_detect = false, header = false, delim = ',', quote = '\"', escape = '\"', nullstr = '', \
         allow_quoted_nulls = false, max_line_size = {longest}, buffer_size = {}, columns = {{{}}})",
        local_engine::file(csv),
        longest * 4,
        fields.join(", ")
    );
    let column = |ix: usize, kind: &str| format!("CAST(c{ix} AS {kind})");
    let mut kept = Vec::new();
    let mut select = Vec::new();
    for (ix, kind) in types.iter().enumerate() {
        let mut kind = kind.as_str();
        if kind != "VARCHAR" {
            // `infinity` or a date of another calendar cannot be converted. Then the texts are kept.
            let check =
                format!("SELECT count(*) FROM {source} WHERE c{ix} IS NOT NULL AND TRY_CAST(c{ix} AS {kind}) IS NULL");
            let found = engine.run(&check, Some(1), cancel).await?;
            let bad = found.rows.first().and_then(|row| row.first()).map(|value| value.to_string());
            if bad.as_deref().map(|text| text.trim_matches('"')) != Some("0") {
                kind = "VARCHAR";
                kept.push(names[ix].clone());
            }
        }
        select.push(format!("{} AS {}", column(ix, kind), local_engine::name(&names[ix])));
    }
    let made = engine.folder().join("rows.parquet");
    let target = format!("{}/rows.parquet", engine.folder().to_string_lossy().replace('\\', "/"));
    let target = local_engine::text(target.strip_prefix("//?/").unwrap_or(&target));
    let sql =
        format!("COPY (SELECT {} FROM {source}) TO {target} (FORMAT parquet, COMPRESSION zstd)", select.join(", "));
    engine.run(&sql, None, cancel).await?;
    Ok((made, kept))
}

/// What an export did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exported {
    pub rows: u64,
    pub path: PathBuf,
    /// What differs from the rows of the source, although nothing is missing.
    pub note: Option<String>,
}

struct Receiver(Mutex<Writing>);

impl RowReceiver for Receiver {
    fn columns(&self, names: &[String], types: &[String]) -> Result<(), String> {
        self.0.lock().expect("one writer").start(names, types)
    }

    fn row(&self, row: &[Value]) -> Result<(), String> {
        self.0.lock().expect("one writer").write(row)
    }
}

/// Writes the rows into `path`. Nothing is left there when it fails or is cancelled, and a file that
/// was there before stays as it was.
pub async fn export_rows(
    state: Arc<AppState>,
    rows: Rows,
    options: ExportOptions,
    path: PathBuf,
    progress: impl Fn(u64) + Send + Sync,
    cancel: CancellationToken,
) -> Result<Exported, String> {
    let parquet = options.format == FileFormat::Parquet;
    let engine = if parquet { Some(LocalEngine::start(&state, &[]).await?) } else { None };
    let target = StagedExportTarget::new(&path)?;
    let written = match &engine {
        Some(engine) => engine.folder().join("rows.csv"),
        None => target.path().to_path_buf(),
    };
    let (db_type, schema) = match &rows {
        Rows::Statement(statement) => (Some(statement.config.db_type), statement.schema.clone()),
        Rows::Here { .. } => (None, String::new()),
    };
    let writing = Writing::new(&written, options, db_type, schema)?;
    let receiver = Receiver(Mutex::new(writing));
    let count = match rows {
        Rows::Here { columns, types, rows } => {
            receiver.columns(&columns, &types)?;
            for (ix, row) in rows.iter().enumerate() {
                if ix % 1000 == 0 {
                    progress(ix as u64);
                    if cancel.is_cancelled() {
                        return Err("Cancelled".into());
                    }
                }
                receiver.row(row)?;
            }
            rows.len() as u64
        }
        Rows::Statement(statement) => {
            let config = &statement.config;
            super::connect_connection(state.clone(), config.clone()).await?;
            read_rows(&state, &statement, &receiver, &progress, cancel.clone()).await?
        }
    };
    let mut writing = receiver.0.into_inner().expect("one writer");
    let types = writing.finish()?;
    if writing.rows != count {
        return Err(format!("{} of {count} rows were written, so the file was not kept.", writing.rows));
    }
    let mut note = (writing.empty_texts > 0).then(|| {
        format!("{} empty texts are empty cells now: Excel does not tell them from NULL.", writing.empty_texts)
    });
    if let Some(engine) = engine {
        let (made, kept) =
            write_parquet(&engine, &written, &writing.names, &types, writing.longest_line, &cancel).await?;
        std::fs::copy(&made, target.path()).map_err(failed)?;
        engine.stop().await;
        if !kept.is_empty() {
            note = Some(format!("Kept as text, because a value does not fit its type: {}.", kept.join(", ")));
        }
    }
    target.commit()?;
    Ok(Exported { rows: count, path, note })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn written(options: ExportOptions, rows: &[Vec<Value>]) -> Result<String, String> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("rows");
        let mut writing = Writing::new(&path, options, Some(DatabaseType::Postgres), "s".into())?;
        let types = ["bigint", "numeric", "text", "text"].map(String::from);
        writing.start(&["id", "price", "note", "note"].map(String::from), &types)?;
        for row in rows {
            writing.write(row)?;
        }
        writing.finish()?;
        Ok(String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned())
    }

    fn rows() -> Vec<Vec<Value>> {
        vec![
            vec![json!(1), json!("12345678901234567890.5000"), json!("a;b, \"c\"\nd|e"), Value::Null],
            vec![json!("9007199254740993"), Value::Null, json!(""), json!("=1+1")],
        ]
    }

    #[test]
    fn text_files_keep_every_value_and_tell_null_from_nothing() {
        let options = |format| ExportOptions { format, table: "t".into(), ..Default::default() };
        assert_eq!(
            written(options(FileFormat::Csv), &rows()).unwrap(),
            "id,price,note,note\n1,12345678901234567890.5000,\"a;b, \"\"c\"\"\nd|e\",\n9007199254740993,,\"\",=1+1\n"
        );
        let own = ExportOptions {
            delimiter: ';',
            header: false,
            null_text: "NULL".into(),
            guard_formulas: true,
            ..Default::default()
        };
        let row = vec![json!("NULL"), Value::Null, json!(" x"), json!("=1+1")];
        assert_eq!(written(own, &[row]).unwrap(), "\"NULL\";NULL;\" x\";'=1+1\n");
        let lines = written(options(FileFormat::JsonLines), &rows()).unwrap();
        let read: Vec<Value> = lines.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(read[0]["note"], json!("a;b, \"c\"\nd|e"));
        assert_eq!((&read[1]["id"], &read[1]["note_2"]), (&json!("9007199254740993"), &json!("=1+1")));
        let all: Value = serde_json::from_str(&written(options(FileFormat::Json), &rows()).unwrap()).unwrap();
        assert_eq!(all, Value::Array(read));
        assert_eq!(written(options(FileFormat::Json), &[]).unwrap(), "[\n]\n");
        let table = written(options(FileFormat::Markdown), &rows()).unwrap();
        assert!(table.contains("a;b, \"c\"<br>d\\|e") && table.lines().count() == 4, "{table}");
        let sql = written(options(FileFormat::Sql), &rows()).unwrap();
        assert!(sql.contains("INSERT INTO") && sql.contains("12345678901234567890.5000"), "{sql}");
    }

    #[test]
    fn excel_refuses_what_it_would_cut() {
        let long = json!("x".repeat(EXCEL_CELL + 1));
        let options = ExportOptions { format: FileFormat::Xlsx, ..Default::default() };
        let problem = written(options, &[vec![json!(1), Value::Null, long, Value::Null]]).unwrap_err();
        assert!(problem.contains("row 1, column note"), "{problem}");
    }

    #[test]
    fn a_parquet_column_holds_its_values() {
        for (name, digits, kind) in [
            ("bigint", Digits(18, 0), "BIGINT"),
            ("numeric(30,10)", Digits(20, 10), "DECIMAL(38, 10)"),
            ("numeric", Digits(39, 0), "VARCHAR"),
            ("double precision", Digits(1, 4), "DOUBLE"),
            ("timestamp without time zone", Digits(0, 0), "TIMESTAMP"),
            ("timestamptz", Digits(0, 0), "TIMESTAMP WITH TIME ZONE"),
            ("date", Digits(0, 0), "DATE"),
            ("time", Digits(0, 0), "VARCHAR"),
            ("boolean", Digits(0, 0), "BOOLEAN"),
            ("text", Digits(0, 0), "VARCHAR"),
        ] {
            assert_eq!(parquet_type(name, digits), kind, "{name}");
        }
    }
}
