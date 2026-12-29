// SPDX-License-Identifier: LGPL-2.1-or-later
//! One reader for every free-text price source: a web page, the text copied from one, a picture
//! read by OCR, a note, a CSV or spreadsheet. It turns the text into rows (metal, fineness, label,
//! buy, sell) priced in đồng per chỉ, whatever the source wrote: per chỉ, lượng/cây, gram, ounce
//! or kilogram, in đồng, thousand or million đồng, or US dollars.
//!
//! The words it knows: karats (24K … 8K, "18k"), finenesses (999.9, 9999, 750, 75 %, 58,3 %),
//! "vàng nhẫn", "vàng ta", "nữ trang", "vàng tây", "vàng trắng", "bạc", "bạch kim", "platin",
//! silver, platinum, palladium; buy and sell columns ("mua vào / bán ra", buy / sell, bid / ask);
//! units ("đồng/chỉ", "nghìn đồng/lượng", "triệu VND/lượng", "/gram", "per ounce", "$"), and the
//! shorthand of hand-written notes ("9tr150", "9,15 tr", "95k").
//!
//! A unit the source names is used as written. When it names none, each figure is tried in the
//! usual units and kept only where the pure-metal price it implies is plausible; such rows say so
//! ([`ReadRow::guessed`]), and the panel shows every row for the user to check before use.
use crate::metal_price::{PriceQuote, check_quotes, html_to_text, ocr_digits};

/// Grams in one troy ounce.
const OUNCE_G: f64 = 31.103_476_8;
const CHI_G: f64 = 3.75;
/// More rows than any price board has; the panel lists them all for the user to check.
const MAX_ROWS: usize = 200;

/// The metal a quote prices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum QuoteMetal {
    #[default]
    Gold,
    Silver,
    Platinum,
    Palladium,
}

impl QuoteMetal {
    pub const ALL: [QuoteMetal; 4] = [Self::Gold, Self::Silver, Self::Platinum, Self::Palladium];

    pub fn label(self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::Gold, true) => "Vàng",
            (Self::Gold, false) => "Gold",
            (Self::Silver, true) => "Bạc",
            (Self::Silver, false) => "Silver",
            (Self::Platinum, true) => "Bạch kim",
            (Self::Platinum, false) => "Platinum",
            (Self::Palladium, _) => "Palladium",
        }
    }

    /// Plausible price of the pure metal, đồng per chỉ (2026: gold ≈ 13 M, silver ≈ 0.2 M,
    /// platinum ≈ 6 M), wide enough for years of moves and still apart from one another's units.
    fn plausible(self, pure_per_chi: f64) -> bool {
        let (low, high) = match self {
            Self::Gold => (6.0e6, 4.0e7),
            Self::Silver => (3.0e4, 2.0e6),
            Self::Platinum | Self::Palladium => (1.5e6, 3.0e7),
        };
        (low..=high).contains(&pure_per_chi)
    }
}

/// A weight unit prices are given per.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceUnit {
    Chi,
    /// Lượng / cây / tael (10 chỉ).
    Luong,
    Gram,
    Ounce,
    Kg,
    /// Pennyweight (US jewellers), 1.555 g.
    Dwt,
}

impl PriceUnit {
    pub fn grams(self) -> f64 {
        match self {
            Self::Chi => CHI_G,
            Self::Luong => CHI_G * 10.0,
            Self::Gram => 1.0,
            Self::Ounce => OUNCE_G,
            Self::Kg => 1000.0,
            Self::Dwt => 1.555_173_84,
        }
    }
    fn code(self) -> &'static str {
        match self { Self::Chi => "chi", Self::Luong => "luong", Self::Gram => "gram", Self::Ounce => "oz", Self::Kg => "kg", Self::Dwt => "dwt" }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Currency {
    Vnd,
    Usd,
}

/// How a source writes its figures. `None` means "find out".
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PriceLayout {
    pub unit: Option<PriceUnit>,
    /// 1, 1 000 (nghìn) or 1 000 000 (triệu).
    pub scale: Option<f64>,
    pub currency: Option<Currency>,
}

impl PriceLayout {
    /// The layouts the panel offers, with their labels (Vietnamese, English).
    pub const CHOICES: [(PriceLayout, &'static str, &'static str); 9] = [
        (PriceLayout { unit: None, scale: None, currency: None }, "Tự nhận", "Detect"),
        (Self::vnd(PriceUnit::Chi, 1.0), "đồng/chỉ", "VND/chỉ"),
        (Self::vnd(PriceUnit::Chi, 1000.0), "nghìn đồng/chỉ", "thousand VND/chỉ"),
        (Self::vnd(PriceUnit::Luong, 1000.0), "nghìn đồng/lượng", "thousand VND/lượng"),
        (Self::vnd(PriceUnit::Luong, 1.0e6), "triệu đồng/lượng", "million VND/lượng"),
        (Self::vnd(PriceUnit::Luong, 1.0), "đồng/lượng", "VND/lượng"),
        (Self::vnd(PriceUnit::Gram, 1.0), "đồng/gram", "VND/gram"),
        (PriceLayout { unit: Some(PriceUnit::Ounce), scale: Some(1.0), currency: Some(Currency::Usd) }, "USD/ounce", "USD/ounce"),
        (PriceLayout { unit: Some(PriceUnit::Gram), scale: Some(1.0), currency: Some(Currency::Usd) }, "USD/gram", "USD/gram"),
    ];

