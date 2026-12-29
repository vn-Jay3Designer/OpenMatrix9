// SPDX-License-Identifier: LGPL-2.1-or-later
//! Text of a price file for Metal Weights: a note or price sheet the shop already has. Plain
//! text, Markdown, HTML, CSV/TSV, Excel (.xlsx) and OpenDocument (.ods) sheets are read here;
//! pictures and PDF go through Windows OCR ([`super::metal_price`]).
use std::io::Read;
use std::path::Path;

/// Largest price file read (a price sheet is a few kilobytes).
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SHEET_XML: u64 = 32 * 1024 * 1024;
/// All sheets of a workbook together, unpacked: a small file must not unpack to gigabytes.
const MAX_WORKBOOK_XML: u64 = 48 * 1024 * 1024;

/// What kind of price file a path is, by its extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceFileKind {
    Text,
    Html,
    Csv,
    Sheet,
    Picture,
    Pdf,
}

impl PriceFileKind {
    pub fn of(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "txt" | "md" | "text" | "json" => Self::Text,
            "htm" | "html" | "mhtml" => Self::Html,
            "csv" | "tsv" => Self::Csv,
            "xlsx" | "xlsm" | "ods" => Self::Sheet,
            "png" | "jpg" | "jpeg" | "bmp" | "gif" | "tif" | "tiff" | "webp" | "heic" => Self::Picture,
            "pdf" => Self::Pdf,
            _ => return None,
        })
    }

    /// Read by OCR (pictures, PDF pages) rather than as text.
    pub fn needs_ocr(self) -> bool { matches!(self, Self::Picture | Self::Pdf) }
}

/// The text of a price file that is not a picture: table cells are joined with " | ".
pub fn read_text(path: &Path) -> Result<String, String> {
    let kind = PriceFileKind::of(path).ok_or_else(|| "loại file này chưa đọc được (txt, csv, xlsx, ods, html, pdf, ảnh)".to_owned())?;
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MAX_FILE_BYTES { return Err("file quá lớn cho một bảng giá".into()); }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    match kind {
        PriceFileKind::Text | PriceFileKind::Html => Ok(decode(&bytes)),
        PriceFileKind::Csv => Ok(csv_to_text(&decode(&bytes))),
        PriceFileKind::Sheet => sheet_to_text(&bytes),
        PriceFileKind::Picture | PriceFileKind::Pdf => Err("ảnh và PDF được đọc bằng OCR".into()),
    }
}

/// UTF-8, UTF-16 (with BOM) or Windows-1252-ish bytes as text.
pub fn decode(bytes: &[u8]) -> String {
    match bytes {
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        [0xFE, 0xFF, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// CSV/TSV rows as "cell | cell | cell". The delimiter is the one the first lines use most
/// (Vietnamese Excel writes ';', since ',' is its decimal mark); quoted cells keep their commas.
pub fn csv_to_text(text: &str) -> String {
    let head: String = text.lines().take(5).collect::<Vec<_>>().join("\n");
    let delimiter = ['\t', ';', ','].into_iter().max_by_key(|d| head.matches(*d).count()).unwrap_or(',');
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let mut cells = Vec::new();
        let mut cell = String::new();
        let mut quoted = false;
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '"' if quoted && chars.peek() == Some(&'"') => { cell.push('"'); chars.next(); }
                '"' => quoted = !quoted,
                c if c == delimiter && !quoted => cells.push(std::mem::take(&mut cell)),
                c => cell.push(c),
            }
        }
        cells.push(cell);
        out.push_str(&cells.iter().map(|c| c.trim()).collect::<Vec<_>>().join(" | "));
        out.push('\n');
    }
    out
}

/// Every row of every sheet of an .xlsx or .ods workbook, cells joined with " | ".
pub fn sheet_to_text(bytes: &[u8]) -> Result<String, String> {
    let entries = zip_entries(bytes)?;
    let get = |name: &str| entries.iter().find(|(n, _)| n == name).map(|(_, d)| d.as_str());
    if let Some(content) = get("content.xml") {
        return Ok(ods_rows(content));
    }
    let shared = get("xl/sharedStrings.xml").map(shared_strings).unwrap_or_default();
    let mut sheets: Vec<&(String, String)> = entries.iter().filter(|(n, _)| n.starts_with("xl/worksheets/sheet") && n.ends_with(".xml")).collect();
    sheets.sort_by_key(|(n, _)| n.trim_start_matches("xl/worksheets/sheet").trim_end_matches(".xml").parse::<u32>().unwrap_or(u32::MAX));
    if sheets.is_empty() { return Err("không thấy trang tính nào trong file".into()); }
    let mut out = String::new();
    for (_, xml) in sheets {
        for row in elements(xml, "row") {
            let cells: Vec<String> = tagged(row, "c").into_iter().map(|(tag, cell)| {
                let shared_index = attribute_of(tag, "t") == Some("s");
                let inline = elements(cell, "t").into_iter().map(xml_text).collect::<String>();
                let value = elements(cell, "v").first().map(|v| xml_text(v)).unwrap_or_default();
                if shared_index { value.trim().parse::<usize>().ok().and_then(|i| shared.get(i).cloned()).unwrap_or_default() }
                else if !inline.is_empty() { inline } else { value }
            }).collect();
            if cells.iter().any(|c| !c.trim().is_empty()) {
                out.push_str(&cells.join(" | "));
                out.push('\n');
            }
        }
    }
    Ok(out)
}

