// SPDX-License-Identifier: LGPL-2.1-or-later
//! Gold prices per chỉ (3.75 g) for Tools > Metal Weights.
//!
//! Online sources publish jewellery gold ("nữ trang") by fineness. A metal row takes the quote
//! whose fineness is nearest its own, within 10‰ (14K: SJC 58.3 %, PNJ 585, Mi Hồng 580).
//! Domestic shops do not publish silver or platinum, so with a domestic source those are typed.
//! World sources (Gold-API, Swissquote) give the raw metal value of gold, silver and platinum:
//! spot USD per troy ounce × the Vietcombank USD sell rate × metal content, with no making charge.
//! A pasted link or a picture of a price board is read as text ([`parse_text`]). A shop override
//! typed in the panel always wins.
use crate::{Error, Result};

/// Prices older than this are shown as stale ("giá giờ cũ").
pub const STALE_AFTER_SECONDS: u64 = 3600;
/// A row uses a quote whose fineness is within this many parts per thousand.
/// (SJC lists 58.3 % for 14K, PNJ 585, Mi Hồng 580; 10K is 417 / 416 / 410.)
pub const FINENESS_MATCH_PERMILLE: u16 = 10;

/// Where gold prices come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum PriceSource {
    /// SJC jewellery table (sjc.com.vn), 99.99 / 99 / 75 / 68 / 61 / 58.3 / 41.7 %.
    #[default]
    Sjc,
    /// PNJ table (pnj.io), 999.9 … 333 (8K).
    Pnj,
    /// Mi Hồng (mihong.com), đồng per chỉ: 999, 985, 980, 750, 680, 610, 580, 410.
    MiHong,
    /// World spot from gold-api.com (XAU, XAG, XPT) × Vietcombank USD.
    GoldApi,
    /// World spot from Swissquote (XAU, XAG, XPT bid/ask) × Vietcombank USD.
    Swissquote,
    /// Any web page with a price board: its text is read for karat rows.
    Link,
    /// A picture of a price board, read with the system OCR.
    Image,
    /// Typed by the user only.
    Manual,
}

impl PriceSource {
    pub const ALL: [PriceSource; 8] = [Self::Sjc, Self::Pnj, Self::MiHong, Self::GoldApi, Self::Swissquote,
        Self::Link, Self::Image, Self::Manual];

    /// World sources price the raw metal, silver and platinum included.
    pub fn world(self) -> bool { matches!(self, Self::GoldApi | Self::Swissquote) }

    pub fn label(self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::Sjc, _) => "SJC",
            (Self::Pnj, _) => "PNJ",
            (Self::MiHong, _) => "Mi Hồng",
            (Self::GoldApi, true) => "Gold-API (thế giới)",
            (Self::GoldApi, false) => "Gold-API (world)",
            (Self::Swissquote, true) => "Swissquote (thế giới)",
            (Self::Swissquote, false) => "Swissquote (world)",
            (Self::Link, true) => "Gắn link",
            (Self::Link, false) => "From a link",
            (Self::Image, true) => "Gắn hình",
            (Self::Image, false) => "From a picture",
            (Self::Manual, true) => "Tự nhập",
            (Self::Manual, false) => "Manual",
        }
    }

    /// The public JSON the app reads. Undocumented by the publishers, so a parse failure falls
    /// back to typed prices instead of guessing.
    pub fn url(self) -> Option<&'static str> {
        match self {
            Self::Sjc => Some("https://sjc.com.vn/GoldPrice/Services/PriceService.ashx"),
            Self::Pnj => Some("https://edge-api.pnj.io/ecom-frontend/v1/get-gold-price?zone=00"),
            Self::MiHong => Some("https://api.mihong.com/v1/gold-prices?market=domestic"),
            _ => None,
        }
    }

    /// Every address a fetch reads, in order (world sources: gold, silver, platinum, USD rate).
    pub fn urls(self) -> Vec<&'static str> {
        match self {
            Self::GoldApi => vec!["https://api.gold-api.com/price/XAU", "https://api.gold-api.com/price/XAG",
                "https://api.gold-api.com/price/XPT", VIETCOMBANK_RATES],
            Self::Swissquote => vec![
                "https://forex-data-feed.swissquote.com/public-quotes/bboquotes/instrument/XAU/USD",
                "https://forex-data-feed.swissquote.com/public-quotes/bboquotes/instrument/XAG/USD",
                "https://forex-data-feed.swissquote.com/public-quotes/bboquotes/instrument/XPT/USD",
                VIETCOMBANK_RATES],
            other => other.url().into_iter().collect(),
        }
    }

    /// Extra request headers the feed expects.
    pub fn headers(self) -> &'static [&'static str] {
        match self {
            Self::MiHong => &["x-market: mihong", "Accept: application/json"],
            _ => &[],
        }
    }

    pub fn parse(self, json: &str) -> Result<PriceTable> {
        match self {
            Self::Sjc => parse_sjc(json),
            Self::Pnj => parse_pnj(json),
            Self::MiHong => parse_mihong(json),
            Self::Link | Self::Image => parse_text(json),
            _ => Err(Error::Unsupported("this price source is not one document")),
        }
    }

    /// Parse every document [`Self::urls`] returned, in the same order.
    pub fn parse_all(self, documents: &[String]) -> Result<PriceTable> {
        match self {
            Self::GoldApi | Self::Swissquote => {
                let [gold, silver, platinum, rates] = documents else { return Err(Error::Invalid("world price documents")) };
                let spot = |text: &str| if self == Self::GoldApi { spot_gold_api(text) } else { spot_swissquote(text) };
                let usd = vietcombank_usd_sell(rates)?;
                let per_chi = |usd_oz: f64| usd_oz * usd * GRAMS_PER_CHI / GRAMS_PER_TROY_OUNCE;
                let world = WorldSpot {
                    gold_per_chi: per_chi(spot(gold)?),
                    silver_per_chi: spot(silver).ok().map(per_chi),
                    platinum_per_chi: spot(platinum).ok().map(per_chi),
                    usd_vnd: usd,
                };
                Ok(PriceTable { quotes: Vec::new(), published: String::new(), world: Some(world) })
            }
            _ => self.parse(documents.first().map(String::as_str).unwrap_or("")),
        }
    }
}

