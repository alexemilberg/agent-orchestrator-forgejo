//! The text of attached files agents cannot read as they are: Office
//! documents (`.docx`, `.xlsx`, `.pptx`), OpenDocument (`.odt`, `.ods`,
//! `.odp`) and zips. All are zip archives, read here without unpacking
//! anything to disk.
//!
//! The files come from anywhere, so reading is bounded: how much is inflated
//! and how much text is kept. A file that is not what its name says gives no
//! text; the agent still has the file itself.

use std::collections::HashMap;
use std::io::{Cursor, Read};

use zip::ZipArchive;

/// The most inflated from one file, over all its entries.
const MAX_INFLATED: u64 = 100 * 1024 * 1024;
/// The most text kept.
const MAX_TEXT: usize = 5 * 1024 * 1024;
/// A zip's text file longer than this is only listed.
const MAX_ZIP_ENTRY: u64 = 1024 * 1024;
/// The most of a zip's files listed.
const MAX_ZIP_ENTRIES: usize = 5000;
/// The columns a sheet can have.
const MAX_COLUMNS: usize = 16_384;
/// The most times one stored row is repeated.
const MAX_ROW_RUN: usize = 1000;
/// The longest entity looked for (`&#x10FFFF;`), from its `&` to its `;`.
const MAX_ENTITY: usize = 12;

type Archive<'a> = ZipArchive<Cursor<&'a [u8]>>;

/// The text of a file, by its name's extension; none for other files.
pub fn extract(name: &str, data: &[u8]) -> Option<String> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    let read: fn(&mut Book) -> Option<()> = match ext.as_str() {
        "docx" | "docm" => docx,
        "xlsx" | "xlsm" => xlsx,
        "pptx" | "pptm" => pptx,
        "odt" | "odp" => |b| open_document(b, false),
        "ods" => |b| open_document(b, true),
        "zip" => zip_files,
        _ => return None,
    };
    let mut book = Book {
        zip: ZipArchive::new(Cursor::new(data)).ok()?,
        budget: MAX_INFLATED,
        out: String::new(),
    };
    read(&mut book)?;
    let mut out = book.out;
    if out.len() > MAX_TEXT {
        let end = (0..=MAX_TEXT).rev().find(|i| out.is_char_boundary(*i))?;
        out.truncate(end);
        out.push_str("\n[the rest is left out]\n");
    }
    (!out.trim().is_empty()).then_some(out)
}

struct Book<'a> {
    zip: Archive<'a>,
    /// What may still be inflated.
    budget: u64,
    out: String,
}

impl Book<'_> {
    fn full(&self) -> bool {
        self.out.len() > MAX_TEXT || self.budget == 0
    }

    /// An entry's text, as far as the budget goes.
    fn part(&mut self, name: &str) -> Option<String> {
        let entry = self.zip.by_name(name).ok()?;
        let mut bytes = Vec::new();
        entry.take(self.budget).read_to_end(&mut bytes).ok()?;
        self.budget -= bytes.len() as u64;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// `<prefix><n>.xml` entries, by number.
    fn numbered(&self, prefix: &str) -> Vec<String> {
        let mut found: Vec<(u32, String)> = self
            .zip
            .file_names()
            .filter_map(|n| {
                let number = n.strip_prefix(prefix)?.strip_suffix(".xml")?;
                Some((number.parse().ok()?, n.to_string()))
            })
            .collect();
        found.sort();
        found.into_iter().map(|(_, n)| n).collect()
    }
}

fn docx(b: &mut Book) -> Option<()> {
    let xml = b.part("word/document.xml")?;
    paragraphs(&xml, &mut b.out);
    for (title, part) in [
        ("Footnotes", "word/footnotes.xml"),
        ("Comments", "word/comments.xml"),
    ] {
        if let Some(xml) = b.part(part) {
            let mut text = String::new();
            paragraphs(&xml, &mut text);
            if !text.trim().is_empty() {
                b.out.push_str(&format!("\n{title}:\n{text}"));
            }
        }
    }
    Some(())
}