    const fn vnd(unit: PriceUnit, scale: f64) -> Self { Self { unit: Some(unit), scale: Some(scale), currency: Some(Currency::Vnd) } }

    pub fn is_detect(&self) -> bool { self.unit.is_none() && self.scale.is_none() && self.currency.is_none() }

    /// "luong*1000 VND", kept to remember a confirmed layout per site.
    pub fn code(&self) -> String {
        if self.is_detect() { return String::new(); }
        format!("{}*{} {}", self.unit.map_or("?", PriceUnit::code), self.scale.unwrap_or(1.0),
            if self.currency == Some(Currency::Usd) { "USD" } else { "VND" })
    }

    pub fn from_code(code: &str) -> Self {
        Self::CHOICES.iter().map(|(l, _, _)| *l).find(|l| l.code() == code).unwrap_or_default()
    }

    /// The label of a layout from [`Self::CHOICES`] (or a short description).
    pub fn label(&self, vi: bool) -> String {
        match Self::CHOICES.iter().find(|(l, _, _)| l == self) {
            Some((_, v, e)) => (if vi { *v } else { *e }).to_owned(),
            None => self.code(),
        }
    }

    fn or(self, other: PriceLayout) -> PriceLayout {
        PriceLayout { unit: self.unit.or(other.unit), scale: self.scale.or(other.scale), currency: self.currency.or(other.currency) }
    }
}

/// One row found in a source, priced in đồng per chỉ.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadRow {
    pub metal: QuoteMetal,
    pub fineness_permille: u16,
    /// The source line (shortened), brand and type as written.
    pub label: String,
    pub buy_per_chi: f64,
    pub sell_per_chi: f64,
    /// The unit was not written anywhere: the figures were read in the unit that makes sense.
    pub guessed: bool,
    /// The unit as read ("nghìn đồng/lượng").
    pub unit_label: String,
    /// Out of line with the other rows or with a live price.
    pub doubtful: bool,
    /// A later row for a metal and fineness already listed (another brand): shown, not used.
    pub duplicate: bool,
}

/// Everything a source gave.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Reading {
    pub rows: Vec<ReadRow>,
    /// The layout the source names (the first one found), for the panel's unit box.
    pub layout: PriceLayout,
    /// Figures in US dollars were found but no exchange rate was known.
    pub needs_usd_rate: bool,
}

impl Reading {
    /// The rows to use: not doubtful, the first of each metal and fineness.
    pub fn quotes(&self) -> Vec<PriceQuote> {
        self.rows.iter().filter(|r| !r.doubtful && !r.duplicate).map(ReadRow::quote).collect()
    }
}

impl ReadRow {
    pub fn quote(&self) -> PriceQuote {
        PriceQuote { fineness_permille: self.fineness_permille, label: self.label.clone(), buy_per_chi: self.buy_per_chi,
            sell_per_chi: self.sell_per_chi, doubtful: self.doubtful, metal: self.metal }
    }
}