/// One jewellery quote, in đồng per chỉ.
#[derive(Debug, Clone, PartialEq)]
pub struct PriceQuote {
    pub fineness_permille: u16,
    pub label: String,
    pub buy_per_chi: f64,
    pub sell_per_chi: f64,
    /// Read from free text but out of line with the other rows or the live price: shown as
    /// "not read for sure" and never used for a total.
    pub doubtful: bool,
}

/// A fetched table.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PriceTable {
    pub quotes: Vec<PriceQuote>,
    /// The publisher's own update time, as written by the publisher.
    pub published: String,
    /// World raw-metal value (world sources only).
    pub world: Option<WorldSpot>,
}

/// Pure metal per chỉ in đồng, from world spot and the bank rate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldSpot {
    pub gold_per_chi: f64,
    pub silver_per_chi: Option<f64>,
    pub platinum_per_chi: Option<f64>,
    pub usd_vnd: f64,
}

/// One chỉ in grams.
pub const GRAMS_PER_CHI: f64 = 3.75;
/// One troy ounce in grams.
pub const GRAMS_PER_TROY_OUNCE: f64 = 31.103_476_8;
/// Vietcombank's public rate list (XML; asks for at most one request every 5 minutes).
pub const VIETCOMBANK_RATES: &str = "https://portal.vietcombank.com.vn/Usercontrols/TVPortal.TyGia/pXML.aspx";

/// gold-api.com: `{"price": 3617.09, "symbol": "XAU", ...}` in USD per troy ounce.
pub fn spot_gold_api(json: &str) -> Result<f64> {
    let root: serde_json::Value = serde_json::from_str(json).map_err(|_| Error::Invalid("gold-api JSON"))?;
    root.get("price").and_then(number).ok_or(Error::Missing("gold-api price"))
}

/// Swissquote: `[{spreadProfilePrices:[{bid, ask}, ...]}, ...]`; the mid of the first profile.
pub fn spot_swissquote(json: &str) -> Result<f64> {
    let root: serde_json::Value = serde_json::from_str(json).map_err(|_| Error::Invalid("Swissquote JSON"))?;
    let profile = root.as_array().and_then(|a| a.first())
        .and_then(|e| e.get("spreadProfilePrices")).and_then(|p| p.as_array()).and_then(|p| p.first())
        .ok_or(Error::Missing("Swissquote price"))?;
    let bid = profile.get("bid").and_then(|v| v.as_f64()).filter(|v| v.is_finite() && *v > 0.0);
    let ask = profile.get("ask").and_then(|v| v.as_f64()).filter(|v| v.is_finite() && *v > 0.0);
    match (bid, ask) {
        (Some(b), Some(a)) => Ok((a + b) / 2.0),
        (Some(v), None) | (None, Some(v)) => Ok(v),
        _ => Err(Error::Missing("Swissquote price")),
    }
}

/// Vietcombank XML: `<Exrate CurrencyCode="USD" ... Sell="26,280.00"/>` → 26280.
pub fn vietcombank_usd_sell(xml: &str) -> Result<f64> {
    let start = xml.find("CurrencyCode=\"USD\"").ok_or(Error::Missing("Vietcombank USD rate"))?;
    let row = &xml[start..xml[start..].find("/>").map_or(xml.len(), |e| start + e)];
    let at = row.find("Sell=\"").ok_or(Error::Missing("Vietcombank USD sell"))? + 6;
    let value: String = row[at..].chars().take_while(|c| *c != '"').filter(|c| c.is_ascii_digit() || *c == '.').collect();
    value.parse::<f64>().ok().filter(|v| (1_000.0..1_000_000.0).contains(v)).ok_or(Error::Invalid("Vietcombank USD sell"))
}

impl PriceTable {
    /// The quote for a fineness (‰), within [`FINENESS_MATCH_PERMILLE`].
    pub fn quote(&self, fineness_permille: u16) -> Option<&PriceQuote> {
        self.quotes
            .iter()
            .filter(|q| !q.doubtful && q.fineness_permille.abs_diff(fineness_permille) <= FINENESS_MATCH_PERMILLE)
            .min_by_key(|q| q.fineness_permille.abs_diff(fineness_permille))
    }
}

fn number(value: &serde_json::Value) -> Option<f64> {
    match value {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.replace([',', '.'], "").trim().parse().ok(),
        _ => None,
    }
    .filter(|v: &f64| v.is_finite() && *v > 0.0)
}

/// `Nữ trang 58.3%` → 583, `Vàng 750 (18K)` → 750.
fn fineness_in(text: &str) -> Option<u16> {
    let mut best = None;
    // "58,3%" is 58.3 % (SJC writes the decimal with a comma too).
    let text: String = text.char_indices().map(|(i, c)| {
        let digit_around = |j: Option<char>| j.is_some_and(|c| c.is_ascii_digit());
        if c == ',' && digit_around(text[..i].chars().next_back()) && digit_around(text[i + 1..].chars().next()) { '.' } else { c }
    }).collect();
    for token in text.split(|c: char| !(c.is_ascii_digit() || c == '.')) {
        if token.is_empty() { continue; }
        let Ok(value) = token.parse::<f64>() else { continue };
        let permille = if value <= 100.0 { value * 10.0 } else if value <= 1000.0 { value } else { continue };
        if (300.0..=1000.0).contains(&permille) { best = Some(permille.round() as u16); break; }
    }
    best
}