fn pptx(b: &mut Book) -> Option<()> {
    let mut slides = slide_order(b);
    if slides.is_empty() {
        slides = b.numbered("ppt/slides/slide");
    }
    if slides.is_empty() {
        return None;
    }
    for (i, slide) in slides.iter().enumerate() {
        if b.full() {
            break;
        }
        let Some(xml) = b.part(slide) else { continue };
        b.out.push_str(&format!("--- Slide {} ---\n", i + 1));
        paragraphs(&xml, &mut b.out);
    }
    Some(())
}

/// The slides as they are shown: a reordered deck can keep its parts' numbers.
fn slide_order(b: &mut Book) -> Vec<String> {
    let presentation = b.part("ppt/presentation.xml").unwrap_or_default();
    let targets = relationships(b, "ppt/", "ppt/_rels/presentation.xml.rels");
    let mut slides = Vec::new();
    scan(&presentation, |piece| {
        if let Piece::Open {
            name: "sldId",
            attrs,
            ..
        } = piece
            && let Some(path) = attr(attrs, "r:id").and_then(|id| targets.get(&id))
        {
            slides.push(path.clone());
        }
        true
    });
    slides
}

/// The parts a relationships part names, by id. Targets are relative to
/// `base`, or from the archive's root.
fn relationships(b: &mut Book, base: &str, part: &str) -> HashMap<String, String> {
    let xml = b.part(part).unwrap_or_default();
    let mut targets = HashMap::new();
    scan(&xml, |piece| {
        if let Piece::Open {
            name: "Relationship",
            attrs,
            ..
        } = piece
            && let (Some(id), Some(target)) = (attr(attrs, "Id"), attr(attrs, "Target"))
        {
            let path = match target.strip_prefix('/') {
                Some(rooted) => rooted.to_string(),
                None => format!("{base}{target}"),
            };
            targets.insert(id, path);
        }
        true
    });
    targets
}

/// Office's text runs (`<w:t>`, `<a:t>`), a line per paragraph.
fn paragraphs(xml: &str, out: &mut String) {
    let (mut in_text, mut in_stops) = (false, false);
    scan(xml, |piece| {
        match piece {
            // Where a paragraph's tab stops are, not tabs in its text.
            Piece::Open {
                name: "tabs" | "tabLst",
                closed,
                ..
            } => in_stops = !closed,
            Piece::Close("tabs" | "tabLst") => in_stops = false,
            Piece::Open {
                name: "t", closed, ..
            } => in_text = !closed,
            Piece::Close("t") => in_text = false,
            Piece::Open {
                name: "tab",
                closed: true,
                ..
            } if !in_stops => out.push('\t'),
            Piece::Open {
                name: "br" | "cr", ..
            }
            | Piece::Close("p") => out.push('\n'),
            Piece::Text(text) if in_text => out.push_str(&unescape(text)),
            _ => {}
        }
        out.len() <= MAX_TEXT
    });
}

fn open_document(b: &mut Book, sheet: bool) -> Option<()> {
    let xml = b.part("content.xml")?;
    if sheet {
        sheets(&xml, &mut b.out);
        return Some(());
    }
    let out = &mut b.out;
    let mut in_body = false;
    scan(&xml, |piece| {
        match piece {
            Piece::Open { name: "body", .. } => in_body = true,
            Piece::Open { name: "tab", .. } => out.push('\t'),
            Piece::Open { name: "s", .. } => out.push(' '),
            Piece::Open {
                name: "line-break", ..
            }
            | Piece::Close("p" | "h") => out.push('\n'),
            Piece::Text(text) if in_body => out.push_str(&unescape(text)),
            _ => {}
        }
        out.len() <= MAX_TEXT
    });
    Some(())
}

