// SPDX-License-Identifier: LGPL-2.1-or-later
//! Prices per chỉ for the Metal Weights panel: online gold quotes (SJC by default, PNJ, Mi Hồng),
//! world spot (Gold-API, Swissquote) × the Vietcombank USD rate, a pasted link or a picture of a
//! price board (Windows OCR), all fetched off the UI thread; typed shop prices; an order list.
use super::Controller;
use om9_core::metal_price::{PriceSource, PriceTable, STALE_AFTER_SECONDS, VIETCOMBANK_RATES};
use om9_core::price_reader::{PriceLayout, QuoteMetal, Reading, mark_doubtful, read_prices};
use om9_core::metal_table::{Element, MetalGroup, spec};
use om9_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::net::{IpAddr, ToSocketAddrs};
use std::path::Path;
use std::process::Stdio;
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
    /// The unit layout the user confirmed for a site or kind of file ("luong*1000 VND"), by key.
    pub layouts: BTreeMap<String, String>,
    /// The last USD sell rate (Vietcombank), for dollar prices read from a page or file.
    pub usd_vnd: Option<f64>,
}

/// Where "Gắn hình / file" takes its prices from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageInput {
    /// Choose a file: a picture, PDF, text, CSV or spreadsheet.
    Pick,
    /// The clipboard (Ctrl+V): a picture, a screenshot, a copied file or copied text.
    Paste,
    /// A file dropped on the panel or named on the command line.
    File(std::path::PathBuf),
}

/// Rows read from a page, picture or file, waiting for the user to check them. Nothing reaches
/// the metal table until [`MetalPricing::accept_review`].
#[derive(Debug, Clone, PartialEq)]
pub struct PriceReview {
    pub source: PriceSource,
    /// The page, file name, "ảnh dán" or "chữ dán".
    pub origin: String,
    /// The key a confirmed layout is remembered under (site host, "file:xlsx", "paste").
    pub key: String,
    pub text: String,
    /// The unit layout the user chose (detect = what the source says).
    pub layout: PriceLayout,
    pub reading: Reading,
    /// Rows the user keeps (by default: not doubtful, first of each metal and fineness).
    pub keep: Vec<bool>,
}

