// SPDX-License-Identifier: LGPL-2.1-or-later
//! Gold prices per chỉ (3.75 g) for Tools > Metal Weights.
//!
//! Online sources publish jewellery gold ("nữ trang") by fineness. A metal row takes the quote
//! whose fineness matches its own within 3‰ (SJC lists 58.3 % for 14K, PNJ 585). Silver,
//! platinum and palladium are never fetched: every shop prices them differently, so the user
//! types them. A shop override always wins over an online quote.
use crate::{Error, Result};

/// Prices older than this are shown as stale ("giá giờ cũ").
pub const STALE_AFTER_SECONDS: u64 = 3600;
/// A row uses a quote whose fineness is within this many parts per thousand.
pub const FINENESS_MATCH_PERMILLE: u16 = 3;

/// Where gold prices come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum PriceSource {
    /// SJC jewellery table (sjc.com.vn), 99.99 / 99 / 75 / 68 / 61 / 58.3 / 41.7 %.
    #[default]
    Sjc,
    /// PNJ table (pnj.io), 999.9 … 333 (8K).
    Pnj,
    /// Typed by the user only.
    Manual,
}

impl PriceSource {
    pub const ALL: [PriceSource; 3] = [Self::Sjc, Self::Pnj, Self::Manual];

    pub fn label(self, vi: bool) -> &'static str {
        match (self, vi) {
            (Self::Sjc, _) => "SJC",
            (Self::Pnj, _) => "PNJ",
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
            Self::Manual => None,
        }
    }

    pub fn parse(self, json: &str) -> Result<PriceTable> {
        match self {
            Self::Sjc => parse_sjc(json),
            Self::Pnj => parse_pnj(json),
            Self::Manual => Err(Error::Unsupported("manual prices are not fetched")),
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
}

/// A fetched table.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PriceTable {
    pub quotes: Vec<PriceQuote>,
    /// The publisher's own update time, as written by the publisher.
    pub published: String,
}

impl PriceTable {
    /// The quote for a fineness (‰), within [`FINENESS_MATCH_PERMILLE`].
    pub fn quote(&self, fineness_permille: u16) -> Option<&PriceQuote> {
        self.quotes
            .iter()
            .filter(|q| q.fineness_permille.abs_diff(fineness_permille) <= FINENESS_MATCH_PERMILLE)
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
        quotes.push(PriceQuote { fineness_permille: fine, label: name.to_owned(), buy_per_chi: buy * scale, sell_per_chi: sell * scale });
    }
    if quotes.is_empty() { return Err(Error::Missing("SJC jewellery prices")); }
    let published = root.get("latestDate").and_then(|d| d.as_str()).unwrap_or("").to_owned();
    Ok(PriceTable { quotes, published })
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
        quotes.push(PriceQuote { fineness_permille: fine, label: name.to_owned(), buy_per_chi: buy * scale, sell_per_chi: sell * scale });
    }
    if quotes.is_empty() { return Err(Error::Missing("PNJ jewellery prices")); }
    let published = root.get("updateDate").and_then(|d| d.as_str()).unwrap_or("").to_owned();
    Ok(PriceTable { quotes, published })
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
}