fn shared_strings(xml: &str) -> Vec<String> {
    elements(xml, "si").into_iter().map(|si| elements(si, "t").into_iter().map(xml_text).collect()).collect()
}

fn ods_rows(xml: &str) -> String {
    let mut out = String::new();
    for row in elements(xml, "table:table-row") {
        let cells: Vec<String> = elements(row, "table:table-cell").into_iter()
            .map(|cell| elements(cell, "text:p").into_iter().map(xml_text).collect::<Vec<_>>().join(" ")).collect();
        if cells.iter().any(|c| !c.trim().is_empty()) { out.push_str(&cells.join(" | ")); out.push('\n'); }
    }
    out
}

/// The inner XML of every `<name …>…</name>` (empty for `<name …/>`), in order, with its start tag.
fn tagged<'a>(xml: &'a str, name: &str) -> Vec<(&'a str, &'a str)> {
    let open = format!("<{name}");
    let close = format!("</{name}>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(at) = rest.find(&open) {
        let after = &rest[at + open.len()..];
        // "<c" must not match "<col"; "<t" must not match "<table".
        if !after.starts_with(['>', ' ', '/', '\t', '\n', '\r']) { rest = after; continue; }
        let Some(tag_end) = after.find('>') else { break };
        let tag = &after[..tag_end];
        if tag.ends_with('/') { out.push((tag, "")); rest = &after[tag_end + 1..]; continue; }
        let body = &after[tag_end + 1..];
        let Some(end) = body.find(&close) else { break };
        out.push((tag, &body[..end]));
        rest = &body[end + close.len()..];
    }
    out
}

fn elements<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    tagged(xml, name).into_iter().map(|(_, inner)| inner).collect()
}

fn attribute_of<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let at = tag.find(&key)? + key.len();
    tag[at..].split('"').next()
}