impl PriceReview {
    fn read(&mut self, usd_vnd: Option<f64>, reference: Option<f64>) {
        let text = std::mem::take(&mut self.text);
        self.reading = std::panic::catch_unwind(|| read_prices(&text, self.layout, usd_vnd)).unwrap_or_default();
        self.text = text;
        mark_doubtful(&mut self.reading.rows, reference);
        self.keep = self.reading.rows.iter().map(|r| !r.doubtful && !r.duplicate).collect();
    }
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
    /// Rows read from a page, picture or file, waiting to be checked.
    pub review: Option<PriceReview>,
    pub layouts: BTreeMap<String, String>,
    pub usd_vnd: Option<f64>,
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

/// Run curl on one address. The answer is read as it comes and curl is stopped past `limit`,
/// so an endless or strongly compressed page never fills the memory.
fn curl(url: &str, args: &[&str], headers: &[&str], limit: usize) -> std::result::Result<String, String> {
    let mut command = std::process::Command::new("curl");
    // A browser-like agent: some shop pages refuse unknown clients.
    command.args(["-sS", "--compressed", "--proto", "=http,https", "--max-time", &FETCH_TIMEOUT_SECONDS.to_string(),
        "-A", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) OM9"]);
    command.args(args);
    for header in headers { command.args(["-H", header]); }
    command.arg("--").arg(url).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    no_window(&mut command);
    let mut child = command.spawn().map_err(|e| format!("curl: {e}"))?;
    let mut body = Vec::new();
    let read = child.stdout.take().map(|out| out.take(limit as u64 + 1).read_to_end(&mut body));
    if body.len() > limit || !matches!(read, Some(Ok(_))) {
        let _ = child.kill();
        let _ = child.wait();
        return Err("price page too large".into());
    }
    let output = child.wait_with_output().map_err(|e| format!("curl: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().chars().take(200).collect());
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// One of the built-in feeds.
fn fetch(url: &str, headers: &[&str], limit: usize) -> std::result::Result<String, String> {
    curl(url, &["-L", "--max-redirs", "5"], headers, limit)
}

/// The host and port of a web address, and the path a site's robots.txt speaks of.
fn address_parts(url: &str) -> Option<(String, u16, String)> {
    let (scheme, rest) = url.split_once("://")?;
    let rest = rest.split('#').next()?;
    let at = rest.find(['/', '?', '\\']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(at);
    let authority = authority.rsplit('@').next()?;
    let default = if scheme.eq_ignore_ascii_case("https") { 443 } else { 80 };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') => (host, if port.is_empty() { default } else { port.parse().ok()? }),
        _ => (authority, default),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    (!host.is_empty()).then(|| (host, port, if path.starts_with('/') { path.to_owned() } else { format!("/{path}") }))
}

/// This computer, the local network and other addresses that are not on the public internet.
fn is_local_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_broadcast() || ip.is_multicast()
            || ip.octets()[0] == 0 || (ip.octets()[0] == 100 && ip.octets()[1] & 0xC0 == 64),
        IpAddr::V6(ip) => ip.to_ipv4().is_some_and(|v4| is_local_address(IpAddr::V4(v4))) || ip.is_loopback() || ip.is_unspecified()
            || ip.is_multicast() || ip.segments()[0] & 0xFE00 == 0xFC00 || ip.segments()[0] & 0xFFC0 == 0xFE80,
    }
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
const OCR_SCRIPT: &str = r##"param([string]$Mode, [string]$Path)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName System.Windows.Forms, System.Drawing, System.Runtime.WindowsRuntime
$path = $null
if ($Mode -eq 'paste') {
  $img = [System.Windows.Forms.Clipboard]::GetImage()
  if (-not $img) {
    $files = [System.Windows.Forms.Clipboard]::GetFileDropList()
    if ($files.Count -gt 0) { [Console]::Out.WriteLine("#PATH`t" + $files[0]); exit 0 }
    $text = [System.Windows.Forms.Clipboard]::GetText()
    if ($text) { [Console]::Out.WriteLine('#TEXT'); [Console]::Out.Write($text); exit 0 }
  }
  else { $path = Join-Path $env:TEMP 'om9-price-board.png'; $img.Save($path, [System.Drawing.Imaging.ImageFormat]::Png) }
  if (-not $path) { [Console]::Error.WriteLine('NO_CLIPBOARD_IMAGE'); exit 3 }
} elseif ($Mode -eq 'pick') {
  $owner = New-Object System.Windows.Forms.Form -Property @{ TopMost = $true; ShowInTaskbar = $false }
  $dialog = New-Object System.Windows.Forms.OpenFileDialog
  $dialog.Filter = 'Price files|*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.tif;*.tiff;*.pdf;*.txt;*.md;*.csv;*.tsv;*.xlsx;*.xlsm;*.ods;*.htm;*.html|All files|*.*'
  if ($dialog.ShowDialog($owner) -ne 'OK') { exit 4 }
  [Console]::Out.WriteLine("#PATH`t" + $dialog.FileName); exit 0
} else { $path = $Path }
$null = [Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime]
$null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics, ContentType = WindowsRuntime]
$asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($op, [Type]$type) { $task = $asTask.MakeGenericMethod($type).Invoke($null, @($op)); if (-not $task.Wait(30000)) { throw 'OCR timeout' }; $task.Result }
$file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($path)) ([Windows.Storage.StorageFile])
$engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
if (-not $engine) { $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage((New-Object Windows.Globalization.Language 'en-US')) }
if (-not $engine) { [Console]::Error.WriteLine('NO_OCR_LANGUAGE'); exit 5 }
$streams = @()
if ($path.ToLower().EndsWith('.pdf')) {
  # A PDF: each of the first 4 pages drawn at twice its size, then read like a picture.
  $null = [Windows.Data.Pdf.PdfDocument, Windows.Data.Pdf, ContentType = WindowsRuntime]
  $pdf = Await ([Windows.Data.Pdf.PdfDocument]::LoadFromFileAsync($file)) ([Windows.Data.Pdf.PdfDocument])
  for ($i = 0; $i -lt [Math]::Min(4, $pdf.PageCount); $i++) {
    $page = $pdf.GetPage($i)
    $out = New-Object Windows.Storage.Streams.InMemoryRandomAccessStream
    $opt = New-Object Windows.Data.Pdf.PdfPageRenderOptions
    $opt.DestinationWidth = [uint32][Math]::Min(4000, $page.Size.Width * 2)
    $asAction = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncAction' })[0]
    if (-not $asAction.Invoke($null, @($page.RenderToStreamAsync($out, $opt))).Wait(30000)) { throw 'PDF timeout' }
    $streams += $out
  }
} else {
  $streams += (Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream]))
}
$inv = [Globalization.CultureInfo]::InvariantCulture
$top = 0.0
foreach ($stream in $streams) {
  $decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
  $bitmap = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
  $result = Await ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
  foreach ($line in $result.Lines) { foreach ($w in $line.Words) {
    $r = $w.BoundingRect
    [Console]::Out.WriteLine(($r.X.ToString($inv) + "`t" + ($r.Y + $top).ToString($inv) + "`t" + $r.Height.ToString($inv) + "`t" + $w.Text))
  } }
  $top += $bitmap.PixelHeight + 100
}
"##;

/// Run the Windows helper: pick a file, read the clipboard, or OCR a picture/PDF.
fn run_ocr_script(mode: &str, path: Option<&Path>) -> std::result::Result<String, String> {
    if !cfg!(windows) { return Err("đọc ảnh/PDF (OCR) và chọn file chỉ có trên Windows; trên máy này hãy kéo thả file chữ, CSV hoặc Excel".into()); }
    let script = std::env::temp_dir().join("om9-price-ocr.ps1");
    // UTF-8 with BOM so Windows PowerShell 5.1 reads the script as UTF-8.
    std::fs::write(&script, [b"\xEF\xBB\xBF".as_slice(), OCR_SCRIPT.as_bytes()].concat()).map_err(|e| format!("OCR script: {e}"))?;
    let mut command = std::process::Command::new("powershell.exe");
    command.args(["-NoProfile", "-NonInteractive", "-STA", "-ExecutionPolicy", "Bypass", "-File"]).arg(&script).args(["-Mode", mode]);
    if let Some(path) = path { command.arg("-Path").arg(path); }
    // The file dialog needs a window, so only the other runs are hidden.
    if mode != "pick" { no_window(&mut command); }
    let output = command.output().map_err(|e| format!("PowerShell: {e}"))?;
    let _ = std::fs::remove_file(&script);
    match output.status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        Some(3) => Err("trong clipboard không có ảnh, file hay chữ (chụp màn hình hoặc Copy trước)".into()),
        Some(4) => Err("chưa chọn file".into()),
        Some(5) => Err("Windows chưa có ngôn ngữ OCR (Cài đặt › Ngôn ngữ › thêm English)".into()),
        _ => Err(String::from_utf8_lossy(&output.stderr).trim().lines().next().unwrap_or("OCR failed").chars().take(200).collect()),
    }
}