/// SJC: `{latestDate, data:[{TypeName, BranchName, BuyValue, SellValue}]}`, thousand đồng per
/// lượng (10 chỉ). Only "Nữ trang" rows of the first branch listed are used.
pub fn parse_sjc(json: &str) -> Result<PriceTable> {
    let root: serde_json::Value = serde_json::from_str(json).map_err(|_| Error::Invalid("SJC price JSON"))?;
    let rows = root.get("data").and_then(|d| d.as_array()).ok_or(Error::Invalid("SJC price JSON"))?;
    let branch = rows.first().and_then(|r| r.get("BranchName")).and_then(|b| b.as_str()).unwrap_or("");
    let mut quotes = Vec::new();
    for row in rows {
        if row.get("BranchName").and_then(|b| b.as_str()).unwrap_or("") != branch { continue; }
        let name = row.get("TypeName").and_then(|t| t.as_str()).unwrap_or("");
        if !name.to_lowercase().contains("nữ trang") { continue; }
        let (Some(fine), Some(buy), Some(sell)) = (fineness_in(name), row.get("BuyValue").and_then(number), row.get("SellValue").and_then(number)) else { continue };
        // Thousand đồng per lượng, or đồng per lượng if the feed ever sends full values.
        let scale = if sell < 1.0e6 { 1000.0 / 10.0 } else { 1.0 / 10.0 };
        quotes.push(PriceQuote { fineness_permille: fine, label: name.to_owned(), buy_per_chi: buy * scale, sell_per_chi: sell * scale, doubtful: false });
    }
    if quotes.is_empty() { return Err(Error::Missing("SJC jewellery prices")); }
    let published = root.get("latestDate").and_then(|d| d.as_str()).unwrap_or("").to_owned();
    Ok(PriceTable { quotes, published, world: None })
}

/// PNJ: `{updateDate, data:[{masp, tensp, giaban, giamua}]}`, thousand đồng per chỉ. Bars and
/// rings (SJC, Kim Bảo…) and raw material are skipped; jewellery rows are "Vàng nữ trang …" and
/// "Vàng NNN (xxK)".
pub fn parse_pnj(json: &str) -> Result<PriceTable> {
    let root: serde_json::Value = serde_json::from_str(json).map_err(|_| Error::Invalid("PNJ price JSON"))?;
    let rows = root.get("data").and_then(|d| d.as_array()).ok_or(Error::Invalid("PNJ price JSON"))?;
    let mut quotes = Vec::new();
    for row in rows {
        let name = row.get("tensp").and_then(|t| t.as_str()).unwrap_or("");
        let lower = name.to_lowercase();
        let jewellery = lower.starts_with("vàng nữ trang") || (lower.starts_with("vàng ") && lower.contains('k') && lower.contains('('));
        if !jewellery || lower.contains("nguyên liệu") { continue; }
        let (Some(fine), Some(buy), Some(sell)) = (fineness_in(name), row.get("giamua").and_then(number), row.get("giaban").and_then(number)) else { continue };
        let scale = if sell < 1.0e5 { 1000.0 } else { 1.0 };
        if quotes.iter().any(|q: &PriceQuote| q.fineness_permille == fine) { continue; }
        quotes.push(PriceQuote { fineness_permille: fine, label: name.to_owned(), buy_per_chi: buy * scale, sell_per_chi: sell * scale, doubtful: false });
    }
    if quotes.is_empty() { return Err(Error::Missing("PNJ jewellery prices")); }
    let published = root.get("updateDate").and_then(|d| d.as_str()).unwrap_or("").to_owned();
    Ok(PriceTable { quotes, published, world: None })
}

/// Mi Hồng: `[{code, buyingPrice, sellingPrice, dateTime}]`, đồng per chỉ. `code` is the
/// fineness in ‰ ("750"), or "SJC" for bars (skipped). A row with no sell price is skipped.
pub fn parse_mihong(json: &str) -> Result<PriceTable> {
    let root: serde_json::Value = serde_json::from_str(json).map_err(|_| Error::Invalid("Mi Hong price JSON"))?;
    let rows = root.as_array().or_else(|| root.get("data").and_then(|d| d.as_array())).ok_or(Error::Invalid("Mi Hong price JSON"))?;
    let mut quotes = Vec::new();
    let mut published = String::new();
    for row in rows {
        let code = row.get("code").and_then(|c| c.as_str()).unwrap_or("").trim();
        let Ok(fine) = code.parse::<u16>() else { continue };
        if !(300..=1000).contains(&fine) { continue; }
        let (Some(buy), Some(sell)) = (row.get("buyingPrice").and_then(number), row.get("sellingPrice").and_then(number)) else { continue };
        let scale = if sell < 1.0e5 { 1000.0 } else { 1.0 };
        if published.is_empty() { published = row.get("dateTime").and_then(|d| d.as_str()).unwrap_or("").to_owned(); }
        quotes.push(PriceQuote { fineness_permille: fine, label: format!("Mi Hồng {code}"), buy_per_chi: buy * scale, sell_per_chi: sell * scale, doubtful: false });
    }
    if quotes.is_empty() { return Err(Error::Missing("Mi Hong jewellery prices")); }
    Ok(PriceTable { quotes, published, world: None })
}