/// An OpenDocument spreadsheet's sheets. A run of equal (often empty) cells or
/// rows is stored once with a count; empty ones at the end are left out.
fn sheets(xml: &str, out: &mut String) {
    let mut row = String::new();
    let mut cell = String::new();
    let (mut in_cell, mut in_note) = (false, false);
    let (mut cell_count, mut row_count) = (1, 1);
    // Empty cells and rows not written yet: only if something follows.
    let (mut empty_cells, mut empty_rows) = (0, 0);
    let count = |attrs: &str, name: &str, most: usize| {
        attr(attrs, name)
            .and_then(|n| n.parse::<usize>().ok())
            .map_or(1, |n| n.clamp(1, most))
    };
    scan(xml, |piece| {
        let mut cell_ends = false;
        match piece {
            Piece::Open {
                name: "table",
                attrs,
                ..
            } => {
                if let Some(name) = attr(attrs, "table:name") {
                    out.push_str(&format!("--- Sheet {name} ---\n"));
                }
                empty_rows = 0;
            }
            Piece::Open {
                name: "table-row",
                attrs,
                ..
            } => {
                row_count = count(attrs, "table:number-rows-repeated", MAX_ROW_RUN);
                row.clear();
                empty_cells = 0;
            }
            Piece::Open {
                name: "table-cell" | "covered-table-cell",
                attrs,
                closed,
            } => {
                cell_count = count(attrs, "table:number-columns-repeated", MAX_COLUMNS);
                cell.clear();
                in_cell = !closed;
                cell_ends = closed;
            }
            Piece::Close("table-cell" | "covered-table-cell") => {
                in_cell = false;
                cell_ends = true;
            }
            // A comment on the cell, not its value.
            Piece::Open {
                name: "annotation",
                closed,
                ..
            } => in_note = !closed,
            Piece::Close("annotation") => in_note = false,
            Piece::Open {
                name: "s" | "tab" | "line-break",
                ..
            }
            | Piece::Close("p")
                if in_cell && !in_note =>
            {
                cell.push(' ');
            }
            Piece::Text(text) if in_cell && !in_note => cell.push_str(&unescape(text)),
            Piece::Close("table-row") => {
                if row.is_empty() {
                    empty_rows = (empty_rows + row_count).min(MAX_ROW_RUN);
                } else {
                    out.extend(std::iter::repeat_n('\n', empty_rows));
                    empty_rows = 0;
                    for _ in 0..row_count {
                        out.push_str(&row);
                        out.push('\n');
                        if out.len() > MAX_TEXT {
                            break;
                        }
                    }
                }
            }
            _ => {}
        }
        if cell_ends {
            let value = cell.trim();
            if value.is_empty() {
                empty_cells = (empty_cells + cell_count).min(MAX_COLUMNS);
            } else {
                for _ in 0..cell_count {
                    // Each cell ends with a tab, as in `sheet_rows`.
                    row.extend(std::iter::repeat_n('\t', empty_cells));
                    empty_cells = 0;
                    row.extend(value.chars().map(|c| {
                        if matches!(c, '\t' | '\n' | '\r') {
                            ' '
                        } else {
                            c
                        }
                    }));
                    row.push('\t');
                    if row.len() > MAX_TEXT {
                        break;
                    }
                }
            }
        }
        out.len() <= MAX_TEXT && row.len() <= MAX_TEXT
    });
}

fn xlsx(b: &mut Book) -> Option<()> {
    let workbook = b.part("xl/workbook.xml")?;
    let targets = relationships(b, "xl/", "xl/_rels/workbook.xml.rels");
    let mut sheets: Vec<(String, String)> = Vec::new();
    scan(&workbook, |piece| {
        if let Piece::Open {
            name: "sheet",
            attrs,
            ..
        } = piece
            && let (Some(name), Some(id)) = (attr(attrs, "name"), attr(attrs, "r:id"))
            && let Some(path) = targets.get(&id)
        {
            sheets.push((name, path.clone()));
        }
        true
    });
    let shared = b
        .part("xl/sharedStrings.xml")
        .map(|xml| shared_strings(&xml))
        .unwrap_or_default();
    b.out
        .push_str("Cells are separated by tabs. Dates may show as Excel's day numbers.\n");
    for (name, path) in sheets {
        if b.full() {
            break;
        }
        // A chart sheet, or one that is missing: the others still count.
        let Some(xml) = b.part(&path) else { continue };
        b.out.push_str(&format!("--- Sheet {name} ---\n"));
        sheet_rows(&xml, &shared, &mut b.out);
    }
    Some(())
}