/// Text of a price file: read directly, or by OCR for pictures and PDF.
fn read_price_file(path: &Path) -> std::result::Result<String, String> {
    use super::price_files::PriceFileKind;
    match PriceFileKind::of(path) {
        Some(kind) if kind.needs_ocr() => run_ocr_script("file", Some(path)).map(|words| om9_core::metal_price::ocr_words_to_text(&words)),
        _ => super::price_files::read_text(path),
    }
}

/// The text behind an input, where it came from, and the key its layout is remembered under.
fn read_input(input: ImageInput) -> std::result::Result<Vec<String>, String> {
    let file = |path: std::path::PathBuf| {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        read_price_file(&path).map(|text| vec![text, name, format!("file:{ext}")])
    };
    let picked = |out: String| -> std::result::Result<Vec<String>, String> {
        if let Some(path) = out.strip_prefix("#PATH\t") { return file(std::path::PathBuf::from(path.trim())); }
        if let Some(text) = out.strip_prefix("#TEXT") { return Ok(vec![text.trim_start_matches(['\r', '\n']).to_owned(), "chữ dán".into(), "paste".into()]); }
        Ok(vec![om9_core::metal_price::ocr_words_to_text(&out), "ảnh dán".into(), "paste".into()])
    };
    match input {
        ImageInput::File(path) => file(path),
        ImageInput::Pick => picked(run_ocr_script("pick", None)?),
        ImageInput::Paste => picked(run_ocr_script("paste", None)?),
    }
}

/// Whether robots.txt lets a program read `path`: the rules for "*" (or "om9"), longest match
/// wins, Allow wins a tie. Shops that refuse automatic reading are never read.
pub fn robots_allows(robots: &str, path: &str) -> bool {
    let mut rules: Vec<(bool, String)> = Vec::new();
    let mut ours = false;
    let mut in_agents = false;
    for line in robots.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((key, value)) = line.split_once(':') else { continue };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        match key.as_str() {
            "user-agent" => {
                if !in_agents { ours = false; }
                in_agents = true;
                let agent = value.to_ascii_lowercase();
                if agent == "*" || agent.contains("om9") { ours = true; }
            }
            "allow" | "disallow" => {
                in_agents = false;
                if ours && !value.is_empty() { rules.push((key == "allow", value.to_owned())); }
            }
            _ => in_agents = false,
        }
    }
    let matches = |pattern: &str| {
        let (pattern, anchored) = pattern.strip_suffix('$').map_or((pattern, false), |p| (p, true));
        let parts: Vec<&str> = pattern.split('*').collect();
        let mut at = 0usize;
        for (i, part) in parts.iter().enumerate() {
            if i == 0 { if !path.starts_with(part) { return false; } at = part.len(); continue; }
            match path[at..].find(part) { Some(found) => at += found + part.len(), None => return false }
        }
        !anchored || at == path.len() || parts.last().is_some_and(|p| p.is_empty())
    };
    rules.iter().filter(|(_, p)| matches(p)).max_by_key(|(allow, p)| (p.len(), *allow)).is_none_or(|(allow, _)| *allow)
}