/// Plain text of an HTML page: table cells become " | ", rows and blocks become lines.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 4);
    let mut rest = html;
    // Compare bytes: a tag name is ASCII, but the text after '<' may be Vietnamese ("< Đ…"),
    // and slicing a str inside a multi-byte letter panics.
    // A tag name must end there: "head" is not "header", "p" is not "path".
    let lower_starts = |s: &str, p: &str| s.as_bytes().get(..p.len()).is_some_and(|b| b.eq_ignore_ascii_case(p.as_bytes()))
        && !s.as_bytes().get(p.len()).is_some_and(|b| b.is_ascii_alphanumeric());
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        // "giá < 10 triệu" is text, not a tag: a tag starts with a letter, '/' or '!'.
        if !rest.as_bytes().get(lt + 1).is_some_and(|b| b.is_ascii_alphabetic() || *b == b'/' || *b == b'!') {
            out.push('<');
            rest = &rest[lt + 1..];
            continue;
        }
        let tag_end = rest[lt..].find('>').map_or(rest.len(), |e| lt + e + 1);
        let tag = &rest[lt..tag_end];
        let body = tag.trim_start_matches(['<', '/']);
        // Skip scripts, styles and the page head (its title and meta tags name "9999" with no price).
        let skip = ["script", "style", "noscript", "head", "title", "svg"].into_iter().find(|name| lower_starts(body, name) && !tag.starts_with("</"));
        if let Some(name) = skip {
            let close = format!("</{name}");
            let lower = rest[tag_end..].to_ascii_lowercase();
            rest = lower.find(&close).map_or("", |c| &rest[tag_end + c..]);
            continue;
        }
        if ["td", "th"].iter().any(|n| lower_starts(body, n)) { out.push_str(" | "); }
        else if ["tr", "br", "p", "div", "li", "h1", "h2", "h3", "h4", "table"].iter().any(|n| lower_starts(body, n)) { out.push('\n'); }
        else { out.push(' '); }
        rest = &rest[tag_end..];
    }
    out.push_str(rest);
    out.replace("&nbsp;", " ").replace("&amp;", "&").replace("&#8203;", "")
}

/// The fineness (‰) a line of a price board names: "18K", "750", "Nữ trang 58.3%", "Vàng 9999"…
/// Karat words win over bare numbers; a bare number counts only when it is a known fineness.
fn line_fineness(line: &str) -> Option<u16> {
    let lower = line.to_lowercase();
    let tokens: Vec<&str> = lower.split(|c: char| !(c.is_alphanumeric() || c == '.' || c == ',' || c == '%')).filter(|t| !t.is_empty()).collect();
    for t in &tokens {
        let t = t.trim_end_matches('%');
        if let Some(k) = t.strip_suffix('k').and_then(|k| k.replace(',', ".").parse::<f64>().ok())
            && (8.0..=24.0).contains(&k) {
            return Some(if k >= 24.0 { 999 } else { (k / 24.0 * 1000.0).round() as u16 });
        }
    }
    const KNOWN: [u16; 14] = [333, 375, 410, 416, 417, 580, 583, 585, 610, 650, 680, 750, 916, 917];
    for raw in &tokens {
        let percent = raw.ends_with('%');
        let t = raw.trim_end_matches('%').replace(',', ".");
        let Ok(v) = t.parse::<f64>() else { continue };
        let permille = if percent || v <= 100.0 { (v * 10.0).round() } else { v.round() };
        if t == "9999" || t == "999.9" || t == "99.99" || t == "999" { return Some(999); }
        if (percent || t.contains('.') || KNOWN.contains(&(permille as u16))) && KNOWN.contains(&(permille as u16)) {
            return Some(permille as u16);
        }
    }
    None
}

/// Price figures in a line, as written (separators removed), skipping the fineness itself.
fn line_numbers(line: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let mut current = String::new();
    let flush = |current: &mut String, out: &mut Vec<f64>| {
        // A purity mark ("9999", "999.9", "99.99") is never a price.
        if is_purity_mark(current.trim_end_matches(['.', ','])) { current.clear(); return; }
        let digits: String = current.chars().filter(char::is_ascii_digit).collect();
        let grouped = current.contains(['.', ',']);
        // 4+ digits, or a grouped figure like 9.563 / 100,51.
        if digits.len() >= 4 || (grouped && digits.len() >= 4) {
            let value = if grouped && current.matches(['.', ',']).count() == 1 && current.rsplit(['.', ',']).next().is_some_and(|d| d.len() != 3) {
                current.replace(',', ".").parse::<f64>().ok()
            } else {
                digits.parse::<f64>().ok()
            };
            if let Some(v) = value { out.push(v); }
        }
        current.clear();
    };
    for c in line.chars() {
        if c.is_ascii_digit() || ((c == '.' || c == ',') && !current.is_empty()) { current.push(c); }
        else { flush(&mut current, &mut out); }
    }
    flush(&mut current, &mut out);
    out
}

/// Gold purity as written on boards: 9999, 999.9, 99.99, 999, 99.9, 9.999 is not one (a price).
fn is_purity_mark(token: &str) -> bool {
    matches!(token, "9999" | "999.9" | "999,9" | "99.99" | "99,99" | "999" | "99.9" | "99,9" | "9999.9" | "99999")
}

/// Turn a figure into đồng per chỉ by trying the units boards use (đồng/chỉ, nghìn/chỉ,
/// nghìn/lượng, triệu/lượng, đồng/lượng) and keeping the one where the price of the pure-gold
/// equivalent is plausible (6 to 40 million đồng per chỉ).
fn per_chi(value: f64, fineness: u16) -> Option<f64> {
    let pure = |v: f64| v / (fineness.max(1) as f64 / 1000.0);
    [value, value * 1000.0, value * 100.0, value * 100_000.0, value / 10.0]
        .into_iter()
        .find(|v| (6.0e6..=4.0e7).contains(&pure(*v)))
}