fn shared_strings(xml: &str) -> Vec<String> {
    let mut all = Vec::new();
    let mut current = String::new();
    let (mut in_text, mut phonetic) = (false, false);
    scan(xml, |piece| {
        match piece {
            Piece::Open {
                name: "si", closed, ..
            } => {
                current.clear();
                if closed {
                    all.push(String::new());
                }
            }
            Piece::Close("si") => all.push(std::mem::take(&mut current)),
            // How to pronounce the text, not the text.
            Piece::Open {
                name: "rPh",
                closed,
                ..
            } => phonetic = !closed,
            Piece::Close("rPh") => phonetic = false,
            Piece::Open {
                name: "t", closed, ..
            } => in_text = !closed,
            Piece::Close("t") => in_text = false,
            Piece::Text(text) if in_text && !phonetic => current.push_str(&unescape(text)),
            _ => {}
        }
        true
    });
    all
}

fn sheet_rows(xml: &str, shared: &[String], out: &mut String) {
    let mut column = 0;
    let mut kind = String::new();
    let mut value = String::new();
    let mut in_value = false;
    scan(xml, |piece| {
        match piece {
            Piece::Open { name: "row", .. } => column = 0,
            Piece::Close("row") => out.push('\n'),
            Piece::Open {
                name: "c",
                attrs,
                closed,
            } => {
                // Empty cells are left out of the file: keep the columns lined up.
                let at = attr(attrs, "r")
                    .and_then(|r| column_of(&r))
                    .unwrap_or(column);
                while column < at {
                    out.push('\t');
                    column += 1;
                }
                kind = attr(attrs, "t").unwrap_or_default();
                value.clear();
                if closed {
                    out.push('\t');
                    column += 1;
                }
            }
            Piece::Open {
                name: "v" | "t",
                closed,
                ..
            } => in_value = !closed,
            Piece::Close("v" | "t") => in_value = false,
            Piece::Text(text) if in_value => value.push_str(&unescape(text)),
            Piece::Close("c") => {
                let text = match kind.as_str() {
                    "s" => value
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| shared.get(i))
                        .map_or("", String::as_str),
                    "b" if value == "1" => "TRUE",
                    "b" => "FALSE",
                    _ => value.as_str(),
                };
                // A cell's own tabs and line breaks would look like more cells.
                out.extend(text.chars().map(|c| {
                    if matches!(c, '\t' | '\n' | '\r') {
                        ' '
                    } else {
                        c
                    }
                }));
                out.push('\t');
                column += 1;
            }
            _ => {}
        }
        out.len() <= MAX_TEXT
    });
}

/// The column (from 0) of a cell's reference such as `AB12`.
fn column_of(reference: &str) -> Option<usize> {
    let mut column = 0usize;
    for c in reference.bytes().take_while(u8::is_ascii_alphabetic) {
        column = column * 26 + usize::from(c.to_ascii_uppercase() - b'A') + 1;
        if column > MAX_COLUMNS {
            return None;
        }
    }
    column.checked_sub(1)
}

/// What is in a zip, then the text files' contents.
fn zip_files(b: &mut Book) -> Option<()> {
    let count = b.zip.len();
    let mut texts = String::new();
    b.out.push_str(&format!("{count} entries:\n"));
    for i in 0..count.min(MAX_ZIP_ENTRIES) {
        // An encrypted entry, or one packed in a way we do not read, is only listed.
        let listed = b.zip.by_index_raw(i).ok().map(|e| {
            (
                e.name().replace(char::is_control, "_"),
                e.size(),
                e.is_dir(),
            )
        });
        let Some((name, size, dir)) = listed else {
            continue;
        };
        if dir {
            continue;
        }
        b.out.push_str(&format!("- {name} ({size} bytes)\n"));
        if size > MAX_ZIP_ENTRY || texts.len() > MAX_TEXT || b.budget == 0 {
            continue;
        }
        let Ok(entry) = b.zip.by_index(i) else {
            continue;
        };
        let mut bytes = Vec::new();
        // The size above is only what the zip claims.
        if entry
            .take(MAX_ZIP_ENTRY.min(b.budget))
            .read_to_end(&mut bytes)
            .is_err()
        {
            continue;
        }
        b.budget -= bytes.len() as u64;
        if let Ok(text) = String::from_utf8(bytes)
            && !text.contains('\0')
            && !text.is_empty()
        {
            texts.push_str(&format!("\n--- {name} ---\n{text}\n"));
        }
    }
    if count > MAX_ZIP_ENTRIES {
        b.out.push_str("[more entries are left out]\n");
    }
    b.out.push_str(&texts);
    Some(())
}