/// Read a web page the polite way: robots.txt first, a clear message when the site refuses.
/// Redirects are followed one by one, each under the rules of the site it leads to; a page on
/// the internet cannot send OM9 to this computer or the local network.
fn fetch_page(url: &str) -> std::result::Result<String, String> {
    const NEXT: &str = "\nOM9-NEXT:";
    let write_out = format!("{NEXT}%{{redirect_url}}");
    let mut url = url.to_owned();
    let mut from_internet = false;
    for _ in 0..5 {
        let (host, port, path) = address_parts(&url).ok_or("link")?;
        let addresses: Vec<IpAddr> = (host.as_str(), port).to_socket_addrs().map(|a| a.map(|a| a.ip()).collect()).unwrap_or_default();
        let local = host == "localhost" || host.ends_with(".localhost") || addresses.iter().any(|ip| is_local_address(*ip));
        if local && from_internet { return Err("REFUSED redirect".into()); }
        from_internet |= !local;
        // Use an address just checked (IPv4 first), not a second answer from the name server.
        let pin = addresses.iter().find(|ip| ip.is_ipv4()).or(addresses.first())
            .map(|ip| if ip.is_ipv4() { ip.to_string() } else { format!("[{ip}]") }).unwrap_or_default();
        let resolve = format!("{host}:{port}:{pin}");
        let mut args = Vec::new();
        if !addresses.is_empty() && host.parse::<IpAddr>().is_err() { args.extend(["--resolve", resolve.as_str()]); }
        let origin = url.split("://").next().unwrap_or("https");
        let site = if host.contains(':') { format!("{origin}://[{host}]:{port}/robots.txt") } else { format!("{origin}://{host}:{port}/robots.txt") };
        if let Ok(robots) = curl(&site, &[args.as_slice(), &["--fail"]].concat(), &[], 256 * 1024)
            && !robots.trim_start().starts_with('<')
            && !robots_allows(&robots, &path)
        {
            return Err("REFUSED robots".into());
        }
        args.extend(["--fail", "-w", write_out.as_str()]);
        let mut page = curl(&url, &args, &[], MAX_PAGE_BYTES).map_err(|e| {
            let code = [401, 403, 429, 451].into_iter().find(|c| e.contains(&format!(" {c}")));
            match code { Some(c) => format!("REFUSED {c}"), None => e }
        })?;
        let mark = page.rfind(NEXT).ok_or("curl")?;
        let next = page[mark + NEXT.len()..].trim().to_owned();
        page.truncate(mark);
        if next.is_empty() { return Ok(page); }
        if !valid_link(&next) { return Err("REFUSED redirect".into()); }
        url = next;
    }
    Err("too many redirects".into())
}

impl MetalPricing {
    pub fn load(&mut self, path: &Path) {
        self.path = Some(path.to_path_buf());
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let Ok(saved) = serde_json::from_str::<SavedPrices>(&text) else { return };
        self.typed = saved.per_chi.into_iter().filter(|(_, v)| v.is_finite() && *v > 0.0).collect();
        self.typed_at = saved.typed_at.map(|s| SystemTime::UNIX_EPOCH + Duration::from_secs(s));
        self.source = PriceSource::ALL.into_iter().find(|s| s.label(false) == saved.source)
            .or_else(|| (saved.source == "From a picture").then_some(PriceSource::Image)).unwrap_or_default();
        if valid_link(&saved.link) { self.link = saved.link; }
        self.pure_reference = saved.pure_reference.filter(|(v, _)| v.is_finite() && *v > 0.0)
            .map(|(v, at)| (v, SystemTime::UNIX_EPOCH + Duration::from_secs(at)));
        self.layouts = saved.layouts;
        self.usd_vnd = saved.usd_vnd.filter(|v| v.is_finite() && *v > 1000.0);
    }

