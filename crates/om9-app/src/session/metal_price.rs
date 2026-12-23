// SPDX-License-Identifier: LGPL-2.1-or-later
//! Prices per chỉ for the Metal Weights panel: online gold quotes (SJC by default, PNJ, Mi Hồng),
//! world spot (Gold-API, Swissquote) × the Vietcombank USD rate, a pasted link or a picture of a
//! price board (Windows OCR), all fetched off the UI thread; typed shop prices; an order list.
use super::Controller;
use om9_core::metal_price::{PriceSource, PriceTable, STALE_AFTER_SECONDS, VIETCOMBANK_RATES};
use om9_core::metal_table::{Element, MetalGroup, spec};
use om9_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

const FETCH_TIMEOUT_SECONDS: u32 = 8;
const MAX_FEED_BYTES: usize = 512 * 1024;
const MAX_ORDER_ITEMS: usize = 200;
/// Vietcombank asks for at most one request every 5 minutes.
const RATES_REUSE_SECONDS: u64 = 300;
const MAX_PAGE_BYTES: usize = 4 * 1024 * 1024;

/// Typed prices kept between sessions (đồng per chỉ, by metal id).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedPrices {
    pub source: String,
    pub per_chi: BTreeMap<String, f64>,
    /// When the typed prices were last changed (seconds since the Unix epoch).
    pub typed_at: Option<u64>,
    /// The page read by "Gắn link".
    pub link: String,
    /// Pure-gold sell price per chỉ from the last live feed, and when (seconds since the epoch):
    /// prices read from a link or a picture are checked against it.
    pub pure_reference: Option<(f64, u64)>,
}

/// Where "Gắn hình" takes its picture from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageInput {
    /// Choose a file (PNG, JPG, BMP…).
    Pick,
    /// The picture on the clipboard (Ctrl+V / Print Screen).
    Paste,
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
    /// The page "Gắn link" reads.
    pub link: String,
    job: Option<(PriceSource, mpsc::Receiver<std::result::Result<Vec<String>, String>>)>,
    path: Option<std::path::PathBuf>,
    /// The last Vietcombank rate list, reused for 5 minutes.
    rates: Option<(String, SystemTime)>,
    /// Pure-gold sell price per chỉ from the last live feed (see [`SavedPrices::pure_reference`]).
    pub pure_reference: Option<(f64, SystemTime)>,
}

/// A reference older than this is not used to check read prices.
const REFERENCE_MAX_AGE_SECONDS: u64 = 7 * 24 * 3600;

/// The built-in feed for a shop's own web page: those pages load their prices by script, so
/// reading the page finds none, while the shop's feed has them all.
pub fn builtin_source_for(link: &str) -> Option<PriceSource> {
    let host = link.trim().split("://").nth(1)?.split(['/', '?', '#']).next()?.to_ascii_lowercase();
    let is = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    if is("pnj.com.vn") || is("pnj.io") { Some(PriceSource::Pnj) }
    else if is("sjc.com.vn") { Some(PriceSource::Sjc) }
    else if is("mihong.vn") || is("mihong.com") { Some(PriceSource::MiHong) }
    else { None }
}

/// Whether a metal is priced only by the user's own number.
/// (With a domestic source; world sources also price silver and platinum.)
pub fn typed_only(material_id: &str) -> bool {
    spec(material_id).is_none_or(|s| s.fineness.is_none() || matches!(s.group, MetalGroup::Silver | MetalGroup::Platinum | MetalGroup::Palladium | MetalGroup::Other))
}

fn no_window(command: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flash.
        command.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    let _ = command;
}