// ── XML ─────────────────────────────────────────────────────────────────────

/// A piece of an XML document; names are without their namespace prefix.
enum Piece<'a> {
    Open {
        name: &'a str,
        attrs: &'a str,
        /// `<name/>`: no closing tag follows.
        closed: bool,
    },
    Close(&'a str),
    /// Text between tags, still escaped.
    Text(&'a str),
}

/// Walks `xml`'s tags and text until its end or until `f` says to stop.
/// Enough for the machine-written XML of documents: no DTDs are read, so no
/// entity expands to anything but a character.
fn scan<'a>(xml: &'a str, mut f: impl FnMut(Piece<'a>) -> bool) {
    let mut rest = xml;
    while !rest.is_empty() {
        let Some(open) = rest.find('<') else {
            f(Piece::Text(rest));
            return;
        };
        if open > 0 && !f(Piece::Text(&rest[..open])) {
            return;
        }
        rest = &rest[open..];
        let skip = if rest.starts_with("<!--") {
            Some("-->")
        } else if rest.starts_with("<?") {
            Some("?>")
        } else {
            None
        };
        if let Some(end) = skip {
            match rest.find(end) {
                Some(at) => rest = &rest[at + end.len()..],
                None => return,
            }
            continue;
        }
        let Some(end) = tag_end(rest) else { return };
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        let keep = if let Some(name) = tag.strip_prefix('/') {
            f(Piece::Close(local(name.trim())))
        } else if tag.starts_with('!') {
            true
        } else {
            let closed = tag.ends_with('/');
            let tag = tag.strip_suffix('/').unwrap_or(tag);
            let (name, attrs) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
            f(Piece::Open {
                name: local(name),
                attrs,
                closed,
            })
        };
        if !keep {
            return;
        }
    }
}

/// Where the tag starting `s` ends: its `>`, not one in a quoted value.
fn tag_end(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, b) in s.bytes().enumerate() {
        match (quote, b) {
            (None, b'>') => return Some(i),
            (None, b'"' | b'\'') => quote = Some(b),
            (Some(q), b) if q == b => quote = None,
            _ => {}
        }
    }
    None
}

fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