    fn save(&self) -> Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        let saved = SavedPrices {
            source: self.source.label(false).to_owned(),
            per_chi: self.typed.clone(),
            typed_at: self.typed_at.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs()),
            link: self.link.clone(),
            pure_reference: self.pure_reference.and_then(|(v, at)| at.duration_since(SystemTime::UNIX_EPOCH).ok().map(|d| (v, d.as_secs()))),
            layouts: self.layouts.clone(),
            usd_vnd: self.usd_vnd,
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
        if source == PriceSource::Link {
            let link = urls[0].clone();
            let want_rate = self.usd_vnd.is_none();
            self.spawn(source, move || {
                let page = fetch_page(&link)?;
                let rates = if want_rate { fetch(VIETCOMBANK_RATES, &[], MAX_FEED_BYTES).unwrap_or_default() } else { String::new() };
                Ok(vec![page, rates])
            });
            return;
        }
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

    /// "Gắn hình / file": read prices from a picture, PDF, note or sheet (picked, pasted or
    /// dropped). The rows go to [`Self::review`] for the user to check.
    pub fn read_image(&mut self, input: ImageInput) {
        if self.job.is_some() { return; }
        self.source = PriceSource::Image;
        self.error = None;
        let _ = self.save();
        self.spawn(PriceSource::Image, move || read_input(input));
    }

    /// Text copied from a price page or a note and pasted into the panel.
    pub fn read_text(&mut self, text: &str) { self.read_text_from(text, "chữ dán", "paste"); }

    /// Text from a named file (`key` remembers its layout, e.g. "file:csv").
    pub fn read_text_from(&mut self, text: &str, origin: &str, key: &str) {
        self.source = PriceSource::Image;
        self.error = None;
        self.start_review(PriceSource::Image, origin.to_owned(), key.to_owned(), text.to_owned());
    }

    fn reference(&self) -> Option<f64> {
        self.pure_reference.filter(|(_, at)| age(*at) < REFERENCE_MAX_AGE_SECONDS).map(|(v, _)| v)
    }

    fn start_review(&mut self, source: PriceSource, origin: String, key: String, mut text: String) {
        // A pasted text or an unpacked sheet is read on the window's thread: no more than a page.
        if text.len() > MAX_PAGE_BYTES { text.truncate(text.floor_char_boundary(MAX_PAGE_BYTES)); }
        let layout = self.layouts.get(&key).map(|code| PriceLayout::from_code(code)).unwrap_or_default();
        let mut review = PriceReview { source, origin, key, text, layout, reading: Reading::default(), keep: Vec::new() };
        review.read(self.usd_vnd, self.reference());
        if review.reading.rows.is_empty() {
            self.error = Some(if review.reading.needs_usd_rate {
                "có giá USD nhưng chưa có tỷ giá: chọn nguồn Gold-API một lần để lấy tỷ giá Vietcombank".into()
            } else if source == PriceSource::Link {
                "trang này không có bảng giá đọc được (thường do giá được tải bằng script). Cách khác: mở trang trong trình duyệt, bôi đen bảng giá, Ctrl+C rồi Ctrl+V vào đây; hoặc chụp màn hình (Win+Shift+S) rồi Ctrl+V".into()
            } else { "không thấy dòng giá nào (tuổi vàng, bạc, bạch kim kèm giá)".into() });
            self.review = None;
            return;
        }
        self.review = Some(review);
    }

    /// Read the waiting rows again in another unit layout (the user's choice).
    pub fn review_layout(&mut self, layout: PriceLayout) {
        let (usd, reference) = (self.usd_vnd, self.reference());
        if let Some(review) = self.review.as_mut() { review.layout = layout; review.read(usd, reference); }
    }

    /// Use the rows the user kept: they become the price table; a layout the user chose is
    /// remembered for this site or kind of file.
    pub fn accept_review(&mut self) -> Result<usize> {
        let review = self.review.take().ok_or(Error::Missing("price rows to use"))?;
        let mut quotes: Vec<_> = review.reading.rows.iter().zip(&review.keep).filter(|(_, keep)| **keep)
            .map(|(row, _)| { let mut q = row.quote(); q.doubtful = false; q }).collect();
        // One row per metal and fineness: the first kept.
        let mut seen = Vec::new();
        quotes.retain(|q| { let key = (q.metal, q.fineness_permille); let new = !seen.contains(&key); seen.push(key); new });
        if quotes.is_empty() { return Err(Error::Missing("price rows to use")); }
        if !review.layout.is_detect() { self.layouts.insert(review.key.clone(), review.layout.code()); }
        let count = quotes.len();
        self.source = review.source;
        self.table = Some((review.source, PriceTable { quotes, published: review.origin.clone(), world: None }, SystemTime::now()));
        self.error = None;
        self.save()?;
        Ok(count)
    }