/// Read every price row of a text. `forced` overrides what the text says about units (the user's
/// choice in the panel, or a layout confirmed before for this site). `usd_vnd` converts dollars.
pub fn read_prices(text: &str, forced: PriceLayout, usd_vnd: Option<f64>) -> Reading {
    let text = if text.contains('<') && text.contains('>') { html_to_text(text) } else { text.to_owned() };
    let lines: Vec<String> = text.lines().map(|l| ocr_digits(l.trim())).filter(|l| !l.is_empty()).collect();
    let mut reading = Reading::default();
    let mut section = PriceLayout::default();
    let mut header_units: Vec<PriceUnit> = Vec::new();
    let mut first_layout: Option<PriceLayout> = None;
    for (index, line) in lines.iter().enumerate() {
        if reading.rows.len() >= MAX_ROWS { break; }
        if line.chars().count() > 400 { continue; }
        let lower = line.to_lowercase();
        let row_kind = line_metal(&lower);
        let named = line_layout(&lower, row_kind.is_none());
        let Some((metal, fineness)) = row_kind else {
            if !named.is_detect() {
                section = named.or(section);
                first_layout.get_or_insert(section);
                let units = units_named(&lower, true);
                if units.len() >= 2 { header_units = units; }
            }
            continue;
        };
        let layout = forced.or(named).or(section);
        if !named.is_detect() { first_layout.get_or_insert(named.or(section)); }
        let small_ok = layout.scale.is_some_and(|s| s > 1.0) || layout.currency == Some(Currency::Usd);
        let mut figures = figures_in(line, fineness, small_ok);
        if figures.is_empty() {
            // Cells on the following lines (pages that put each cell in its own block).
            for next in lines.iter().skip(index + 1).take(4) {
                if line_metal(&next.to_lowercase()).is_some() { break; }
                figures.extend(figures_in(next, fineness, small_ok));
                if figures.len() >= 2 { break; }
            }
        }
        // Dollars without a written unit are per ounce or per gram (the header's columns tell).
        let dollars = layout.currency == Some(Currency::Usd) || figures.iter().any(|f| f.usd);
        let rate = if dollars { match usd_vnd { Some(r) => r, None => { reading.needs_usd_rate = true; continue; } } } else { 1.0 };
        let mut prices: Vec<(f64, bool, String)> = Vec::new();
        for (column, figure) in figures.iter().enumerate() {
            let column_unit = header_units.get(column).copied().filter(|_| forced.unit.is_none() && named.unit.is_none());
            let tried = candidates(layout, column_unit, dollars, figure);
            let found = tried.into_iter().find_map(|(value, unit, guessed)| {
                let per_chi = value * if dollars { rate } else { 1.0 } * CHI_G / unit.grams();
                let pure = per_chi / (fineness.max(1) as f64 / 1000.0);
                metal.plausible(pure).then(|| (per_chi, guessed, unit_label(unit, value / figure.best(), dollars)))
            });
            if let Some(found) = found { prices.push(found); }
        }
        if prices.is_empty() { continue; }
        let sell = prices.iter().map(|p| p.0).fold(0.0, f64::max);
        let buy = prices.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
        let guessed = prices.iter().any(|p| p.1);
        let duplicate = reading.rows.iter().any(|r| r.metal == metal && r.fineness_permille == fineness);
        reading.rows.push(ReadRow {
            metal, fineness_permille: fineness, label: line.chars().take(70).collect(), buy_per_chi: buy.round(), sell_per_chi: sell.round(),
            guessed, unit_label: prices[0].2.clone(), doubtful: false, duplicate,
        });
    }
    reading.layout = first_layout.unwrap_or_default();
    mark_doubtful(&mut reading.rows, None);
    reading
}

/// Mark rows out of line (per metal) with the others, or with `reference` (pure gold per chỉ).
pub fn mark_doubtful(rows: &mut [ReadRow], reference: Option<f64>) {
    let mut quotes: Vec<PriceQuote> = rows.iter().map(ReadRow::quote).collect();
    for q in &mut quotes { q.doubtful = false; }
    check_quotes(&mut quotes, reference);
    for (row, quote) in rows.iter_mut().zip(quotes) { row.doubtful = quote.doubtful; }
}

/// The metal and fineness a line names, if it is a price row at all.
fn line_metal(lower: &str) -> Option<(QuoteMetal, u16)> {
    let has = |words: &[&str]| words.iter().any(|w| contains_word(lower, w));
    let metal = if lower.contains("bạch kim") || lower.contains("bach kim") || has(&["platin", "platinum", "pt", "xpt", "pt950", "pt900", "pt999"]) {
        QuoteMetal::Platinum
    } else if has(&["palladium", "pd", "xpd"]) {
        QuoteMetal::Palladium
    } else if (lower.contains("bạc") && !lower.contains("bạc liêu")) || has(&["bac", "silver", "ag", "xag", "sterling"]) {
        QuoteMetal::Silver
    } else {
        QuoteMetal::Gold
    };
    let fineness = match metal {
        QuoteMetal::Gold => gold_fineness(lower)?,
        QuoteMetal::Silver => [925u16, 999, 958, 900, 800].into_iter().find(|f| has_number(lower, *f))
            .or_else(|| (lower.contains("92,5") || lower.contains("92.5") || lower.contains("sterling")).then_some(925)).unwrap_or(999),
        _ => [950u16, 900, 999, 850].into_iter().find(|f| has_number(lower, *f)).unwrap_or(
            if lower.contains("spot") || lower.contains("oz") || lower.contains("ounce") || lower.contains('$') { 999 } else { 950 }),
    };
    Some((metal, fineness))
}

fn gold_fineness(lower: &str) -> Option<u16> {
    if let Some(f) = crate::metal_price::line_fineness_pub(lower) { return Some(f); }
    // Words shops use for a grade without writing its number.
    for (words, fine) in [(&["vàng nhẫn", "nhẫn tròn", "nhẫn trơn", "vàng ta", "vàng miếng", "vàng 4 số 9", "bốn số 9", "vàng ròng", "vang nhan", "vang ta"][..], 999u16),
        (&["vàng tây", "vang tay"][..], 750)] {
        if words.iter().any(|w| lower.contains(w)) { return Some(fine); }
    }
    // A dollar line naming gold by weight ("Gold price per gram $115.87") is pure gold.
    ((lower.contains("gold") || lower.contains("vàng")) && lower.contains('$')
        && ["gram", "ounce", " oz", "/oz", "kilo"].iter().any(|u| lower.contains(u))).then_some(999)
}