/// Windows OCR words, one per line as `x<TAB>y<TAB>height<TAB>text`, put back into rows: words
/// whose centres sit within half a word height share a row, read left to right. OCR engines
/// return table cells as separate lines; a price board needs the whole row.
pub fn ocr_words_to_text(words: &str) -> String {
    let mut parsed: Vec<(f64, f64, f64, &str)> = words.lines().filter_map(|line| {
        let mut it = line.splitn(4, '\t');
        let x: f64 = it.next()?.trim().replace(',', ".").parse().ok()?;
        let y: f64 = it.next()?.trim().replace(',', ".").parse().ok()?;
        let h: f64 = it.next()?.trim().replace(',', ".").parse().ok()?;
        let text = it.next()?.trim();
        (!text.is_empty()).then_some((x, y + h / 2.0, h.max(1.0), text))
    }).collect();
    parsed.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut rows: Vec<Vec<(f64, f64, f64, &str)>> = Vec::new();
    for word in parsed {
        match rows.last_mut() {
            Some(row) if {
                let centre = row.iter().map(|w| w.1).sum::<f64>() / row.len() as f64;
                let height = row.iter().map(|w| w.2).fold(word.2, f64::max);
                (word.1 - centre).abs() <= height * 0.5
            } => row.push(word),
            _ => rows.push(vec![word]),
        }
    }
    rows.into_iter().map(|mut row| {
        row.sort_by(|a, b| a.0.total_cmp(&b.0));
        row.iter().map(|w| w.3).collect::<Vec<_>>().join(" ")
    }).collect::<Vec<_>>().join("\n")
}

/// OCR often reads the digit 0 as the letter O (and 1 as l or I) inside a price:
/// "8.6OO.OOO" → "8.600.000". A letter becomes a digit only next to a digit, or after a
/// thousands separator that follows a digit, so words ("SJC", "Mua", "Ý") are left alone.
pub fn ocr_digits(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let digit_like = |c: char| matches!(c, 'O' | 'o' | 'l' | 'I');
    let as_digit = |c: char| if matches!(c, 'O' | 'o') { '0' } else { '1' };
    for (i, &c) in chars.iter().enumerate() {
        if !digit_like(c) { out.push(c); continue; }
        let prev = out.last().copied();
        let after_digit = prev.is_some_and(|p| p.is_ascii_digit())
            || (prev.is_some_and(|p| p == '.' || p == ',') && out.len() >= 2 && out[out.len() - 2].is_ascii_digit());
        // Look ahead past further look-alikes ("O0", "OO.000") for a real digit.
        let mut j = i + 1;
        while j < chars.len() && (digit_like(chars[j]) || ((chars[j] == '.' || chars[j] == ',') && j + 1 < chars.len())) {
            if !digit_like(chars[j]) && !(chars[j + 1].is_ascii_digit() || digit_like(chars[j + 1])) { break; }
            j += 1;
        }
        let before_digit = chars.get(j).is_some_and(|n| n.is_ascii_digit()) && !prev.is_some_and(|p| p.is_alphabetic());
        out.push(if after_digit || before_digit { as_digit(c) } else { c });
    }
    out.into_iter().collect()
}

/// Read karat rows from free text (a web page or an OCR'd picture). A line that names a
/// fineness carries its prices, or the next lines do (pages that put each cell in its own
/// block). The higher figure is the sell price. Purity marks are never prices, and a row out of
/// line with the others is kept as doubtful instead of being used.
pub fn parse_text(text: &str) -> Result<PriceTable> {
    let text = if text.contains('<') && text.contains('>') { html_to_text(text) } else { text.to_owned() };
    let lines: Vec<String> = text.lines().map(|l| ocr_digits(l.trim())).filter(|l| !l.is_empty()).collect();
    let mut quotes: Vec<PriceQuote> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if line.len() < 3 || line.len() > 400 { continue; }
        let Some(fine) = line_fineness(line) else { continue };
        let usable = |v: &f64| (*v as u16) != fine && !(*v >= 1900.0 && *v <= 2100.0);
        let mut prices: Vec<f64> = line_numbers(line).into_iter().filter(usable).filter_map(|v| per_chi(v, fine)).collect();
        if prices.is_empty() {
            // Cells on the following lines, up to the next karat name.
            for next in lines.iter().skip(index + 1).take(4) {
                if line_fineness(next).is_some() { break; }
                prices.extend(line_numbers(next).into_iter().filter(usable).filter_map(|v| per_chi(v, fine)));
                if prices.len() >= 2 { break; }
            }
        }
        if prices.is_empty() { continue; }
        let sell = prices.iter().cloned().fold(0.0, f64::max);
        let buy = prices.iter().cloned().fold(f64::INFINITY, f64::min);
        let label: String = line.chars().take(60).collect();
        let quote = PriceQuote { fineness_permille: fine, label, buy_per_chi: buy, sell_per_chi: sell, doubtful: false };
        match quotes.iter().position(|q| q.fineness_permille == fine) {
            Some(_) => continue,
            None => quotes.push(quote),
        }
    }
    if quotes.is_empty() { return Err(Error::Missing("karat prices in the text")); }
    check_quotes(&mut quotes, None);
    Ok(PriceTable { quotes, published: String::new(), world: None })
}

/// Pure-gold price per chỉ a quote implies (sell price ÷ fineness).
pub fn pure_equivalent(quote: &PriceQuote) -> f64 {
    quote.sell_per_chi / (quote.fineness_permille.max(1) as f64 / 1000.0)
}