fn xml_text(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut in_tag = false;
    for c in xml.chars() {
        match c { '<' => in_tag = true, '>' => in_tag = false, c if !in_tag => out.push(c), _ => {} }
    }
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// The XML/text entries of a zip archive (stored or deflated), by name.
fn zip_entries(bytes: &[u8]) -> Result<Vec<(String, String)>, String> {
    let u16_at = |at: usize| bytes.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let bad = || "file bảng tính bị hỏng hoặc không phải .xlsx/.ods".to_owned();
    let too_large = || "file bảng tính quá lớn cho một bảng giá".to_owned();
    // End of central directory: the last "PK\x05\x06".
    let eocd = (0..bytes.len().saturating_sub(21)).rev().take(70_000).find(|&i| bytes[i..].starts_with(b"PK\x05\x06")).ok_or_else(bad)?;
    let count = u16_at(eocd + 10).ok_or_else(bad)?;
    let mut at = u32_at(eocd + 16).ok_or_else(bad)?;
    let mut out = Vec::new();
    let mut left = MAX_WORKBOOK_XML;
    for _ in 0..count.min(4096) {
        if !bytes.get(at..).is_some_and(|b| b.starts_with(b"PK\x01\x02")) { return Err(bad()); }
        let method = u16_at(at + 10).ok_or_else(bad)?;
        let compressed = u32_at(at + 20).ok_or_else(bad)?;
        let size = u32_at(at + 24).ok_or_else(bad)?;
        let name_len = u16_at(at + 28).ok_or_else(bad)?;
        let extra_len = u16_at(at + 30).ok_or_else(bad)?;
        let comment_len = u16_at(at + 32).ok_or_else(bad)?;
        let local = u32_at(at + 42).ok_or_else(bad)?;
        let name = String::from_utf8_lossy(bytes.get(at + 46..at + 46 + name_len).ok_or_else(bad)?).into_owned();
        at += 46 + name_len + extra_len + comment_len;
        let wanted = name.ends_with(".xml") && (name.starts_with("xl/") || name == "content.xml");
        if !wanted || size as u64 > MAX_SHEET_XML { continue; }
        let data_at = local + 30 + u16_at(local + 26).ok_or_else(bad)? + u16_at(local + 28).ok_or_else(bad)?;
        let data = bytes.get(data_at..data_at + compressed).ok_or_else(bad)?;
        let text = match method {
            0 if data.len() as u64 > left => return Err(too_large()),
            0 => data.to_vec(),
            8 => {
                // The size in the header is only a claim; what comes out is counted.
                let mut inflated = Vec::new();
                flate2::read::DeflateDecoder::new(data).take(left + 1).read_to_end(&mut inflated).map_err(|_| bad())?;
                if inflated.len() as u64 > left { return Err(too_large()); }
                inflated
            }
            _ => continue,
        };
        left -= text.len() as u64;
        out.push((name, String::from_utf8_lossy(&text).into_owned()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zip with stored (uncompressed) entries, enough to build test workbooks.
    pub(crate) fn stored_zip(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let offset = out.len() as u32;
            let header = |sig: &[u8], central: bool| {
                let mut h = sig.to_vec();
                if central { h.extend(20u16.to_le_bytes()); }
                h.extend(20u16.to_le_bytes()); h.extend(0u16.to_le_bytes()); h.extend(0u16.to_le_bytes());
                h.extend(0u32.to_le_bytes()); h.extend(0u32.to_le_bytes());
                h.extend((data.len() as u32).to_le_bytes()); h.extend((data.len() as u32).to_le_bytes());
                h.extend((name.len() as u16).to_le_bytes()); h.extend(0u16.to_le_bytes());
                if central { h.extend([0u8; 10]); h.extend(offset.to_le_bytes()); }
                h.extend(name.as_bytes());
                h
            };
            out.extend(header(b"PK\x03\x04", false));
            out.extend(data.as_bytes());
            central.extend(header(b"PK\x01\x02", true));
        }
        let at = out.len() as u32;
        out.extend(&central);
        out.extend(b"PK\x05\x06"); out.extend([0u8; 4]);
        out.extend((entries.len() as u16).to_le_bytes()); out.extend((entries.len() as u16).to_le_bytes());
        out.extend((central.len() as u32).to_le_bytes()); out.extend(at.to_le_bytes()); out.extend(0u16.to_le_bytes());
        out
    }

    #[test]
    fn sheets_and_csv_become_rows_of_cells() {
        let xlsx = stored_zip(&[
            ("xl/sharedStrings.xml", "<sst><si><t>Loại</t></si><si><t>Bán (đ/chỉ)</t></si><si><r><t>Vàng </t></r><r><t>18K</t></r></si></sst>"),
            ("xl/worksheets/sheet1.xml", "<worksheet><cols><col min=\"1\"/></cols><sheetData><row r=\"1\"><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"B1\" t=\"s\"><v>1</v></c></row>\
                <row r=\"2\"><c r=\"A2\" t=\"s\"><v>2</v></c><c r=\"B2\"><v>9450000</v></c></row></sheetData></worksheet>"),
        ]);
        assert_eq!(sheet_to_text(&xlsx).unwrap(), "Loại | Bán (đ/chỉ)\nVàng 18K | 9450000\n");
        let ods = stored_zip(&[("content.xml", "<office:document-content><table:table><table:table-row><table:table-cell><text:p>Bạc 925</text:p></table:table-cell>\
            <table:table-cell><text:p>95.000</text:p></table:table-cell></table:table-row></table:table></office:document-content>")]);
        assert_eq!(sheet_to_text(&ods).unwrap(), "Bạc 925 | 95.000\n");
        assert_eq!(csv_to_text("Loại;Mua;Bán\n\"Vàng 18K; Ý\";8.900.000;9.450.000\n"), "Loại | Mua | Bán\nVàng 18K; Ý | 8.900.000 | 9.450.000\n");
        assert_eq!(csv_to_text("a,\"9,450,000\",b\n"), "a | 9,450,000 | b\n");
        assert!(sheet_to_text(b"not a zip").is_err());
        // Many entries that unpack to more than a price sheet ever holds.
        let big = "x".repeat(1024 * 1024);
        let names: Vec<String> = (0..60).map(|i| format!("xl/worksheets/sheet{i}.xml")).collect();
        let bomb = stored_zip(&names.iter().map(|n| (n.as_str(), big.as_str())).collect::<Vec<_>>());
        assert!(sheet_to_text(&bomb).unwrap_err().contains("quá lớn"));
        assert_eq!(PriceFileKind::of(Path::new("C:/x/Bảng giá.XLSX")), Some(PriceFileKind::Sheet));
        assert!(PriceFileKind::of(Path::new("a.pdf")).unwrap().needs_ocr());
        assert_eq!(decode(&[0xFF, 0xFE, b'V', 0, 0xE0, 0]), "Và");
    }
}