    pub fn discard_review(&mut self) { self.review = None; }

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
        self.review = None;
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
        if matches!(source, PriceSource::Link | PriceSource::Image) {
            // Rows from a page, picture or file wait for the user to check them.
            match result {
                Ok(documents) => {
                    let mut documents = documents.into_iter();
                    let text = documents.next().unwrap_or_default();
                    let (origin, key) = if source == PriceSource::Link {
                        if let Some(usd) = documents.next().filter(|t| !t.is_empty()).and_then(|t| om9_core::metal_price::vietcombank_usd_sell(&t).ok()) {
                            self.usd_vnd = Some(usd);
                        }
                        let host = self.link.split("://").nth(1).and_then(|r| r.split(['/', '?', '#']).next()).unwrap_or("").to_ascii_lowercase();
                        (self.link.clone(), format!("site:{host}"))
                    } else {
                        (documents.next().unwrap_or_default(), documents.next().unwrap_or_default())
                    };
                    self.start_review(source, origin, key, text);
                }
                Err(error) if error.starts_with("REFUSED") => {
                    self.error = Some(format!("trang này không cho phần mềm tự đọc ({}). Mở trang trong trình duyệt, bôi đen bảng giá, Ctrl+C rồi Ctrl+V vào đây, hoặc chụp màn hình rồi Ctrl+V",
                        error.trim_start_matches("REFUSED ")));
                }
                Err(error) => self.error = Some(error),
            }
            return true;
        }
        match result.and_then(parse) {
            Ok(table) => {
                if let Some(world) = &table.world { self.usd_vnd = Some(world.usd_vnd); }
                if let Some(pure) = live_pure_gold(&table) {
                    self.pure_reference = Some((pure, SystemTime::now()));
                    let _ = self.save();
                }
                self.table = Some((source, table, SystemTime::now()));
                self.error = None;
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
        let read_metal = match metal.group {
            MetalGroup::Silver => Some((QuoteMetal::Silver, 925)),
            MetalGroup::Platinum => Some((QuoteMetal::Platinum, 950)),
            MetalGroup::Palladium => Some((QuoteMetal::Palladium, 950)),
            _ => None,
        };
        if let Some((kind, default)) = read_metal {
            // Silver and platinum rows come only from a page, picture or file the user checked.
            let quote = table.quote_of(kind, metal.fineness.unwrap_or(default))?;
            return Some(RowPrice { per_chi: quote.sell_per_chi, origin: PriceOrigin::Online, stale: false });
        }
        let fineness = metal.fineness?;
        if typed_only(material_id) { return None; }
        let quote = table.quote(fineness)?;
        Some(RowPrice { per_chi: quote.sell_per_chi, origin: PriceOrigin::Online, stale })
    }

    /// "SJC · cập nhật 08:36 22/12/2026" — the line under the total.
    pub fn status_line(&self, vi: bool) -> String {
        if let Some(review) = &self.review {
            let kept = review.keep.iter().filter(|k| **k).count();
            return if vi { format!("Đọc được {} dòng từ {} — kiểm lại rồi bấm \"Dùng {kept} giá này\"", review.reading.rows.len(), review.origin) }
                else { format!("Read {} rows from {} — check them, then \"Use these {kept} prices\"", review.reading.rows.len(), review.origin) };
        }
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
                let from = if table.published.is_empty() { if vi { "ảnh/file" } else { "picture/file" } } else { table.published.as_str() };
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
                if vi { "Chọn file, kéo thả, hoặc Ctrl+V ảnh / chữ copy từ trang giá".into() } else { "Choose or drop a file, or Ctrl+V a picture or copied text".into() },
            _ => match &self.error {
                Some(e) => if vi { format!("Không tải được giá ({e}) — nhập tay") } else { format!("Price fetch failed ({e}) — type prices") },
                None => String::new(),
            },
        }
    }