fn fetch(url: &str, headers: &[&str], limit: usize) -> std::result::Result<String, String> {
    let mut command = std::process::Command::new("curl");
    // A browser-like agent: some shop pages refuse unknown clients.
    command.args(["-sS", "-L", "--compressed", "--max-time", &FETCH_TIMEOUT_SECONDS.to_string(),
        "-A", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) OM9"]);
    for header in headers { command.args(["-H", header]); }
    command.arg("--").arg(url);
    no_window(&mut command);
    let output = command.output().map_err(|e| format!("curl: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().chars().take(200).collect());
    }
    if output.stdout.len() > limit { return Err("price page too large".into()); }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// A web address "Gắn link" accepts: http(s) only, no spaces or quotes.
pub fn valid_link(link: &str) -> bool {
    let link = link.trim();
    (link.starts_with("https://") || link.starts_with("http://")) && link.len() > 10 && link.len() < 2048
        && !link.chars().any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '\'')
}

/// Windows OCR (Windows.Media.Ocr, built into Windows 10/11) through Windows PowerShell. Prints
/// every word as `x<TAB>y<TAB>height<TAB>text`; [`om9_core::metal_price::ocr_words_to_text`]
/// puts the rows back together.
const OCR_SCRIPT: &str = r#"param([string]$Mode)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName System.Windows.Forms, System.Drawing, System.Runtime.WindowsRuntime
$path = $null
if ($Mode -eq 'paste') {
  $img = [System.Windows.Forms.Clipboard]::GetImage()
  if (-not $img) { $files = [System.Windows.Forms.Clipboard]::GetFileDropList(); if ($files.Count -gt 0) { $path = $files[0] } }
  else { $path = Join-Path $env:TEMP 'om9-price-board.png'; $img.Save($path, [System.Drawing.Imaging.ImageFormat]::Png) }
  if (-not $path) { [Console]::Error.WriteLine('NO_CLIPBOARD_IMAGE'); exit 3 }
} else {
  $owner = New-Object System.Windows.Forms.Form -Property @{ TopMost = $true; ShowInTaskbar = $false }
  $dialog = New-Object System.Windows.Forms.OpenFileDialog
  $dialog.Filter = 'Images|*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.tif;*.tiff|All files|*.*'
  if ($dialog.ShowDialog($owner) -ne 'OK') { exit 4 }
  $path = $dialog.FileName
}
$null = [Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime]
$null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics, ContentType = WindowsRuntime]
$asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($op, [Type]$type) { $task = $asTask.MakeGenericMethod($type).Invoke($null, @($op)); $null = $task.Wait(-1); $task.Result }
$file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($path)) ([Windows.Storage.StorageFile])
$stream = Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
$decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
$bitmap = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
$engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
if (-not $engine) { $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage((New-Object Windows.Globalization.Language 'en-US')) }
if (-not $engine) { [Console]::Error.WriteLine('NO_OCR_LANGUAGE'); exit 5 }
$result = Await ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
$inv = [Globalization.CultureInfo]::InvariantCulture
foreach ($line in $result.Lines) { foreach ($w in $line.Words) {
  $r = $w.BoundingRect
  [Console]::Out.WriteLine(($r.X.ToString($inv) + "`t" + $r.Y.ToString($inv) + "`t" + $r.Height.ToString($inv) + "`t" + $w.Text))
} }
"#;

fn ocr(input: ImageInput) -> std::result::Result<String, String> {
    if !cfg!(windows) { return Err("đọc ảnh (OCR) chỉ có trên Windows".into()); }
    let script = std::env::temp_dir().join("om9-price-ocr.ps1");
    // UTF-8 with BOM so Windows PowerShell 5.1 reads the script as UTF-8.
    std::fs::write(&script, [b"\xEF\xBB\xBF".as_slice(), OCR_SCRIPT.as_bytes()].concat()).map_err(|e| format!("OCR script: {e}"))?;
    let mut command = std::process::Command::new("powershell.exe");
    command.args(["-NoProfile", "-NonInteractive", "-STA", "-ExecutionPolicy", "Bypass", "-File"]).arg(&script)
        .args(["-Mode", if input == ImageInput::Paste { "paste" } else { "pick" }]);
    // The file dialog needs a window, so only the paste run is hidden.
    if input == ImageInput::Paste { no_window(&mut command); }
    let output = command.output().map_err(|e| format!("PowerShell: {e}"))?;
    let _ = std::fs::remove_file(&script);
    match output.status.code() {
        Some(0) => {}
        Some(3) => return Err("trong clipboard không có ảnh (chụp màn hình hoặc Copy ảnh trước)".into()),
        Some(4) => return Err("chưa chọn ảnh".into()),
        Some(5) => return Err("Windows chưa có ngôn ngữ OCR (Cài đặt › Ngôn ngữ › thêm English)".into()),
        _ => return Err(String::from_utf8_lossy(&output.stderr).trim().lines().next().unwrap_or("OCR failed").chars().take(200).collect()),
    }
    let words = String::from_utf8_lossy(&output.stdout);
    Ok(om9_core::metal_price::ocr_words_to_text(&words))
}

