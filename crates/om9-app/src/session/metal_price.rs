// SPDX-License-Identifier: LGPL-2.1-or-later
//! Prices per chỉ for the Metal Weights panel: online gold quotes (SJC by default, PNJ) fetched
//! off the UI thread, typed shop prices for silver/platinum/palladium, and an order list.
use super::Controller;
use om9_core::metal_price::{PriceSource, PriceTable, STALE_AFTER_SECONDS};
use om9_core::metal_table::{MetalGroup, spec};
use om9_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

const FETCH_TIMEOUT_SECONDS: u32 = 8;
const MAX_FEED_BYTES: usize = 512 * 1024;
const MAX_ORDER_ITEMS: usize = 200;

/// Typed prices kept between sessions (đồng per chỉ, by metal id).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedPrices {
    pub source: String,
    pub per_chi: BTreeMap<String, f64>,
    /// When the typed prices were last changed (seconds since the Unix epoch).
    pub typed_at: Option<u64>,
}

/// Where a row's price came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceOrigin {
    /// Typed by the user (always used for silver, platinum, palladium; a shop override for gold).
    Typed,
    /// The online quote of the selected source.
    Online,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowPrice {
    pub per_chi: f64,
    pub origin: PriceOrigin,
    /// Older than one hour (online) — shown bold yellow "(giá giờ cũ)".
    pub stale: bool,
}

/// One item added to the order ("Thêm vào đơn").
#[derive(Debug, Clone, PartialEq)]
pub struct OrderItem {
    pub label: String,
    pub material_id: String,
    pub metal_grams: f64,
    pub stone_grams: f64,
    pub stone_carat: f64,
    pub price_per_chi: Option<f64>,
}

impl OrderItem {
    pub fn amount(&self) -> Option<f64> {
        self.price_per_chi.map(|p| p * self.metal_grams / om9_core::metal_weight::GRAMS_PER_CHI)
    }
}

#[derive(Default)]
pub struct MetalPricing {
    pub source: PriceSource,
    pub table: Option<(PriceSource, PriceTable, SystemTime)>,
    pub typed: BTreeMap<String, f64>,
    pub typed_at: Option<SystemTime>,
    pub error: Option<String>,
    pub order: Vec<OrderItem>,
    job: Option<(PriceSource, mpsc::Receiver<std::result::Result<String, String>>)>,
    path: Option<std::path::PathBuf>,
}

/// Whether a metal is priced only by the user's own number.
pub fn typed_only(material_id: &str) -> bool {
    spec(material_id).is_none_or(|s| s.fineness.is_none() || matches!(s.group, MetalGroup::Silver | MetalGroup::Platinum | MetalGroup::Palladium | MetalGroup::Other))
}