    /// Where a price comes from, in words for a customer: no reading hints, links or errors.
    pub fn customer_note(&self, material_id: &str, vi: bool) -> String {
        match (self.price(material_id).map(|p| p.origin), &self.table) {
            (Some(PriceOrigin::Typed), _) => if vi { "Giá theo bảng giá của cửa hàng".into() } else { "Price from the shop's own list".into() },
            (Some(PriceOrigin::Online), Some((PriceSource::Link | PriceSource::Image, ..))) =>
                if vi { "Giá theo bảng giá tham khảo".into() } else { "Price from a reference price list".into() },
            (Some(PriceOrigin::Online), Some((source, table, _))) if table.world.is_some() =>
                if vi { format!("Giá nguyên liệu thế giới ({}), chưa tính công", source.label(vi)) }
                else { format!("World raw-metal value ({}), no making charge", source.label(vi)) },
            (Some(PriceOrigin::Online), Some((source, table, _))) =>
                if vi { format!("Giá {} bán ra nữ trang · cập nhật {}", source.label(vi), table.published) }
                else { format!("{} jewellery sell price · published {}", source.label(vi), table.published) },
            _ => String::new(),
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

    /// The quote sheet (phiếu báo giá) of an item: metal, weight, the stones of the last stone
    /// report, the price per chỉ and the metal amount. No labour or margin is added.
    pub fn metal_quote_sheet_of(&self, material_id: &str, metal: String, grams: f64, vi: bool) -> crate::quote_sheet::QuoteSheet {
        use crate::quote_sheet::{stone_material, stone_shape};
        let (stones, stone_grams, stone_carat) = self.stone_report().map_or((Vec::new(), 0.0, 0.0), |report| {
            let rows = report.rows.iter().map(|row| {
                let size = if (row.length_mm - row.width_mm).abs() < 0.005 { format!("{:.2} mm", row.length_mm) }
                    else { format!("{:.2}×{:.2} mm", row.length_mm, row.width_mm) };
                let size = if vi { size.replace('.', ",") } else { size };
                (format!("{} {} {size}", stone_material(&row.material, vi), stone_shape(row.shape.tag(), vi)), row.count, row.carat)
            }).collect();
            (rows, report.total_grams, report.total_carat)
        });
        crate::quote_sheet::QuoteSheet {
            vi,
            item: self.document().name.clone(),
            metal,
            grams,
            price_per_chi: self.metal_pricing.price(material_id).map(|p| p.per_chi),
            stones,
            stone_grams,
            stone_carat,
            price_note: self.metal_pricing.customer_note(material_id, vi),
            at: SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
            tint: crate::quote_sheet::metal_tint(material_id),
        }
    }

    /// The quote sheet of `material` (or the last single result, else the default metal) from the
    /// last Metal Weights result; MCP's `quote=<file.png>`.
    pub fn metal_quote_sheet(&self, material: Option<&str>, vi: bool) -> Result<crate::quote_sheet::QuoteSheet> {
        let wanted = material.unwrap_or(om9_core::metal_weight::DEFAULT_MATERIAL_ID);
        let single = self.metal_report().filter(|r| material.is_none_or(|m| r.material_id == m));
        let found = match single {
            Some(report) => Some((report.material_id.clone(), report.grams)),
            None => self.metal_catalog_report().and_then(|catalog| catalog.estimates.iter().find_map(|(_, b)| {
                let entry = b.entries.first()?;
                (entry.material_id == wanted).then(|| (entry.material_id.clone(), b.total_grams))
            })),
        };
        let (id, grams) = found.ok_or(Error::Missing("Metal Weights result for the quote (calculate first)"))?;
        let name = om9_core::metal_table::spec(&id).map(|s| s.name(vi).to_owned())
            .or_else(|| self.metal_registry().get(&id).ok().map(|m| m.name.clone())).unwrap_or_else(|| id.clone());
        Ok(self.metal_quote_sheet_of(&id, name, grams, vi))
    }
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

    #[test]
    fn read_rows_wait_for_the_user_and_price_silver_and_platinum_too() {
        let mut p = MetalPricing::default();
        p.read_text("Đơn vị: nghìn đồng/chỉ\nVàng 18K | 9.150 | 9.450\nVàng 14K | 7.100 | 7.400\nBạc 925 | 90 | 95\nBạch kim 950 | 5.000 | 5.200");
        let review = p.review.clone().expect("rows wait for a check");
        assert_eq!(review.reading.rows.len(), 4, "{review:#?}");
        assert!(p.price("gold_18k_yellow").is_none(), "nothing is used before the user accepts");
        assert!(p.status_line(true).contains("kiểm lại"));
        // The user unticks 14K, then uses the rest.
        let i = review.reading.rows.iter().position(|r| r.fineness_permille == 583).unwrap();
        p.review.as_mut().unwrap().keep[i] = false;
        assert_eq!(p.accept_review().unwrap(), 3);
        assert_eq!(p.price("gold_18k_white").unwrap().per_chi, 9_450_000.0);
        assert!(p.price("gold_14k_yellow").is_none());
        assert_eq!(p.customer_note("gold_18k_white", true), "Giá theo bảng giá tham khảo");
        assert_eq!(p.customer_note("gold_14k_yellow", true), "", "no price, no note");
        assert_eq!(p.price("sterling_silver").unwrap().per_chi, 95_000.0);
        assert_eq!(p.price("platinum_950").unwrap().per_chi, 5_200_000.0);
        // A unit chosen by the user is remembered for that kind of source.
        p.read_text("Vàng 18K 9.450 9.800");
        assert!(p.review.as_ref().unwrap().reading.rows[0].guessed);
        p.review_layout(PriceLayout::CHOICES[2].0);
        let row = p.review.as_ref().unwrap().reading.rows[0].clone();
        assert_eq!((row.sell_per_chi, row.guessed), (9_800_000.0, false));
        p.accept_review().unwrap();
        assert_eq!(p.layouts.get("paste").map(String::as_str), Some("chi*1000 VND"));
        p.read_text("Vàng 18K 9.450 9.800");
        assert_eq!(p.review.as_ref().unwrap().layout, PriceLayout::CHOICES[2].0, "remembered");
        p.discard_review();
        assert!(p.review.is_none());
        p.read_text("không có giá nào");
        assert!(p.review.is_none() && p.error.as_deref().is_some_and(|e| e.contains("không thấy")));
    }

    #[test]
    fn pages_cannot_send_om9_to_the_local_network() {
        let parts = |url| address_parts(url).unwrap();
        assert_eq!(parts("https://a.vn/gia?x=1#y"), ("a.vn".into(), 443, "/gia?x=1".into()));
        assert_eq!(parts("http://user@A.vn:8080"), ("a.vn".into(), 8080, "/".into()));
        assert_eq!(parts("http://[::1]:81/x"), ("::1".into(), 81, "/x".into()));
        for ip in ["127.0.0.1", "10.1.2.3", "192.168.1.1", "172.16.0.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "::1", "fe80::1", "fd00::1", "::ffff:192.168.1.1"] {
            assert!(is_local_address(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "100.128.0.1", "172.32.0.1", "2606:4700::1111"] {
            assert!(!is_local_address(ip.parse().unwrap()), "{ip}");
        }
    }

    /// A small web server: a redirect is followed, robots.txt of the page counts, and a page
    /// that never ends is cut off.
    #[test]
    fn pages_are_read_with_redirects_robots_and_a_size_limit() {
        use std::io::Write;
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.local_addr().unwrap());
        std::thread::spawn(move || for stream in server.incoming().flatten() {
            std::thread::spawn(move || {
                let mut stream = stream;
                let mut request = [0u8; 2048];
                let n = stream.read(&mut request).unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..n]).into_owned();
                let ok = |body: &str| format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let answer = match request.split(' ').nth(1).unwrap_or("") {
                    "/robots.txt" => ok("User-agent: *\nDisallow: /cam\n"),
                    "/cu" => "HTTP/1.1 302 Found\r\nLocation: /moi\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
                    "/di" => "HTTP/1.1 302 Found\r\nLocation: /cam\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
                    "/file" => "HTTP/1.1 302 Found\r\nLocation: file:///etc/passwd\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
                    "/vong" => "HTTP/1.1 302 Found\r\nLocation: /vong\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
                    "/kin" => "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
                    "/mai" => {
                        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
                        while stream.write_all(&[b'x'; 65536]).is_ok() {}
                        return;
                    }
                    _ => ok("Vàng 18K 9.450.000"),
                };
                let _ = stream.write_all(answer.as_bytes());
            });
        });
        let get = |path: &str| fetch_page(&format!("{base}{path}"));
        assert_eq!(get("/moi").as_deref(), Ok("Vàng 18K 9.450.000"));
        assert_eq!(get("/cu").as_deref(), Ok("Vàng 18K 9.450.000"));
        assert_eq!(get("/di"), Err("REFUSED robots".into()));
        assert_eq!(get("/kin"), Err("REFUSED 403".into()));
        assert!(get("/file").is_err());
        assert_eq!(get("/vong"), Err("too many redirects".into()));
        assert_eq!(get("/mai"), Err("price page too large".into()));
    }

    #[test]
    fn sites_that_refuse_programs_are_not_read() {
        let robots = "User-agent: Googlebot\nDisallow:\n\nUser-agent: *\nDisallow: /gia-vang\nAllow: /gia-vang/public\nDisallow: /*.json$\n";
        assert!(!robots_allows(robots, "/gia-vang/hom-nay"));
        assert!(robots_allows(robots, "/gia-vang/public/bang"));
        assert!(robots_allows(robots, "/tin-tuc"));
        assert!(!robots_allows(robots, "/api/price.json"));
        assert!(robots_allows("", "/anything"));
        assert!(!robots_allows("User-agent: *\nDisallow: /", "/"));
        assert!(robots_allows("User-agent: OtherBot\nDisallow: /", "/x"));
    }
}