/// Mark rows that cannot be right. A buy price under 65 % of the sell price, a row whose
/// pure-gold equivalent is more than 30 % away from the other rows' median, or more than 35 %
/// away from `reference` (the pure-gold sell price of a live feed, when known).
pub fn check_quotes(quotes: &mut [PriceQuote], reference: Option<f64>) {
    for q in quotes.iter_mut() {
        if q.buy_per_chi < q.sell_per_chi * 0.65 { q.doubtful = true; }
        if let Some(r) = reference.filter(|r| *r > 0.0)
            && (pure_equivalent(q) / r - 1.0).abs() > 0.35 { q.doubtful = true; }
    }
    let mut pure: Vec<f64> = quotes.iter().filter(|q| !q.doubtful).map(pure_equivalent).collect();
    if pure.len() < 2 { return; }
    pure.sort_by(f64::total_cmp);
    let median = if pure.len() % 2 == 1 { pure[pure.len() / 2] } else { (pure[pure.len() / 2 - 1] + pure[pure.len() / 2]) / 2.0 };
    for q in quotes.iter_mut() {
        if (pure_equivalent(q) / median - 1.0).abs() > 0.30 { q.doubtful = true; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SJC: &str = r#"{"success":true,"latestDate":"08:36 22/12/2026","data":[
      {"Id":1,"TypeName":"Vàng SJC 1L, 10L, 1KG","BranchName":"Hồ Chí Minh","BuyValue":130500.0,"SellValue":134500.0},
      {"Id":81,"TypeName":"Nữ trang 99.99%","BranchName":"Hồ Chí Minh","BuyValue":129800.0,"SellValue":133800.0},
      {"Id":113,"TypeName":"Nữ trang 75%","BranchName":"Hồ Chí Minh","BuyValue":90710.0,"SellValue":100510.0},
      {"Id":145,"TypeName":"Nữ trang 58.3%","BranchName":"Hồ Chí Minh","BuyValue":68363.0,"SellValue":78163.0},
      {"Id":161,"TypeName":"Nữ trang 41.7%","BranchName":"Hồ Chí Minh","BuyValue":46150.0,"SellValue":55950.0},
      {"Id":300,"TypeName":"Nữ trang 75%","BranchName":"Hà Nội","BuyValue":1.0,"SellValue":2.0}]}"#;

    const PNJ: &str = r#"{"data":[
      {"masp":"SJC","tensp":"Vàng miếng SJC 999.9","giaban":"13450","giamua":"13050"},
      {"masp":"24K","tensp":"Vàng nữ trang 999.9","giaban":"12750","giamua":"12300"},
      {"masp":"75","tensp":"Vàng 750 (18K)","giaban":"9563","giamua":"8943"},
      {"masp":"58.5","tensp":"Vàng 585 (14K)","giaban":"7459","giamua":"6839"},
      {"masp":"41","tensp":"Vàng 416 (10K)","giaban":"5304","giamua":"4684"},
      {"masp":"33","tensp":"Vàng 333 (8K)","giaban":"4246","giamua":"3626"},
      {"masp":"RAW_9999","tensp":"Vàng nguyên liệu mua ngoài 99.99","giaban":"","giamua":"11800"}],
      "updateDate":"22/12/2026 08:45:10"}"#;

    #[test]
    fn sjc_jewellery_rows_become_dong_per_chi() {
        let table = parse_sjc(SJC).unwrap();
        assert_eq!(table.quotes.len(), 4);
        assert_eq!(table.published, "08:36 22/12/2026");
        assert_eq!(table.quote(750).unwrap().sell_per_chi, 10_051_000.0);
        assert_eq!(table.quote(585).unwrap().fineness_permille, 583);
        assert_eq!(table.quote(417).unwrap().sell_per_chi, 5_595_000.0);
        assert!(table.quote(333).is_none());
    }

    #[test]
    fn pnj_rows_skip_bars_and_raw_gold() {
        let table = parse_pnj(PNJ).unwrap();
        assert_eq!(table.quotes.iter().map(|q| q.fineness_permille).collect::<Vec<_>>(), [1000, 750, 585, 416, 333]);
        assert_eq!(table.quote(750).unwrap().sell_per_chi, 9_563_000.0);
        assert_eq!(table.quote(417).unwrap().buy_per_chi, 4_684_000.0);
        assert_eq!(table.quote(333).unwrap().sell_per_chi, 4_246_000.0);
    }

    #[test]
    fn broken_feeds_are_refused() {
        assert!(parse_sjc("<html>").is_err());
        assert!(parse_sjc(r#"{"data":[]}"#).is_err());
        assert!(parse_pnj(r#"{"data":[{"tensp":"Vàng miếng SJC","giaban":"1","giamua":"1"}]}"#).is_err());
    }

    #[test]
    fn mi_hong_rows_are_dong_per_chi_by_fineness_code() {
        let table = parse_mihong(r#"[{"buyingPrice":13270000,"sellingPrice":13420000,"code":"SJC","dateTime":"22/12/2026 12:22"},
            {"buyingPrice":11020000,"sellingPrice":0,"code":"950","dateTime":"22/12/2026 12:22"},
            {"buyingPrice":8600000,"sellingPrice":8900000,"code":"750","dateTime":"22/12/2026 12:22"},
            {"buyingPrice":6550000,"sellingPrice":6850000,"code":"580","dateTime":"22/12/2026 12:22"},
            {"buyingPrice":4000000,"sellingPrice":4300000,"code":"410","dateTime":"22/12/2026 12:22"}]"#).unwrap();
        assert_eq!(table.quotes.len(), 3);
        assert_eq!(table.published, "22/12/2026 12:22");
        assert_eq!(table.quote(750).unwrap().sell_per_chi, 8_900_000.0);
        assert_eq!(table.quote(585).unwrap().fineness_permille, 580);
        assert_eq!(table.quote(417).unwrap().sell_per_chi, 4_300_000.0);
        assert!(table.quote(333).is_none());
    }

    #[test]
    fn world_sources_convert_spot_with_the_bank_rate() {
        let gold = spot_gold_api(r#"{"currency":"USD","name":"Gold","price":3617.090088,"symbol":"XAU"}"#).unwrap();
        assert!((gold - 3617.090088).abs() < 1e-9);
        let sq = spot_swissquote(r#"[{"topo":{},"spreadProfilePrices":[{"spreadProfile":"premium","bid":3597.0,"ask":3598.0}],"ts":1}]"#).unwrap();
        assert_eq!(sq, 3597.5);
        let xml = r#"<ExrateList><DateTime>12/22/2026 1:29:53 PM</DateTime><Exrate CurrencyCode="AUD" Buy="1" Transfer="1" Sell="17,000.00"/><Exrate CurrencyCode="USD" CurrencyName="US DOLLAR" Buy="25,870.00" Transfer="25,900.00" Sell="26,280.00"/></ExrateList>"#;
        assert_eq!(vietcombank_usd_sell(xml).unwrap(), 26280.0);
        let docs = [r#"{"price":3600}"#.to_owned(), r#"{"price":40}"#.to_owned(), "oops".to_owned(), xml.to_owned()];
        let table = PriceSource::GoldApi.parse_all(&docs).unwrap();
        let world = table.world.unwrap();
        assert!((world.gold_per_chi - 3600.0 * 26280.0 * 3.75 / 31.1034768).abs() < 1e-3);
        assert!(world.silver_per_chi.is_some() && world.platinum_per_chi.is_none());
    }

    #[test]
    fn karat_rows_are_read_from_a_web_page_or_ocr_text() {
        let html = r#"<html><script>var x = "18K 1";</script><table>
            <tr><th>Loại vàng</th><th>Mua</th><th>Bán</th></tr>
            <tr><td>Vàng 18K</td><td>8.631.000</td><td>9.181.000</td></tr>
            <tr><td>Vàng 14K (58.5%)</td><td>6.839</td><td>7.459</td></tr>
            <tr><td>Nữ trang 41,7%</td><td>46.150</td><td>55.950</td></tr>
            <tr><td>Vàng 610</td><td>71,58</td><td>77,78</td></tr>
            <tr><td>Cập nhật 22/12/2026 16:16</td></tr></table></html>"#;
        let table = parse_text(html).unwrap();
        let fine: Vec<u16> = table.quotes.iter().map(|q| q.fineness_permille).collect();
        assert_eq!(fine, [750, 583, 417, 610], "{table:?}");
        assert_eq!(table.quote(750).unwrap().sell_per_chi, 9_181_000.0);
        assert_eq!(table.quote(585).unwrap().sell_per_chi, 7_459_000.0);
        // Thousand đồng per lượng.
        assert_eq!(table.quote(417).unwrap().sell_per_chi, 5_595_000.0);
        // Million đồng per lượng.
        assert!((table.quote(610).unwrap().sell_per_chi - 7_778_000.0).abs() < 1.0);
        let ocr = "VANG 18K 8.600.000 8.900.000\nVang 10K 4.000.000 4.300.000\nSJC 13.270.000 13.420.000";
        let table = parse_text(ocr).unwrap();
        assert_eq!(table.quote(417).unwrap().buy_per_chi, 4_000_000.0);
        assert!(parse_text("nothing here").is_err());
    }

    #[test]
    fn ocr_words_are_regrouped_into_board_rows() {
        let words = "10\t100\t20\tVàng\n60\t102\t20\t18K\n300\t99\t20\t8.600.000\n500\t101\t20\t8.900.000\n\
                     10\t140\t20\tVàng\n60\t141\t20\t14K\n300\t139\t20\t6.700.000\n500\t142\t20\t7.000.000\nbad line";
        let text = ocr_words_to_text(words);
        assert_eq!(text, "Vàng 18K 8.600.000 8.900.000\nVàng 14K 6.700.000 7.000.000");
        let table = parse_text(&text).unwrap();
        assert_eq!(table.quote(585).unwrap().sell_per_chi, 7_000_000.0);
    }

    #[test]
    fn vietnamese_text_never_breaks_the_page_reader() {
        // The page that crashed 0.9.36: a '<' right before "Đ" (2 bytes in UTF-8).
        for page in ["<Đ", "a <Đá quý> b", "<sĐ", "<scrĐ", "<", "<<<", "x<", "Giá < 10 triệu đồng", "<td>Đ</td><td", "<script>Đ",
            "<tr><td>Vàng nữ trang 18K (75%)</td><td>9.181.000</td><td>9.481.000</td></tr><tr><td>Đồng hồ <Đ</td></tr>"] {
            let _ = html_to_text(page);
            let _ = parse_text(page);
        }
        let table = parse_text("<p>Giá < 10 triệu</p><table><tr><td>Vàng nữ trang 18K (75%)</td><td>9.181.000</td><td>9.481.000</td></tr>\
            <tr><td>Nhẫn trơn Đ <b>14K</b></td><td>7.000.000</td><td>7.300.000</td></tr></table>").unwrap();
        assert_eq!(table.quote(750).unwrap().sell_per_chi, 9_481_000.0);
        assert_eq!(table.quote(583).unwrap().sell_per_chi, 7_300_000.0);
        // Every byte cut of a Vietnamese page, and OCR rows with Vietnamese words, parse without panicking.
        let page = "<table><tr><td>Vàng trắng Ý 18K – Đặc biệt</td><td>8.631.000</td><td>9.181.000</td></tr>\
            <tr><td>Bạc 925 ĐỒNG/CHỈ</td><td>Liên hệ</td></tr></table>";
        for cut in 0..page.len() {
            if let Some(head) = page.get(..cut) { let _ = parse_text(head); }
        }
        let _ = ocr_words_to_text("10\t5\t9\tĐồng\nx\ty\tz\tĐ\n1\t1\t1\t\n2,5\t1\t1\tVàng 18K");
        for json in ["{\"price\":\"Đ\"}", "[{\"spreadProfilePrices\":[{\"bid\":\"Đ\"}]}]", "Đ", ""] {
            assert!(spot_gold_api(json).is_err() && spot_swissquote(json).is_err());
        }
        assert!(vietcombank_usd_sell("<Exrate CurrencyCode=\"USD\" Sell=\"Đ\"/>").is_err());
        assert!(vietcombank_usd_sell("CurrencyCode=\"USD\" Sell=\"").is_err());
    }

    #[test]
    fn ocr_letters_inside_prices_become_digits() {
        assert_eq!(ocr_digits("Vàng 18K 8.6OO.OOO 9.l8l.OOO"), "Vàng 18K 8.600.000 9.181.000");
        assert_eq!(ocr_digits("SJC Mua Bán Ý 10K Đồng"), "SJC Mua Bán Ý 10K Đồng");
        assert_eq!(ocr_digits("O.5 l0K"), "0.5 10K");
        assert_eq!(ocr_digits("Hồng 14K"), "Hồng 14K");
        let table = parse_text("Vàng 18K 8.6OO.OOO 9.l8l.OOO\nNữ trang 1OK 4.OOO.OOO 4.3OO.OOO").unwrap();
        assert_eq!(table.quote(750).unwrap().sell_per_chi, 9_181_000.0);
        assert_eq!(table.quote(417).unwrap().buy_per_chi, 4_000_000.0);
    }

    #[test]
    fn purity_marks_are_never_prices_and_odd_rows_are_doubtful() {
        // The picture row from the Windows test.
        let table = parse_text("Vàng 9999 (24K) 12.380.000 12.760.000").unwrap();
        let q = table.quote(999).unwrap();
        assert_eq!((q.buy_per_chi, q.sell_per_chi), (12_380_000.0, 12_760_000.0));
        for row in ["Vàng 999.9 12.380.000 12.760.000", "Nhẫn 99.99% 12.380.000 12.760.000", "Vàng 999 12380000 12760000"] {
            let q = parse_text(row).unwrap().quotes[0].clone();
            assert_eq!(q.buy_per_chi, 12_380_000.0, "{row}");
        }
        // A name with a purity mark and no price gives nothing, never 9.999.000.
        assert!(parse_text("Giá vàng 9999 hôm nay").is_err());
        assert!(parse_text("<html><head><title>Giá vàng 9999 PNJ</title><meta content=\"9999\"></head><body><header>9999</header></body></html>").is_err());
        // Cells in separate blocks.
        let table = parse_text("<div>Vàng 18K</div><div>8.631.000</div><div>9.181.000</div><div>Vàng 14K</div><div>6.839.000</div><div>7.459.000</div>").unwrap();
        assert_eq!(table.quote(750).unwrap().sell_per_chi, 9_181_000.0);
        assert_eq!(table.quote(585).unwrap().buy_per_chi, 6_839_000.0);
        // A row out of line with the others is doubtful and never used.
        let table = parse_text("Vàng 24K 12.380.000 12.760.000\nVàng 18K 8.631.000 9.181.000\nVàng 14K 6.839.000 7.459.000\nVàng 10K 9.900.000 9.990.000").unwrap();
        assert!(table.quote(417).is_none());
        assert!(table.quotes.iter().any(|q| q.fineness_permille == 417 && q.doubtful));
        assert!(table.quote(750).is_some());
        // Against a live price.
        let mut quotes = parse_text("Vàng 18K 5.000.000 5.200.000").unwrap().quotes;
        check_quotes(&mut quotes, Some(12_700_000.0));
        assert!(quotes[0].doubtful);
    }

    #[test]
    fn the_pnj_blog_page_has_no_readable_prices() {
        // Saved from https://www.pnj.com.vn/blog/gia-vang/ (prices load by script).
        if let Ok(html) = std::fs::read_to_string("/mnt/project-files/pnj-gia-vang.html") {
            match parse_text(&html) {
                Err(_) => {}
                Ok(table) => assert!(table.quotes.iter().all(|q| q.sell_per_chi != 9_999_000.0 && q.buy_per_chi != 9_999_000.0), "{table:?}"),
            }
        }
    }

    #[test]
    fn sjc_comma_decimals_are_fineness() {
        let json = r#"{"latestDate":"13:48 28/12/2026","data":[
          {"TypeName":"Nữ trang 99,99%","BranchName":"Hồ Chí Minh","BuyValue":129700.0,"SellValue":133700.0},
          {"TypeName":"Nữ trang 99%","BranchName":"Hồ Chí Minh","BuyValue":125376.0,"SellValue":132376.0},
          {"TypeName":"Nữ trang 58,3%","BranchName":"Hồ Chí Minh","BuyValue":68305.0,"SellValue":78105.0},
          {"TypeName":"Nữ trang 41,7%","BranchName":"Hồ Chí Minh","BuyValue":46108.0,"SellValue":55908.0}]}"#;
        let table = parse_sjc(json).unwrap();
        let fine: Vec<u16> = table.quotes.iter().map(|q| q.fineness_permille).collect();
        assert_eq!(fine, [1000, 990, 583, 417]);
        assert_eq!(table.quote(999).unwrap().sell_per_chi, 13_370_000.0);
        assert_eq!(table.quote(585).unwrap().sell_per_chi, 7_810_500.0);
    }
}