fn contains_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + word.len()..].chars().next();
        !before.is_some_and(char::is_alphabetic) && !after.is_some_and(char::is_alphabetic)
    })
}

fn has_number(text: &str, n: u16) -> bool {
    let n = n.to_string();
    text.match_indices(&n).any(|(i, _)| {
        !text[..i].chars().next_back().is_some_and(|c| c.is_ascii_digit() || c == '.' || c == ',')
            && !text[i + n.len()..].chars().next().is_some_and(|c| c.is_ascii_digit())
    })
}

/// Units, scale and currency a line names ("Đơn vị: nghìn đồng/lượng", "Giá bán (đ/chỉ)", "$/oz").
fn line_layout(lower: &str, header: bool) -> PriceLayout {
    let unit = units_named(lower, header).first().copied();
    let scale = if ["nghìn", "ngàn", "nghin", "ngan", "x1000", "x 1.000", "x1.000", "1.000đ", "1.000 đ", "(000)", "000đ"].iter().any(|w| lower.contains(w)) {
        Some(1000.0)
    } else if lower.contains("triệu") || lower.contains("trieu") || lower.contains("tr/") || lower.contains("tr đ") || lower.contains("tr.đ") {
        Some(1.0e6)
    } else { None };
    let currency = if lower.contains("usd") || lower.contains('$') || lower.contains("us dollar") { Some(Currency::Usd) }
        else if lower.contains("vnd") || lower.contains("vnđ") || lower.contains("đồng") || lower.contains("đ/") || contains_word(lower, "đ") { Some(Currency::Vnd) }
        else { None };
    PriceLayout { unit, scale, currency }
}

/// Weight units a line names, left to right (a header can name one per column).
fn units_in(lower: &str) -> Vec<PriceUnit> { units_named(lower, false) }

/// `header`: a bare "lượng" / "chỉ" counts too (a column title); in a row it is a product size ("nhẫn 1 chỉ").
fn units_named(lower: &str, header: bool) -> Vec<PriceUnit> {
    const WORDS: [(&str, PriceUnit); 23] = [
        ("dwt", PriceUnit::Dwt), ("pennyweight", PriceUnit::Dwt), ("per oz", PriceUnit::Ounce),
        ("/chỉ", PriceUnit::Chi), ("/chi", PriceUnit::Chi), ("mỗi chỉ", PriceUnit::Chi), ("per chỉ", PriceUnit::Chi),
        ("/lượng", PriceUnit::Luong), ("/luong", PriceUnit::Luong), ("/cây", PriceUnit::Luong), ("/cay", PriceUnit::Luong), 
        ("/tael", PriceUnit::Luong), ("/gram", PriceUnit::Gram), ("/gam", PriceUnit::Gram), ("/gr", PriceUnit::Gram), ("per gram", PriceUnit::Gram),
        ("/g)", PriceUnit::Gram), ("/oz", PriceUnit::Ounce), ("ounce", PriceUnit::Ounce), ("troy oz", PriceUnit::Ounce),
        ("/kg", PriceUnit::Kg), ("per kilo", PriceUnit::Kg), ("/kilo", PriceUnit::Kg),
    ];
    let mut found: Vec<(usize, PriceUnit)> = Vec::new();
    for (word, unit) in WORDS {
        for (at, _) in lower.match_indices(word) {
            if !found.iter().any(|(i, u)| *u == unit && at.abs_diff(*i) < 12) { found.push((at, unit)); }
        }
    }
    // "đồng/g" at the end of a line, or "/g " in its middle.
    for (at, _) in lower.match_indices("/g") {
        if !lower[at + 2..].chars().next().is_some_and(char::is_alphabetic) && !found.iter().any(|(i, _)| *i == at) { found.push((at, PriceUnit::Gram)); }
    }
    // A column called just "Lượng" / "Chỉ" in a header ("Giá mua (lượng)").
    if found.is_empty() && header {
        if contains_word(lower, "lượng") || contains_word(lower, "cây") { found.push((0, PriceUnit::Luong)); }
        else if contains_word(lower, "chỉ") { found.push((0, PriceUnit::Chi)); }
    }
    found.sort_by_key(|(at, _)| *at);
    found.into_iter().map(|(_, u)| u).collect()
}

/// Where the first unit word of a short text ends (to tell "9.000/chỉ 8.000" from "/chỉ" of the next figure).
fn units_end(text: &str) -> usize {
    ["chỉ", "chi", "lượng", "luong", "cây", "gram", "gam", "gr", "oz", "ounce", "kg", "kilo", "dwt", "g"].iter()
        .filter_map(|w| text.find(w).map(|i| i + w.len())).min().unwrap_or(usize::MAX)
}