impl MetalPricing {
    pub fn load(&mut self, path: &Path) {
        self.path = Some(path.to_path_buf());
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let Ok(saved) = serde_json::from_str::<SavedPrices>(&text) else { return };
        self.typed = saved.per_chi.into_iter().filter(|(_, v)| v.is_finite() && *v > 0.0).collect();
        self.typed_at = saved.typed_at.map(|s| SystemTime::UNIX_EPOCH + Duration::from_secs(s));
        self.source = PriceSource::ALL.into_iter().find(|s| s.label(false) == saved.source).unwrap_or_default();
        if valid_link(&saved.link) { self.link = saved.link; }
        self.pure_reference = saved.pure_reference.filter(|(v, _)| v.is_finite() && *v > 0.0)
            .map(|(v, at)| (v, SystemTime::UNIX_EPOCH + Duration::from_secs(at)));
    }

    fn save(&self) -> Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        let saved = SavedPrices {
            source: self.source.label(false).to_owned(),
            per_chi: self.typed.clone(),
            typed_at: self.typed_at.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs()),
            link: self.link.clone(),
            pure_reference: self.pure_reference.and_then(|(v, at)| at.duration_since(SystemTime::UNIX_EPOCH).ok().map(|d| (v, d.as_secs()))),
        };
        let text = serde_json::to_string_pretty(&saved).map_err(|_| Error::Invalid("metal prices"))?;
        std::fs::write(path, text).map_err(|e| Error::Io(format!("metal prices: {e}")))
    }

    /// Start a background fetch for the selected source unless one is already running.
    /// "Gắn hình" is never fetched here: it reads a picture only on [`Self::read_image`].
    pub fn refresh(&mut self) {
        let source = self.source;
        if self.job.is_some() { return; }
        let urls: Vec<String> = match source {
            PriceSource::Manual | PriceSource::Image => return,
            PriceSource::Link if !valid_link(&self.link) => return,
            PriceSource::Link => vec![self.link.trim().to_owned()],
            _ => source.urls().into_iter().map(str::to_owned).collect(),
        };
        let cached_rates = self.rates.as_ref().filter(|(_, at)| age(*at) < RATES_REUSE_SECONDS).map(|(text, _)| text.clone());
        let headers = source.headers();
        let limit = if source == PriceSource::Link { MAX_PAGE_BYTES } else { MAX_FEED_BYTES };
        self.spawn(source, move || {
            urls.iter().map(|url| match (&cached_rates, url.as_str() == VIETCOMBANK_RATES) {
                (Some(text), true) => Ok(text.clone()),
                // A world metal that fails (e.g. no platinum quote) leaves that row typed.
                _ => fetch(url, headers, limit).or_else(|e| if url.as_str() == VIETCOMBANK_RATES || urls.len() == 1 || url == &urls[0] { Err(e) } else { Ok(String::new()) }),
            }).collect()
        });
    }

    /// "Gắn hình": read a price board from a picture (file or clipboard) with Windows OCR.
    pub fn read_image(&mut self, input: ImageInput) {
        if self.job.is_some() { return; }
        self.source = PriceSource::Image;
        self.error = None;
        let _ = self.save();
        self.spawn(PriceSource::Image, move || ocr(input).map(|text| vec![text]));
    }

    /// "Gắn link": remember the page and read it.
    /// A shop's own page (PNJ, SJC, Mi Hồng) switches to that shop's built-in feed, returned.
    pub fn set_link(&mut self, link: &str) -> Result<Option<PriceSource>> {
        if !valid_link(link) { return Err(Error::Invalid("price page link (http/https)")); }
        self.link = link.trim().to_owned();
        if let Some(builtin) = builtin_source_for(link) {
            self.source = builtin;
            self.error = None;
            self.refresh();
            self.save()?;
            return Ok(Some(builtin));
        }
        self.source = PriceSource::Link;
        self.error = None;
        self.table = None;
        self.refresh();
        self.save()?;
        Ok(None)
    }

    fn spawn(&mut self, source: PriceSource, work: impl FnOnce() -> std::result::Result<Vec<String>, String> + Send + 'static) {
        let (sender, receiver) = mpsc::sync_channel(1);
        let spawned = std::thread::Builder::new().name("om9-metal-price".into())
            .spawn(move || { let _ = sender.send(work()); });
        match spawned {
            Ok(_) => self.job = Some((source, receiver)),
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
        if let Ok(documents) = &result
            && source.world()
            && let Some(rates) = documents.last().filter(|t| !t.is_empty())
            && self.rates.as_ref().is_none_or(|(old, _)| old != rates)
        {
            self.rates = Some((rates.clone(), SystemTime::now()));
        }
        // A page the reader cannot handle must end in a message, never take the app down.
        let parse = |documents: Vec<String>| std::panic::catch_unwind(|| source.parse_all(&documents))
            .unwrap_or(Err(Error::Invalid("price page could not be read")))
            .map_err(|e| e.to_string());
        match result.and_then(parse) {
            Ok(mut table) => {
                if matches!(source, PriceSource::Link | PriceSource::Image) {
                    // Check what was read against the last live price as well as the other rows.
                    let reference = self.pure_reference.filter(|(_, at)| age(*at) < REFERENCE_MAX_AGE_SECONDS).map(|(v, _)| v);
                    om9_core::metal_price::check_quotes(&mut table.quotes, reference);
                } else if let Some(pure) = live_pure_gold(&table) {
                    self.pure_reference = Some((pure, SystemTime::now()));
                    let _ = self.save();
                }
                self.table = Some((source, table, SystemTime::now()));
                self.error = None;
            }
            Err(error) if matches!(source, PriceSource::Link | PriceSource::Image) && error.contains("karat prices") => {
                self.error = Some(if source == PriceSource::Link {
                    "trang này không có bảng giá đọc được (giá có thể được tải bằng script); dùng nguồn có sẵn hoặc Gắn hình".into()
                } else { "không thấy dòng giá theo tuổi vàng trong ảnh".into() });
            }
            Err(error) => self.error = Some(error),
        }
        true
    }

    /// Whether the online table is missing or older than one hour.
    pub fn needs_refresh(&self) -> bool {
        match self.source {
            PriceSource::Manual | PriceSource::Image => return false,
            PriceSource::Link if !valid_link(&self.link) => return false,
            _ => {}
        }
        self.table.as_ref().is_none_or(|(s, _, at)| *s != self.source || age(*at) > STALE_AFTER_SECONDS)
    }

    pub fn set_source(&mut self, source: PriceSource) -> Result<()> {
        if source == self.source { return Ok(()); }
        self.source = source;
        self.error = None;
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
        if self.source == PriceSource::Manual { return None; }
        let metal = spec(material_id)?;
        let (source, table, at) = self.table.as_ref()?;
        if *source != self.source { return None; }
        let stale = age(*at) > STALE_AFTER_SECONDS;
        if let Some(world) = &table.world {
            // Raw metal value: pure metal per chỉ × metal content, no making charge.
            let content = |element: Element, default: f64| metal.composition.iter()
                .find(|(e, _)| *e == element).map_or(default, |(_, percent)| percent / 100.0);
            let value = match metal.group {
                MetalGroup::Silver => world.silver_per_chi? * content(Element::Ag, 0.925),
                MetalGroup::Platinum => world.platinum_per_chi? * content(Element::Pt, 0.95),
                MetalGroup::Palladium | MetalGroup::Other => return None,
                _ => world.gold_per_chi * metal.fineness? as f64 / 1000.0,
            };
            return Some(RowPrice { per_chi: value, origin: PriceOrigin::Online, stale });
        }
        let fineness = metal.fineness?;
        if typed_only(material_id) { return None; }
        let quote = table.quote(fineness)?;
        Some(RowPrice { per_chi: quote.sell_per_chi, origin: PriceOrigin::Online, stale })
    }

    /// "SJC · cập nhật 08:36 22/12/2026" — the line under the total.
    pub fn status_line(&self, vi: bool) -> String {
        match (&self.table, self.source) {
            (_, PriceSource::Manual) => if vi { "Giá tự nhập".into() } else { "Typed prices".into() },
            (Some((source, table, at)), _) if *source == self.source && table.world.is_some() => {
                let minutes = age(*at) / 60;
                let usd = table.world.map_or(0.0, |w| w.usd_vnd);
                if vi { format!("{}: giá nguyên liệu thế giới (vàng/bạc/platin nguyên chất × tuổi), chưa tính công · USD {} đ (Vietcombank bán) · tải {minutes} phút trước", source.label(vi), money_plain(usd)) }
                else { format!("{}: world raw-metal value (pure spot × fineness), no making charge · USD {} VND (Vietcombank sell) · fetched {minutes} min ago", source.label(vi), money_plain(usd)) }
            }
            (Some((PriceSource::Link | PriceSource::Image, table, at)), _) => {
                let minutes = age(*at) / 60;
                let from = if self.source == PriceSource::Link { self.link.as_str() } else if vi { "ảnh" } else { "picture" };
                if vi { format!("Đọc được {} dòng giá từ {from} · {minutes} phút trước · kiểm lại số trước khi dùng", table.quotes.len()) }
                else { format!("Read {} price rows from {from} · {minutes} min ago · check the figures", table.quotes.len()) }
            }
            (Some((source, table, at)), _) if *source == self.source => {
                let minutes = age(*at) / 60;
                if vi { format!("Giá {} bán ra nữ trang · nguồn cập nhật {} · tải {} phút trước", source.label(vi), table.published, minutes) }
                else { format!("{} jewellery sell price · published {} · fetched {} min ago", source.label(vi), table.published, minutes) }
            }
            _ if self.job.is_some() => match (self.source, vi) {
                (PriceSource::Image, true) => "Đang đọc ảnh…".into(),
                (PriceSource::Image, false) => "Reading the picture…".into(),
                (_, true) => "Đang tải giá…".into(),
                (_, false) => "Fetching prices…".into(),
            },
            (_, PriceSource::Link) if !valid_link(&self.link) && self.error.is_none() =>
                if vi { "Dán link trang bảng giá rồi bấm Đọc".into() } else { "Paste a price page link, then Read".into() },
            (_, PriceSource::Image) if self.error.is_none() =>
                if vi { "Chọn ảnh hoặc dán ảnh bảng giá".into() } else { "Choose or paste a picture of a price board".into() },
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

/// Pure-gold sell price per chỉ a live table implies: its 99.9 % row, else the median of its
/// rows' pure equivalents, else the world spot.
fn live_pure_gold(table: &PriceTable) -> Option<f64> {
    if let Some(q) = table.quotes.iter().find(|q| q.fineness_permille >= 990) { return Some(q.sell_per_chi / (q.fineness_permille as f64 / 1000.0)); }
    let mut pure: Vec<f64> = table.quotes.iter().map(om9_core::metal_price::pure_equivalent).collect();
    if !pure.is_empty() { pure.sort_by(f64::total_cmp); return Some(pure[pure.len() / 2]); }
    table.world.map(|w| w.gold_per_chi)
}

/// Whole đồng with dot thousands, as written in Vietnam.
fn money_plain(value: f64) -> String {
    let digits = format!("{:.0}", value.max(0.0));
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 { out.push('.'); }
        out.push(c);
    }
    out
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

    #[test]
    fn world_spot_prices_gold_silver_and_platinum_by_metal_content() {
        let docs = [r#"{"price":3600}"#.to_owned(), r#"{"price":40}"#.to_owned(), r#"{"price":1500}"#.to_owned(),
            r#"<Exrate CurrencyCode="USD" Buy="25,870.00" Transfer="25,900.00" Sell="26,000.00"/>"#.to_owned()];
        let table = PriceSource::GoldApi.parse_all(&docs).unwrap();
        let p = MetalPricing { source: PriceSource::GoldApi, table: Some((PriceSource::GoldApi, table, SystemTime::now())), ..Default::default() };
        let pure_gold = 3600.0 * 26_000.0 * 3.75 / 31.103_476_8;
        assert!((p.price("gold_18k_yellow").unwrap().per_chi - pure_gold * 0.75).abs() < 1.0);
        let silver = p.price("sterling_silver").unwrap().per_chi;
        assert!((silver - 40.0 * 26_000.0 * 3.75 / 31.103_476_8 * 0.925).abs() < 1.0, "{silver}");
        assert!(p.price("platinum_950").is_some());
        assert!(p.status_line(true).contains("chưa tính công"));
    }

    #[test]
    fn a_link_must_be_a_plain_web_address() {
        assert!(valid_link("https://www.pnj.com.vn/blog/gia-vang/"));
        assert!(!valid_link("file:///C:/x.html"));
        assert!(!valid_link("https://a.vn/\" & calc"));
        let mut p = MetalPricing::default();
        assert!(p.set_link("ftp://x").is_err());
        p.source = PriceSource::Image;
        assert!(!p.needs_refresh());
    }

    #[test]
    fn shop_pages_switch_to_their_built_in_feed() {
        assert_eq!(builtin_source_for("https://www.pnj.com.vn/blog/gia-vang/"), Some(PriceSource::Pnj));
        assert_eq!(builtin_source_for("https://sjc.com.vn/gia-vang-online"), Some(PriceSource::Sjc));
        assert_eq!(builtin_source_for("https://notpnj.com.vn.example.org/"), None);
        assert_eq!(builtin_source_for("https://giavang.org/"), None);
        let p = priced();
        assert!(live_pure_gold(&p.table.as_ref().unwrap().1).is_some_and(|v| (v - 9_563_000.0 / 0.75).abs() < 1.0));
    }
}