/// An attribute's value, by its full name.
fn attr(attrs: &str, name: &str) -> Option<String> {
    let mut rest = attrs;
    loop {
        let (key, after) = rest.split_once('=')?;
        let after = after.trim_start();
        let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (value, next) = after[1..].split_once(quote)?;
        if key.trim() == name {
            return Some(unescape(value));
        }
        rest = next;
    }
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // Only as far as an entity goes: a run of bare `&`s must not be
        // searched to its end once for each.
        let end = rest.bytes().take(MAX_ENTITY).position(|b| b == b';');
        let found = end.and_then(|end| {
            let c = match &rest[1..end] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                entity => {
                    let number = entity.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, end))
        });
        match found {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn zipped(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn a_word_document_is_its_paragraphs() {
        let doc = br#"<?xml version="1.0"?><w:document><w:body>
            <w:p><w:r><w:t>Fish &amp; chips</w:t></w:r><w:r><w:tab/><w:t xml:space="preserve"> now</w:t></w:r></w:p>
            <w:p><w:r><w:instrText>PAGE</w:instrText><w:t>&#229;</w:t></w:r></w:p></w:body></w:document>"#;
        let data = zipped(&[("word/document.xml", doc)]);
        assert_eq!(
            extract("a.DOCX", &data).unwrap(),
            "Fish & chips\t now\n\u{e5}\n"
        );
    }

    #[test]
    fn a_workbook_is_its_sheets_with_the_columns_lined_up() {
        let data = zipped(&[
            ("xl/workbook.xml", br#"<workbook><sheets><sheet name="A &gt; B" sheetId="1" r:id="rId2"/><sheet name="Two" sheetId="2" r:id="rId1"/></sheets></workbook>"#),
            ("xl/_rels/workbook.xml.rels", br#"<Relationships><Relationship Id="rId1" Target="/xl/worksheets/sheet1.xml"/><Relationship Id="rId2" Target="worksheets/sheet2.xml"/></Relationships>"#),
            ("xl/sharedStrings.xml", b"<sst><si><t>name</t></si><si><r><t>two </t></r><r><t>runs</t></r></si></sst>"),
            ("xl/worksheets/sheet1.xml", br#"<worksheet><sheetData><row><c r="A1" t="b"><v>1</v></c></row></sheetData></worksheet>"#),
            ("xl/worksheets/sheet2.xml", br#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c></row><row r="2"><c r="B2"><f>1+1</f><v>2</v></c><c r="C2" t="inlineStr"><is><t>in	line</t></is></c></row></sheetData></worksheet>"#),
        ]);
        let text = extract("book.xlsx", &data).unwrap();
        let (_, sheets) = text.split_once('\n').unwrap();
        assert_eq!(
            sheets,
            "--- Sheet A > B ---\nname\t\ttwo runs\t\n\t2\tin line\t\n--- Sheet Two ---\nTRUE\t\n"
        );
    }

    #[test]
    fn slides_are_in_their_order() {
        let slide = |t: &str| format!("<p:sld><a:p><a:r><a:t>{t}</a:t></a:r></a:p></p:sld>");
        let (one, two, ten) = (slide("one"), slide("two"), slide("ten"));
        let data = zipped(&[
            ("ppt/slides/slide10.xml", ten.as_bytes()),
            ("ppt/slides/slide2.xml", two.as_bytes()),
            ("ppt/slides/slide1.xml", one.as_bytes()),
        ]);
        assert_eq!(
            extract("d.pptx", &data).unwrap(),
            "--- Slide 1 ---\none\n--- Slide 2 ---\ntwo\n--- Slide 3 ---\nten\n"
        );
    }

    #[test]
    fn open_documents_are_read_too() {
        let text = b"<office:document><office:styles>no</office:styles><office:body><text:h>Title</text:h><text:p>a<text:tab/>b</text:p></office:body></office:document>";
        let data = zipped(&[("content.xml", text)]);
        assert_eq!(extract("a.odt", &data).unwrap(), "Title\na\tb\n");
        let sheet = br#"<office:body><table:table table:name="S"><table:table-row><table:table-cell><text:p>1</text:p></table:table-cell><table:table-cell/></table:table-row></table:table></office:body>"#;
        let data = zipped(&[("content.xml", sheet)]);
        assert_eq!(extract("a.ods", &data).unwrap(), "--- Sheet S ---\n1\t\n");
    }

    #[test]
    fn repeated_cells_and_rows_keep_their_places() {
        let sheet = br#"<office:body><table:table table:name="S">
            <table:table-row><table:table-cell><text:p>Name</text:p></table:table-cell><table:table-cell table:number-columns-repeated="3"/><table:table-cell><office:annotation><text:p>note</text:p></office:annotation><text:p>Total</text:p></table:table-cell><table:table-cell table:number-columns-repeated="16000"/></table:table-row>
            <table:table-row table:number-rows-repeated="2"><table:table-cell table:number-columns-repeated="16384"/></table:table-row>
            <table:table-row table:number-rows-repeated="2"><table:covered-table-cell/><table:table-cell table:number-columns-repeated="3"><text:p>5</text:p></table:table-cell></table:table-row>
            <table:table-row table:number-rows-repeated="1048000"><table:table-cell/></table:table-row>
        </table:table></office:body>"#;
        let data = zipped(&[("content.xml", sheet)]);
        assert_eq!(
            extract("a.ods", &data).unwrap(),
            "--- Sheet S ---\nName\t\t\t\tTotal\t\n\n\n\t5\t5\t5\t\n\t5\t5\t5\t\n"
        );
        // Repeats of a long cell stop at the limit.
        let long = "x".repeat(1024 * 1024);
        let sheet = format!(
            r#"<table:table-row table:number-rows-repeated="1000"><table:table-cell table:number-columns-repeated="16384"><text:p>{long}</text:p></table:table-cell></table:table-row>"#
        );
        let data = zipped(&[("content.xml", sheet.as_bytes())]);
        assert!(extract("a.ods", &data).is_none_or(|t| t.len() < MAX_TEXT + 100));
    }

    #[test]
    fn slides_follow_the_presentation_not_their_numbers() {
        let slide = |t: &str| {
            format!(
                "<a:p><a:pPr><a:tabLst><a:tab pos=\"1\"/></a:tabLst></a:pPr><a:t>{t}</a:t></a:p>"
            )
        };
        let data = zipped(&[
            ("ppt/presentation.xml", br#"<p:sldIdLst><p:sldId id="256" r:id="rId9"/><p:sldId id="257" r:id="rId2"/></p:sldIdLst>"#),
            ("ppt/_rels/presentation.xml.rels", br#"<Relationship Id="rId2" Target="slides/slide1.xml"/><Relationship Id="rId9" Target="slides/slide5.xml"/>"#),
            ("ppt/slides/slide1.xml", slide("second").as_bytes()),
            ("ppt/slides/slide5.xml", slide("first").as_bytes()),
        ]);
        assert_eq!(
            extract("d.pptx", &data).unwrap(),
            "--- Slide 1 ---\nfirst\n--- Slide 2 ---\nsecond\n"
        );
    }

    #[test]
    fn tab_stops_are_not_tabs() {
        let doc = br#"<w:p><w:pPr><w:tabs><w:tab w:val="left" w:pos="440"/><w:tab w:val="right" w:pos="9350"/></w:tabs></w:pPr><w:r><w:t>One</w:t><w:tab/><w:t>1</w:t></w:r></w:p>"#;
        let data = zipped(&[("word/document.xml", doc)]);
        assert_eq!(extract("a.docx", &data).unwrap(), "One\t1\n");
    }

    #[test]
    fn a_run_of_ampersands_is_read_in_a_moment() {
        // Quadratic, this would take hours.
        let text = "&".repeat(20 * 1024 * 1024);
        let started = std::time::Instant::now();
        assert_eq!(unescape(&text).len(), text.len());
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        assert_eq!(
            unescape("&#x10FFFF;&\u{e5}\u{e5}\u{e5}\u{e5}\u{e5}\u{e5};&bad;"),
            "\u{10FFFF}&\u{e5}\u{e5}\u{e5}\u{e5}\u{e5}\u{e5};&bad;"
        );
    }

    #[test]
    fn a_zip_lists_its_files_with_the_text_ones() {
        let data = zipped(&[("src/a.txt", b"hello"), ("b.bin", &[0, 159, 146, 150])]);
        assert_eq!(
            extract("x.zip", &data).unwrap(),
            "2 entries:\n- src/a.txt (5 bytes)\n- b.bin (4 bytes)\n\n--- src/a.txt ---\nhello\n"
        );
    }

    #[test]
    fn a_huge_document_is_cut_and_a_false_one_gives_nothing() {
        let body = format!("<w:p><w:t>{}</w:t></w:p>", "å".repeat(MAX_TEXT));
        let data = zipped(&[("word/document.xml", body.as_bytes())]);
        let text = extract("a.docx", &data).unwrap();
        assert!(text.len() < MAX_TEXT + 100);
        assert!(text.ends_with("[the rest is left out]\n"));

        assert_eq!(extract("a.docx", b"not a zip"), None);
        assert_eq!(extract("a.docx", &zipped(&[("other", b"x")])), None);
        assert_eq!(extract("a.pdf", b"%PDF"), None);
        assert_eq!(extract("noext", b"x"), None);
        // Broken XML ends the text; it does not fail or loop.
        let data = zipped(&[("word/document.xml", b"<w:t>ok</w:t><w:p a=\"")]);
        assert_eq!(extract("a.docx", &data).unwrap(), "ok");
    }
}