/// A figure as written: every value it can stand for (9.150 is 9150 or 9.15), and its marks.
#[derive(Debug, Clone, PartialEq)]
struct Figure {
    readings: Vec<f64>,
    /// "tr"/"triệu" → 1e6, "k"/"nghìn" → 1e3 written right after it.
    scale: Option<f64>,
    usd: bool,
    /// The unit written right after it ("$96.35 per gram", "9.150.000đ/chỉ").
    unit: Option<PriceUnit>,
}

impl Figure {
    fn best(&self) -> f64 { self.readings.first().copied().unwrap_or(1.0) * self.scale.unwrap_or(1.0) }
}

/// The price figures of a line, skipping fineness, purity marks, years, percentages and changes.
fn figures_in(line: &str, fineness: u16, small_ok: bool) -> Vec<Figure> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() { i += 1; continue; }
        let start = i;
        let mut raw = String::new();
        while i < chars.len() && (chars[i].is_ascii_digit() || ((chars[i] == '.' || chars[i] == ',') && chars.get(i + 1).is_some_and(char::is_ascii_digit))) {
            raw.push(chars[i]);
            i += 1;
        }
        let before: String = chars[..start].iter().rev().take(3).collect::<String>().chars().rev().collect();
        let prev = before.trim_end().chars().next_back();
        let rest: String = chars[i..].iter().take(8).collect::<String>().to_lowercase();
        let rest_trim = rest.trim_start();
        let usd = prev == Some('$') || rest_trim.starts_with("usd") || rest_trim.starts_with('$');
        // Changes ("+200", "-0,5", "▲150") and percentages are not prices.
        let change = matches!(prev, Some('+' | '-' | '−' | '▲' | '▼' | '±')) && start > 0 && !chars[start - 1].is_whitespace() || matches!(chars.get(start.wrapping_sub(1)), Some('+' | '−' | '▲' | '▼'));
        if change || rest_trim.starts_with('%') { continue; }
        // Times ("15h30", "13:15") and dates ("9/6/2026", "29-12") are not prices.
        let next = chars.get(i).copied();
        let after_next = chars.get(i + 1).is_some_and(char::is_ascii_digit);
        let date_or_time = (matches!(next, Some(':' | '/' | 'h' | 'H')) && after_next)
            || (matches!(next, Some('-')) && after_next && raw.len() <= 2)
            || (start > 0 && matches!(chars[start - 1], ':' | '/') && start > 1 && chars[start - 2].is_ascii_digit());
        if date_or_time { continue; }
        let clean = raw.trim_end_matches(['.', ',']);
        if crate::metal_price::is_purity_mark_pub(clean) { continue; }
        // A karat ("18K", "10k") is not "10 thousand".
        let int: Option<u32> = clean.parse().ok();
        let next_letter = rest.chars().next();
        if int.is_some_and(|n| (6..=24).contains(&n)) && matches!(next_letter, Some('k')) && !rest[1..].starts_with(|c: char| c.is_alphabetic()) { continue; }
        // Shorthand: "9tr150", "9,15tr", "9 triệu 150", "95k", "95 nghìn".
        let (mut scale, mut extra) = (None, 0.0);
        let mut skip = 0usize;
        for (word, s) in [("triệu", 1.0e6), ("trieu", 1.0e6), ("tr", 1.0e6), ("nghìn", 1.0e3), ("ngàn", 1.0e3), ("k", 1.0e3)] {
            if let Some(after) = rest_trim.strip_prefix(word)
                && !after.starts_with(|c: char| c.is_alphabetic()) {
                scale = Some(s);
                skip = rest.len() - after.len();
                // "9tr150" / "9 triệu 150" (the hundreds of thousands after the millions).
                let tail: String = after.trim_start().chars().take_while(char::is_ascii_digit).collect();
                if s == 1.0e6 && !tail.is_empty() && tail.len() <= 3 {
                    extra = tail.parse::<f64>().unwrap_or(0.0) * 10f64.powi(3 - tail.len() as i32) / 1000.0;
                    skip += after.len() - after.trim_start().len() + tail.len();
                }
                break;
            }
        }
        if skip > 0 { i += rest[..skip].chars().count(); }
        let mut readings = readings_of(clean);
        if readings.is_empty() { continue; }
        if extra > 0.0 { readings = vec![readings[0].trunc() + extra]; }
        // The line's own fineness and years are not prices.
        if scale.is_none() && !usd && readings.iter().all(|v| *v == fineness as f64 || (*v >= 1900.0 && *v <= 2100.0 && !clean.contains(['.', ',']))) { continue; }
        if scale.is_none() && !usd && readings.iter().all(|v| *v < 10.0) { continue; }
        // A bare small whole number ("15", "250") is a count or a size unless a unit or scale says otherwise.
        let small_whole = !clean.contains(['.', ',']) && readings[0] < 1000.0;
        let unit_after = units_in(&chars[i..].iter().take(12).collect::<String>().to_lowercase()).first().is_some();
        if scale.is_none() && !usd && small_whole && !unit_after && !small_ok { continue; }
        let after: String = chars[i..].iter().take(18).collect::<String>().to_lowercase();
        let unit = units_in(&after).into_iter().next().filter(|_| !after.trim_start().starts_with(|c: char| c.is_ascii_digit()))
            .filter(|_| after.find(|c: char| c.is_ascii_digit()).is_none_or(|d| units_end(&after) <= d));
        out.push(Figure { readings, scale, usd, unit });
    }
    out
}

