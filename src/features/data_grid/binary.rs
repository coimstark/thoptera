//! Bytes in a cell: what they are, how they look, and the way from and to a file.

use gpui_kit::{App, Context, Entity, Window};
use prism_ui::prelude::Status;

use super::{CellCoord, DataGridViewState};
use crate::components::toast;
use crate::platform::files::{choose_file, choose_new_file};

/// A statement carries the bytes as text of twice the size. More than this belongs into a program of its own.
const LARGEST_FILE: u64 = 32 * 1024 * 1024;

/// The bytes of a cell, which the drivers send as `0x…` or `\x…`. `None` if it holds anything else,
/// so that text or a shortened value is never written to a file as if it were the content.
pub fn bytes_of(value: &serde_json::Value) -> Option<Vec<u8>> {
    let text = value.as_str()?;
    let digits = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).or_else(|| text.strip_prefix("\\x"))?;
    if digits.len() % 2 != 0 {
        return None;
    }
    let digit = |byte: u8| char::from(byte).to_digit(16).map(|digit| digit as u8);
    digits.as_bytes().chunks(2).map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?)).collect()
}

/// `0x…`, which DBX writes for every database in its own notation.
pub fn text_of(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(2 + bytes.len() * 2);
    text.push_str("0x");
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// The kind of file by its first bytes, and its usual ending.
pub fn kind_of(bytes: &[u8]) -> (&'static str, &'static str) {
    const KNOWN: [(&[u8], &str, &str); 9] = [
        (b"\x89PNG\r\n\x1a\n", "PNG image", "png"),
        (b"\xff\xd8\xff", "JPEG image", "jpg"),
        (b"GIF8", "GIF image", "gif"),
        (b"%PDF-", "PDF document", "pdf"),
        (b"PK\x03\x04", "ZIP archive or Office document", "zip"),
        (b"\x1f\x8b", "gzip data", "gz"),
        (b"SQLite format 3\0", "SQLite database", "sqlite"),
        (b"PAR1", "Parquet file", "parquet"),
        (b"BM", "BMP image", "bmp"),
    ];
    KNOWN
        .iter()
        .find(|(start, ..)| bytes.starts_with(start))
        .map_or(("Binary data", "bin"), |(_, name, ending)| (name, ending))
}

/// The first bytes as numbers and characters, 16 to a line.
pub fn dump(bytes: &[u8]) -> String {
    const SHOWN: usize = 512;
    let mut lines = vec![format!("{}, {} bytes", kind_of(bytes).0, bytes.len())];
    for (line, chunk) in bytes[..bytes.len().min(SHOWN)].chunks(16).enumerate() {
        let numbers: Vec<_> = chunk.iter().map(|byte| format!("{byte:02x}")).collect();
        let characters: String =
            chunk.iter().map(|byte| if (32..127).contains(byte) { char::from(*byte) } else { '.' }).collect();
        lines.push(format!("{:06x}  {:<47}  {characters}", line * 16, numbers.join(" ")));
    }
    if bytes.len() > SHOWN {
        lines.push(format!("… {} more bytes. Save the value to see all of it.", bytes.len() - SHOWN));
    }
    lines.join("\n")
}

/// Indents XML. The text stays as it is if it is not well-formed.
pub fn indented_xml(text: &str) -> Result<String, String> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(text);
    let mut writer = quick_xml::Writer::new_with_indent(Vec::new(), b' ', 2);
    let mut open = 0usize;
    loop {
        let event = reader.read_event().map_err(|e| format!("Not well-formed XML: {e}"))?;
        match &event {
            Event::Eof if open == 0 => break,
            Event::Eof => return Err("Not well-formed XML: an element is not closed.".into()),
            Event::Start(_) => open += 1,
            Event::End(_) => open = open.saturating_sub(1),
            // Only the space between elements goes.
            Event::Text(text) if text.iter().all(u8::is_ascii_whitespace) => continue,
            _ => {}
        }
        writer.write_event(event).map_err(|e| e.to_string())?;
    }
    String::from_utf8(writer.into_inner()).map_err(|e| e.to_string())
}

/// Asks where, and writes the content there.
pub fn save_to_file(value: &serde_json::Value, column: &str, window: &mut Window, cx: &mut App) {
    let Some(bytes) = bytes_of(value) else {
        toast(window, cx, Status::Warning, "This value has no bytes to save", None);
        return;
    };
    let chosen = choose_new_file(&format!("{column}.{}", kind_of(&bytes).1), window, cx);
    window
        .spawn(cx, async move |cx| {
            let Some(path) = chosen.await else { return };
            let size = bytes.len();
            let target = path.clone();
            let written = cx.background_executor().spawn(async move { std::fs::write(target, bytes) }).await;
            let _ = cx.update(|window, cx| match written {
                Ok(()) => {
                    let detail = format!("{size} bytes in {}", path.display());
                    toast(window, cx, Status::Success, "Value saved", Some(detail.into()));
                }
                Err(e) => toast(window, cx, Status::Danger, "The value was not saved", Some(e.to_string().into())),
            });
        })
        .detach();
}

/// Stages the content of a chosen file as the value of a cell.
pub fn load_from_file(grid: &Entity<DataGridViewState>, cell: CellCoord, window: &mut Window, cx: &mut App) {
    let chosen = choose_file("Choose the new content", window, cx);
    let grid = grid.downgrade();
    window
        .spawn(cx, async move |cx| {
            let Some(path) = chosen.await else { return };
            let read = cx
                .background_executor()
                .spawn(async move {
                    let size = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
                    if size > LARGEST_FILE {
                        return Err(format!("The file has {} MB. Up to 32 MB can be edited here.", size >> 20));
                    }
                    std::fs::read(&path).map(|bytes| text_of(&bytes)).map_err(|e| e.to_string())
                })
                .await;
            let _ = cx.update(|window, cx| match read {
                Ok(text) => {
                    let _ = grid.update(cx, |grid: &mut DataGridViewState, cx: &mut Context<_>| {
                        grid.stage_value(cell.row, cell.col, text.into(), window, cx);
                    });
                }
                Err(problem) => toast(window, cx, Status::Danger, "The file was not read", Some(problem.into())),
            });
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bytes_go_there_and_back() {
        for bytes in [&b""[..], b"\x00\xff\x10", b"\x89PNG\r\n\x1a\n"] {
            assert_eq!(bytes_of(&json!(text_of(bytes))).as_deref(), Some(bytes));
        }
        assert_eq!(bytes_of(&json!("\\x00Ab")), Some(vec![0, 0xab]));
        for other in [json!("0x123"), json!("0xzz"), json!("text"), json!(12), json!(null), json!("0x12…")] {
            assert_eq!(bytes_of(&other), None, "{other}");
        }
        let shown = dump(&[0x41; 600]);
        assert!(
            shown.starts_with("Binary data, 600 bytes\n000000  41 41") && shown.contains("88 more bytes"),
            "{shown}"
        );
    }

    #[test]
    fn xml_is_indented_and_never_changed_when_it_is_broken() {
        let xml = "<a x=\"1\"><b>two  words</b><c/></a>";
        assert_eq!(indented_xml(xml).unwrap(), "<a x=\"1\">\n  <b>two  words</b>\n  <c/>\n</a>");
        assert!(indented_xml("<a><b></a>").is_err());
        assert!(indented_xml("<a>").is_err());
    }
}