fn fetch(url: &str) -> std::result::Result<String, String> {
    let mut command = std::process::Command::new("curl");
    command.args(["-sS", "-L", "--compressed", "--max-time", &FETCH_TIMEOUT_SECONDS.to_string(), "-A", "OM9", url]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flash.
        command.creation_flags(0x0800_0000);
    }
    let output = command.output().map_err(|e| format!("curl: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().chars().take(200).collect());
    }
    if output.stdout.len() > MAX_FEED_BYTES { return Err("price feed too large".into()); }
    String::from_utf8(output.stdout).map_err(|_| "price feed is not UTF-8".into())
}

impl MetalPricing {
    pub fn load(&mut self, path: &Path) {
        self.path = Some(path.to_path_buf());
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let Ok(saved) = serde_json::from_str::<SavedPrices>(&text) else { return };
        self.typed = saved.per_chi.into_iter().filter(|(_, v)| v.is_finite() && *v > 0.0).collect();
        self.typed_at = saved.typed_at.map(|s| SystemTime::UNIX_EPOCH + Duration::from_secs(s));
        self.source = PriceSource::ALL.into_iter().find(|s| s.label(false) == saved.source).unwrap_or_default();
    }

    fn save(&self) -> Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        let saved = SavedPrices {
            source: self.source.label(false).to_owned(),
            per_chi: self.typed.clone(),
            typed_at: self.typed_at.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs()),
        };
        let text = serde_json::to_string_pretty(&saved).map_err(|_| Error::Invalid("metal prices"))?;
        std::fs::write(path, text).map_err(|e| Error::Io(format!("metal prices: {e}")))
    }

    /// Start a background fetch for the selected source unless one is already running.
    pub fn refresh(&mut self) {
        let Some(url) = self.source.url() else { return };
        if self.job.as_ref().is_some_and(|(s, _)| *s == self.source) { return; }
        let (sender, receiver) = mpsc::sync_channel(1);
        let url = url.to_owned();
        let spawned = std::thread::Builder::new().name("om9-metal-price".into())
            .spawn(move || { let _ = sender.send(fetch(&url)); });
        match spawned {
            Ok(_) => self.job = Some((self.source, receiver)),
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    pub fn fetching(&self) -> bool { self.job.is_some() }

    /// Fetch on its own only in the app (prices file loaded), never in headless tests.
    pub fn auto_fetch(&self) -> bool { self.path.is_some() }

    /// Collect a finished fetch. Returns true when something changed.
    pub fn poll(&mut self) -> bool {
        let Some((source, receiver)) = &self.job else { return false };
        let source = *source;
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => Err("price fetch stopped".into()),
        };
        self.job = None;
        match result.and_then(|text| source.parse(&text).map_err(|e| e.to_string())) {
            Ok(table) => { self.table = Some((source, table, SystemTime::now())); self.error = None; }
            Err(error) => self.error = Some(error),
        }
        true
    }

    /// Whether the online table is missing or older than one hour.
    pub fn needs_refresh(&self) -> bool {
        self.source != PriceSource::Manual && self.table.as_ref().is_none_or(|(s, _, at)| *s != self.source || age(*at) > STALE_AFTER_SECONDS)
    }

    pub fn set_source(&mut self, source: PriceSource) -> Result<()> {
        if source == self.source { return Ok(()); }
        self.source = source;
        self.refresh();
        self.save()
    }

    /// Type (or clear with `None`) a shop price per chỉ for one metal.
    pub fn set_typed(&mut self, material_id: &str, per_chi: Option<f64>) -> Result<()> {
        match per_chi {
            Some(value) if value.is_finite() && value > 0.0 && value < 1.0e12 => { self.typed.insert(material_id.to_owned(), value); }
            Some(_) => return Err(Error::Invalid("metal price per chi")),
            None => { self.typed.remove(material_id); }
        }
        self.typed_at = Some(SystemTime::now());
        self.save()
    }

    /// The price per chỉ a metal row uses: a typed price wins; gold falls back to the online quote
    /// of its fineness; silver/platinum/palladium are typed only.
    pub fn price(&self, material_id: &str) -> Option<RowPrice> {
        if let Some(&per_chi) = self.typed.get(material_id) {
            return Some(RowPrice { per_chi, origin: PriceOrigin::Typed, stale: false });
        }
        if typed_only(material_id) || self.source == PriceSource::Manual { return None; }
        let fineness = spec(material_id)?.fineness?;
        let (source, table, at) = self.table.as_ref()?;
        if *source != self.source { return None; }
        let quote = table.quote(fineness)?;
        Some(RowPrice { per_chi: quote.sell_per_chi, origin: PriceOrigin::Online, stale: age(*at) > STALE_AFTER_SECONDS })
    }

    /// "SJC · cập nhật 08:36 22/12/2026" — the line under the total.
    pub fn status_line(&self, vi: bool) -> String {
        match (&self.table, self.source) {
            (_, PriceSource::Manual) => if vi { "Giá tự nhập".into() } else { "Typed prices".into() },
            (Some((source, table, at)), _) if *source == self.source => {
                let minutes = age(*at) / 60;
                if vi { format!("Giá {} bán ra nữ trang · nguồn cập nhật {} · tải {} phút trước", source.label(vi), table.published, minutes) }
                else { format!("{} jewellery sell price · published {} · fetched {} min ago", source.label(vi), table.published, minutes) }
            }
            _ if self.job.is_some() => if vi { "Đang tải giá…".into() } else { "Fetching prices…".into() },
            _ => match &self.error {
                Some(e) => if vi { format!("Không tải được giá ({e}) — nhập tay") } else { format!("Price fetch failed ({e}) — type prices") },
                None => String::new(),
            },
        }
    }

    pub fn add_to_order(&mut self, item: OrderItem) -> Result<()> {
        if self.order.len() >= MAX_ORDER_ITEMS { return Err(Error::Budget("metal order items")); }
        if !item.metal_grams.is_finite() || item.metal_grams < 0.0 { return Err(Error::Invalid("metal order grams")); }
        self.order.push(item);
        Ok(())
    }
}

fn age(at: SystemTime) -> u64 { SystemTime::now().duration_since(at).map_or(0, |d| d.as_secs()) }

impl Controller {
    pub fn metal_pricing(&self) -> &MetalPricing { &self.metal_pricing }
    pub fn metal_pricing_mut(&mut self) -> &mut MetalPricing { &mut self.metal_pricing }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn priced() -> MetalPricing {
        let table = PriceSource::Pnj.parse(r#"{"data":[{"tensp":"Vàng 750 (18K)","giaban":"9563","giamua":"8943"},
            {"tensp":"Vàng 585 (14K)","giaban":"7459","giamua":"6839"}],"updateDate":"x"}"#).unwrap();
        MetalPricing { source: PriceSource::Pnj, table: Some((PriceSource::Pnj, table, SystemTime::now())), ..Default::default() }
    }

    #[test]
    fn gold_uses_the_quote_of_its_fineness_and_typed_prices_win() {
        let mut p = priced();
        assert_eq!(p.price("gold_18k_white").unwrap().per_chi, 9_563_000.0);
        assert_eq!(p.price("gold_14k_rose").unwrap().origin, PriceOrigin::Online);
        assert!(p.price("gold_10k_yellow").is_none());
        p.set_typed("gold_18k_white", Some(9_000_000.0)).unwrap();
        assert_eq!(p.price("gold_18k_white").unwrap().origin, PriceOrigin::Typed);
    }

    #[test]
    fn silver_and_platinum_are_typed_only_and_stale_quotes_are_flagged() {
        let mut p = priced();
        assert!(p.price("platinum_950").is_none());
        assert!(p.price("sterling_silver").is_none());
        p.set_typed("platinum_950", Some(6_500_000.0)).unwrap();
        assert_eq!(p.price("platinum_950").unwrap().per_chi, 6_500_000.0);
        p.table.as_mut().unwrap().2 = SystemTime::now() - Duration::from_secs(STALE_AFTER_SECONDS + 5);
        assert!(p.price("gold_18k_yellow").unwrap().stale);
        assert!(p.needs_refresh());
        assert!(p.set_typed("gold_14k_yellow", Some(-1.0)).is_err());
    }
}