/// "9.150.000" → 9150000; "9.150" → 9150 or 9.15; "3,617.73" → 3617.73; "70,83" → 70.83 or 7083.
fn readings_of(raw: &str) -> Vec<f64> {
    let seps: Vec<(usize, char)> = raw.char_indices().filter(|(_, c)| *c == '.' || *c == ',').collect();
    let digits: String = raw.chars().filter(char::is_ascii_digit).collect();
    let Ok(whole) = digits.parse::<f64>() else { return Vec::new() };
    let Some(&(last_at, last)) = seps.last() else { return vec![whole] };
    let tail = raw.len() - last_at - 1;
    let groups_of_three = raw.split(['.', ',']).skip(1).all(|g| g.len() == 3);
    let decimal = || {
        let int: String = raw[..last_at].chars().filter(char::is_ascii_digit).collect();
        format!("{int}.{}", &raw[last_at + 1..]).parse::<f64>().ok()
    };
    let mixed = seps.iter().any(|(_, c)| *c != last);
    if mixed {
        // Both marks: the last one is the decimal point.
        return decimal().into_iter().collect();
    }
    match (groups_of_three, seps.len(), tail) {
        (true, 1, 3) => [Some(whole), decimal()].into_iter().flatten().collect(),
        (true, _, _) => vec![whole],
        (false, 1, _) => decimal().into_iter().collect(),
        _ => vec![whole],
    }
}

/// (value in the currency per `unit`, unit, guessed) to try, most likely first.
fn candidates(layout: PriceLayout, column_unit: Option<PriceUnit>, dollars: bool, figure: &Figure) -> Vec<(f64, PriceUnit, bool)> {
    let mut out = Vec::new();
    let scales: Vec<f64> = match (figure.scale, layout.scale) {
        (Some(s), _) => vec![s],
        (None, Some(s)) => vec![s, 1.0],
        (None, None) if dollars => vec![1.0],
        (None, None) => vec![1.0, 1000.0, 1.0e6],
    };
    let units: Vec<(PriceUnit, bool)> = match (figure.unit.or(layout.unit).or(column_unit), dollars) {
        (Some(u), _) => vec![(u, false)],
        (None, true) => vec![(PriceUnit::Ounce, true), (PriceUnit::Gram, true), (PriceUnit::Kg, true)],
        (None, false) => vec![(PriceUnit::Chi, true), (PriceUnit::Luong, true), (PriceUnit::Gram, true)],
    };
    let scale_written = figure.scale.is_some() || layout.scale.is_some();
    for (unit, unit_guess) in &units {
        for scale in &scales {
            for reading in &figure.readings {
                out.push((reading * scale, *unit, *unit_guess || !scale_written && *scale != 1.0));
            }
        }
    }
    out
}

fn unit_label(unit: PriceUnit, scale: f64, dollars: bool) -> String {
    let unit = match unit { PriceUnit::Chi => "chỉ", PriceUnit::Luong => "lượng", PriceUnit::Gram => "gram", PriceUnit::Ounce => "ounce", PriceUnit::Kg => "kg", PriceUnit::Dwt => "dwt" };
    if dollars { return format!("USD/{unit}"); }
    let scale = if (scale - 1.0e6).abs() < 1.0 { "triệu đồng" } else if (scale - 1000.0).abs() < 0.01 { "nghìn đồng" } else { "đồng" };
    format!("{scale}/{unit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(r: &Reading, metal: QuoteMetal, fine: u16) -> &ReadRow {
        r.rows.iter().find(|x| x.metal == metal && x.fineness_permille == fine && !x.duplicate).unwrap_or_else(|| panic!("{metal:?} {fine}: {r:#?}"))
    }

    #[test]
    fn shorthand_figures_read_as_written() {
        assert_eq!(readings_of("9.150.000"), [9_150_000.0]);
        assert_eq!(readings_of("70.404"), [70_404.0, 70.404]);
        assert_eq!(readings_of("70,83"), [70.83]);
        assert_eq!(readings_of("3,617.73"), [3617.73]);
        assert_eq!(readings_of("85.715,98"), [85715.98]);
        let f = figures_in("18k: 9tr150 / 9tr4", 750, false);
        assert_eq!(f.iter().map(Figure::best).collect::<Vec<_>>(), [9_150_000.0, 9_400_000.0]);
        let f = figures_in("Bạc 925: 95k/chỉ, +2.000 (1,2%)", 925, false);
        assert_eq!(f.iter().map(Figure::best).collect::<Vec<_>>(), [95_000.0]);
    }

    const USD: Option<f64> = Some(26_070.0);

    /// Price tables as published on real pages (2026), copied as their text reads.
    #[test]
    fn real_pages_domestic() {
        // vtcnews.vn: brand | type | buy | sell | unit on every row, four brands of one karat.
        let vtc = "Bảng giá vàng 14K (cập nhật 15h30 ngày 9/6/2026)\nThương hiệu | Loại vàng | Giá mua vào | Giá bán ra | Đơn vị\n\
            SJC | Nữ trang 58,3% | 7.350.300 | 8.300.300 | đồng/chỉ\nPNJ | Vàng 585 (14K) | 7.364.000 | 8.354.000 | đồng/chỉ\n\
            Huy Thanh Jewelry | Giá nguyên liệu 14K | 7.949.000 | 8.412.000 | đồng/chỉ\nVàng Mi Hồng | Vàng 580 | 7.600.000 | 7.950.000 | đồng/chỉ\n\
            Bảng giá vàng 10K (cập nhật 15h30 ngày 9/6/2026)\nThương hiệu | Loại vàng | Giá mua vào | Giá bán ra | Đơn vị\n\
            SJC | Nữ trang 41,7% | 4.991.200 | 5.941.200 | đồng/chỉ\nPNJ | Vàng 416 (10K) | 4.950.000 | 5.940.000 | đồng/chỉ";
        let r = read_prices(vtc, PriceLayout::default(), None);
        let q = row(&r, QuoteMetal::Gold, 583);
        assert_eq!((q.buy_per_chi, q.sell_per_chi, q.guessed), (7_350_300.0, 8_300_300.0, false), "{r:#?}");
        assert_eq!(row(&r, QuoteMetal::Gold, 417).sell_per_chi, 5_941_200.0);
        assert!(r.rows.iter().filter(|x| x.duplicate).count() >= 2, "other brands are listed, not used");
        // techcombank.com: million đồng per lượng, decimals with a dot.
        let tcb = "Bảng giá vàng 14K tham khảo hôm nay theo thương hiệu (*)\nĐơn vị: triệu VND/lượng\nThương hiệu | Loại vàng 14K | Mua vào | Bán ra\n\
            SJC | Nữ trang 58.3% | 70.404 | 80.204\nPNJ | Vàng 585 (14K) | 70.83 | 80.73";
        let r = read_prices(tcb, PriceLayout::default(), None);
        assert_eq!(row(&r, QuoteMetal::Gold, 583).sell_per_chi, 8_020_400.0, "{r:#?}");
        assert_eq!(r.layout.scale, Some(1.0e6));
        // nongnghiepmoitruong.vn: thousand đồng per lượng.
        let nn = "Đơn vị: nghìn đồng/lượng\nLoại vàng | Mua vào | Bán ra\nVàng nhẫn SJC 99,99% 1 chỉ, 2 chỉ, 5 chỉ | 141.500 | 145.000\n\
            Nữ trang 99,99% | 138.500 | 143.000\nNữ trang 75% | 97.611 | 107.411\nNữ trang 58,3% | 73.727 | 83.527\nNữ trang 41,7% | 49.987 | 59.787";
        let r = read_prices(nn, PriceLayout::default(), None);
        assert_eq!(row(&r, QuoteMetal::Gold, 750).sell_per_chi, 10_741_100.0, "{r:#?}");
        assert_eq!(row(&r, QuoteMetal::Gold, 999).buy_per_chi, 14_150_000.0, "{r:#?}");
        // simplize.vn: đồng per lượng in full, no unit on the rows.
        let sp = "Thương hiệu | Giá mua | Giá bán | Chênh lệch\nMi Hồng 999 | 132.900.000 | 134.400.000 | 1.500.000\nPNJ 999.9 | 123.500.000 | 128.000.000 | 4.500.000\nDOJI 24K | 122.500.000 | 126.500.000 | 4.000.000";
        let r = read_prices(sp, PriceLayout::default(), None);
        let q = row(&r, QuoteMetal::Gold, 999);
        assert_eq!((q.buy_per_chi, q.sell_per_chi), (13_290_000.0, 13_440_000.0), "{r:#?}");
    }

    #[test]
    fn real_pages_world() {
        // moneymetals.com: per gram and per troy ounce columns, dollars.
        let mm = "| Weight | Spot Price | Change | Change % |\n| Gold Price per Gram | $115.87 | -0.14 | -0.12 % |\n| Gold Price per Ounce | $3,604.05 | -4.25 | -0.12 % |\n\
            | Karat | Purity | Fineness | Price Per Gram | Price Per Troy Ounce |\n| 24k | 99.9% | 999 | $115.76 | $3,600.45 |\n\
            | 18k | 75.0% | 750 | $86.90 | $2,703.04 |\n| 14k | 58.33% | 583 | $67.59 | $2,102.24 |\n| 10k | 41.67% | 417 | $48.28 | $1,501.81 |";
        let r = read_prices(mm, PriceLayout::default(), USD);
        let per_chi = |usd_g: f64| usd_g * 26_070.0 * 3.75;
        let q = row(&r, QuoteMetal::Gold, 750);
        assert!((q.sell_per_chi / per_chi(86.90) - 1.0).abs() < 0.002, "{r:#?}");
        assert!((row(&r, QuoteMetal::Gold, 583).sell_per_chi / per_chi(67.59) - 1.0).abs() < 0.002);
        // Without a dollar rate nothing is guessed.
        assert!(read_prices(mm, PriceLayout::default(), None).needs_usd_rate);
        // findbullionprices.com: gram, pennyweight and ounce on one row.
        let fb = "24k (99.9% pure): $128.34 per gram, $199.59 per dwt, $3991.81 per troy oz\n18k (75.0%): $96.35 per gram, $149.84 per dwt, $2996.86 per troy oz\n\
            10k (41.7%): $53.53 per gram, $83.25 per dwt, $1665.05 per troy oz";
        let r = read_prices(fb, PriceLayout::default(), USD);
        let q = row(&r, QuoteMetal::Gold, 750);
        assert!((q.sell_per_chi / per_chi(96.35) - 1.0).abs() < 0.003 && (q.buy_per_chi / per_chi(96.35) - 1.0).abs() < 0.003, "{r:#?}");
        // livepriceofgold.com: karat list per gram.
        let lp = "Gold per gram (USD)\n24K 115.45\n22K 105.83\n18K 86.59\n14K 67.54\n10K 48.14\n8K 38.44";
        let r = read_prices(lp, PriceLayout::default(), USD);
        assert!((row(&r, QuoteMetal::Gold, 333).sell_per_chi / per_chi(38.44) - 1.0).abs() < 0.002, "{r:#?}");
        // Silver and platinum by the ounce.
        let r = read_prices("Silver $70.43 /oz\nPlatinum $1773.30 /oz\nGold: $4325.92 /oz", PriceLayout::default(), USD);
        let oz = |usd: f64| usd * 26_070.0 * 3.75 / OUNCE_G;
        assert!((row(&r, QuoteMetal::Silver, 999).sell_per_chi / oz(70.43) - 1.0).abs() < 0.001, "{r:#?}");
        assert!((row(&r, QuoteMetal::Platinum, 999).sell_per_chi / oz(1773.30) - 1.0).abs() < 0.001);
        assert!((row(&r, QuoteMetal::Gold, 999).sell_per_chi / oz(4325.92) - 1.0).abs() < 0.001);
    }

    #[test]
    fn notes_and_sheets() {
        // A hand-written note, read by OCR or typed.
        let note = "Giá vàng hôm nay 29/12\n18k: 9tr150 - 9tr450\n14k mua 7,1tr bán 7,4tr\nvàng tây 10K 5.050.000\nBạc 925: 95k/chỉ\nBạch kim 950 = 5 triệu 200/chỉ";
        let r = read_prices(note, PriceLayout::default(), None);
        let q = row(&r, QuoteMetal::Gold, 750);
        assert_eq!((q.buy_per_chi, q.sell_per_chi), (9_150_000.0, 9_450_000.0), "{r:#?}");
        assert_eq!(row(&r, QuoteMetal::Gold, 583).sell_per_chi, 7_400_000.0);
        assert_eq!(row(&r, QuoteMetal::Gold, 417).sell_per_chi, 5_050_000.0);
        assert_eq!(row(&r, QuoteMetal::Silver, 925).sell_per_chi, 95_000.0);
        assert_eq!(row(&r, QuoteMetal::Platinum, 950).sell_per_chi, 5_200_000.0);
        // A sheet (CSV cells joined by " | "), prices per gram in đồng, said in the header.
        let sheet = "Loại | Mua (đ/gram) | Bán (đ/gram)\nVàng 18K | 2.440.000 | 2.520.000\nVàng trắng 14K | 1.900.000 | 1.980.000";
        let r = read_prices(sheet, PriceLayout::default(), None);
        assert_eq!(row(&r, QuoteMetal::Gold, 750).sell_per_chi, 9_450_000.0, "{r:#?}");
        // The user's own choice of unit wins.
        let r = read_prices("Vàng 18K 945 980", PriceLayout::from_code("luong*10000 VND").or(PriceLayout { unit: Some(PriceUnit::Luong), scale: Some(1.0e5), currency: Some(Currency::Vnd) }), None);
        assert_eq!(row(&r, QuoteMetal::Gold, 750).sell_per_chi, 9_800_000.0, "{r:#?}");
        // Province names, years and phone numbers are not metals or prices.
        assert!(read_prices("Chi nhánh Bạc Liêu 2026 hotline 1800 5454", PriceLayout::default(), None).rows.is_empty());
        for (layout, ..) in PriceLayout::CHOICES { assert_eq!(PriceLayout::from_code(&layout.code()), layout); }
    }
}
