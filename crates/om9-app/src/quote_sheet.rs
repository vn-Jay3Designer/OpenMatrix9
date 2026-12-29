// SPDX-License-Identifier: LGPL-2.1-or-later
//! Phiếu báo giá (quote sheet) from Metal Weights: a PNG to send to a customer, with the item's
//! picture, the metal, its weight in gram and chỉ, the stones, the gold price per chỉ and the metal
//! amount. No labour or margin is added (the shop's own business). Drawn with the system's UI font
//! (every Vietnamese letter) on a white page, sized for a phone screen.
use om9_core::{Error, Result};
use resvg::tiny_skia::{self, Color, FillRule, Paint, PathBuilder, Pixmap, Rect, Transform};
use std::path::Path;

/// Page width in pixels (a phone screen at 2×; prints well on A5).
const PAGE_W: u32 = 1080;
const MARGIN: f32 = 56.0;
/// The shop is in Vietnam: dates on the sheet are Vietnam time (UTC+7).
const VN_OFFSET_SECONDS: i64 = 7 * 3600;

/// What a quote sheet shows.
#[derive(Debug, Clone, PartialEq)]
pub struct QuoteSheet {
    pub vi: bool,
    /// The model's name.
    pub item: String,
    pub metal: String,
    pub grams: f64,
    pub price_per_chi: Option<f64>,
    /// One line per stone group ("Kim cương tròn 1,30 mm", count, carat).
    pub stones: Vec<(String, usize, f64)>,
    pub stone_grams: f64,
    pub stone_carat: f64,
    /// Where the gold price came from ("SJC · cập nhật 08:36 29/12/2026").
    pub price_note: String,
    /// Seconds since the Unix epoch.
    pub at: u64,
    /// The metal's colour: the item's picture is toned in it (gold, white gold, rose gold …).
    pub tint: Option<[u8; 3]>,
}

/// The colour a metal is shown in on the sheet.
pub fn metal_tint(material_id: &str) -> Option<[u8; 3]> {
    use om9_core::metal_table::MetalGroup;
    Some(match om9_core::metal_table::spec(material_id)?.group {
        MetalGroup::Yellow => [226, 180, 60],
        MetalGroup::Rose => [228, 150, 126],
        MetalGroup::Green => [196, 196, 110],
        MetalGroup::White | MetalGroup::Silver | MetalGroup::Platinum | MetalGroup::Palladium => [206, 212, 220],
        MetalGroup::Other => return None,
    })
}

/// Crop the picture to the item (its opaque pixels) with a margin, and tone it in the metal's
/// colour by its brightness, so a gold ring reads gold whatever its layer colour.
fn prepare_picture(mut picture: image::RgbaImage, tint: Option<[u8; 3]>) -> image::RgbaImage {
    let (w, h) = picture.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (x, y, p) in picture.enumerate_pixels() {
        if p[3] > 8 { x0 = x0.min(x); y0 = y0.min(y); x1 = x1.max(x); y1 = y1.max(y); }
    }
    if x1 < x0 || y1 < y0 { return picture; }
    if let Some([r, g, b]) = tint {
        for p in picture.pixels_mut() {
            if p[3] == 0 { continue; }
            let lum = (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) / 255.0;
            // Shadows stay dark and highlights go towards white, as on polished metal.
            let k = (0.3 + 2.1 * lum).min(1.6);
            let tone = |c: u8| if k <= 1.0 { c as f32 * k } else { c as f32 + (255.0 - c as f32) * (k - 1.0) / 0.6 };
            *p = image::Rgba([tone(r).min(255.0) as u8, tone(g).min(255.0) as u8, tone(b).min(255.0) as u8, p[3]]);
        }
    }
    // The page is painted with colours already multiplied by their opacity.
    for p in picture.pixels_mut().filter(|p| p[3] < 255) {
        for c in 0..3 { p[c] = (p[c] as u16 * p[3] as u16 / 255) as u8; }
    }
    let pad = ((x1 - x0).max(y1 - y0) as f32 * 0.08) as u32;
    let (x0, y0) = (x0.saturating_sub(pad), y0.saturating_sub(pad));
    let (x1, y1) = ((x1 + pad).min(w - 1), (y1 + pad).min(h - 1));
    image::imageops::crop_imm(&picture, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image()
}

impl QuoteSheet {
    pub fn chi(&self) -> f64 { self.grams / om9_core::metal_weight::GRAMS_PER_CHI }
    pub fn amount(&self) -> Option<f64> { self.price_per_chi.map(|p| p * self.chi()) }
}

/// 4.935 → "4,935" on a Vietnamese sheet: a dot there separates thousands, as in the prices.
fn decimal(value: f64, places: usize, vi: bool) -> String {
    let text = format!("{value:.places$}");
    if vi { text.replace('.', ",") } else { text }
}

/// 9146000 → "9.146.000".
pub fn money(value: f64) -> String {
    let digits = format!("{:.0}", value.max(0.0));
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 { out.push('.'); }
        out.push(c);
    }
    out
}

/// "29/12/2026 20:15" in Vietnam time.
pub fn vn_date(at: u64) -> String {
    let t = at as i64 + VN_OFFSET_SECONDS;
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{day:02}/{month:02}/{year} {:02}:{:02}", secs / 3600, secs % 3600 / 60)
}

/// Stone shape in Vietnamese ("pear" → "Giọt nước").
pub fn stone_shape(tag: &str, vi: bool) -> String {
    if !vi { return tag.to_owned(); }
    match tag {
        "round" => "Tròn",
        "oval" => "Oval",
        "princess" | "square" => "Vuông",
        "cushion" | "cushion_square" => "Gối",
        "emerald" | "emerald_square" => "Emerald",
        "pear" => "Giọt nước",
        "marquise" => "Hạt gạo",
        "heart" => "Trái tim",
        "baguette" => "Baguette",
        "trillion" | "triangle" => "Tam giác",
        other => other,
    }
    .to_owned()
}

/// Stone material in Vietnamese ("diamond" → "Kim cương").
pub fn stone_material(material: &str, vi: bool) -> String {
    if !vi { return material.to_owned(); }
    match material {
        "diamond" => "Kim cương",
        "moissanite" => "Moissanite",
        "cz" | "cubic zirconia" => "CZ",
        "ruby" => "Ruby",
        "sapphire" => "Sapphire",
        "emerald" => "Ngọc lục bảo",
        other => other,
    }
    .to_owned()
}

/// Glyph outlines into a tiny-skia path (font units are y-up, the page is y-down).
struct Pen(PathBuilder);

impl skrifa::outline::OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) { self.0.move_to(x, -y); }
    fn line_to(&mut self, x: f32, y: f32) { self.0.line_to(x, -y); }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) { self.0.quad_to(cx, -cy, x, -y); }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) { self.0.cubic_to(a, -b, c, -d, x, -y); }
    fn close(&mut self) { self.0.close(); }
}

/// The sheet's fonts: the system's UI font with every Vietnamese letter (Segoe UI on Windows,
/// DejaVu/Liberation elsewhere), read from the system and never copied, then OM9's own Ubuntu.
struct Fonts { regular: Vec<Vec<u8>>, bold: Vec<Vec<u8>> }

fn fonts() -> &'static Fonts {
    static FONTS: std::sync::OnceLock<Fonts> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| {
        let read = |paths: &[std::path::PathBuf]| paths.iter().find_map(|p| std::fs::read(p).ok());
        let windows = std::env::var_os("WINDIR").map(|w| std::path::PathBuf::from(w).join("Fonts"));
        let pick = |win: &str, others: &[&str]| {
            let mut paths: Vec<std::path::PathBuf> = windows.iter().map(|w| w.join(win)).collect();
            paths.extend(others.iter().map(std::path::PathBuf::from));
            read(&paths)
        };
        let regular = pick("segoeui.ttf", &["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf", "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/System/Library/Fonts/Supplemental/Arial.ttf"]);
        let bold = pick("seguisb.ttf", &["/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf", "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
            "/System/Library/Fonts/Supplemental/Arial Bold.ttf"]);
        let ubuntu = epaint_default_fonts::UBUNTU_LIGHT.to_vec();
        Fonts {
            regular: regular.clone().into_iter().chain([ubuntu.clone()]).collect(),
            bold: bold.into_iter().chain(regular).chain([ubuntu]).collect(),
        }
    })
}

/// Lay out `text`: (font index, glyph, x) per character, and the total width. Each letter comes
/// from the first font that has it.
fn layout(text: &str, size: f32, bold: bool) -> (Vec<(usize, skrifa::GlyphId, f32)>, f32) {
    use skrifa::{FontRef, MetadataProvider, instance::{LocationRef, Size}};
    let list = if bold { &fonts().bold } else { &fonts().regular };
    let faces: Vec<FontRef> = list.iter().filter_map(|data| FontRef::new(data).ok()).collect();
    let mut glyphs = Vec::new();
    let mut x = 0.0;
    for c in text.chars() {
        let found = faces.iter().enumerate().find_map(|(i, face)| face.charmap().map(c).filter(|g| g.to_u32() != 0).map(|g| (i, g)));
        let Some((i, glyph)) = found else { x += size * 0.5; continue };
        glyphs.push((i, glyph, x));
        x += faces[i].glyph_metrics(Size::new(size), LocationRef::default()).advance_width(glyph).unwrap_or(size * 0.5);
    }
    (glyphs, x)
}

/// Width of `text` at `size` pixels.
fn text_width(text: &str, size: f32, bold: bool) -> f32 { layout(text, size, bold).1 }

/// Draw `text` with its baseline at `y`, starting at `x`.
fn draw_text(pixmap: &mut Pixmap, text: &str, x: f32, y: f32, size: f32, color: Color, bold: bool) {
    use skrifa::{FontRef, MetadataProvider, instance::{LocationRef, Size}, outline::DrawSettings};
    let list = if bold { &fonts().bold } else { &fonts().regular };
    let faces: Vec<FontRef> = list.iter().filter_map(|data| FontRef::new(data).ok()).collect();
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    for (i, glyph_id, gx) in layout(text, size, bold).0 {
        let Some(glyph) = faces[i].outline_glyphs().get(glyph_id) else { continue };
        let mut pen = Pen(PathBuilder::new());
        if glyph.draw(DrawSettings::unhinted(Size::new(size), LocationRef::default()), &mut pen).is_ok()
            && let Some(path) = pen.0.finish()
        {
            pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::from_translate(x + gx, y), None);
        }
    }
}

fn fill(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, color: Color) {
    let mut paint = Paint::default();
    paint.set_color(color);
    if let Some(rect) = Rect::from_xywh(x, y, w, h) { pixmap.fill_rect(rect, &paint, Transform::identity(), None); }
}

/// Render the sheet. `picture` is a PNG of the item (a viewport capture), when there is one.
pub fn render(sheet: &QuoteSheet, picture: Option<&[u8]>) -> Result<Pixmap> {
    let vi = sheet.vi;
    let t = |v: &'static str, e: &'static str| if vi { v } else { e };
    let picture = picture.and_then(|bytes| image::load_from_memory(bytes).ok()).map(|img| prepare_picture(img.to_rgba8(), sheet.tint));
    let inner = PAGE_W as f32 - 2.0 * MARGIN;
    // A fixed band, so every sheet looks alike; the item fills it either way round.
    let pic_h = if picture.is_some() { 620.0 } else { 0.0 };
    let stone_lines = if sheet.stones.is_empty() { 0 } else { sheet.stones.len() + 2 };
    let height = (150.0 + pic_h + 40.0 + 90.0 + 4.0 * 64.0 + stone_lines as f32 * 46.0 + 150.0).ceil() as u32;
    let mut page = Pixmap::new(PAGE_W, height).ok_or(Error::Invalid("quote sheet size"))?;
    page.fill(Color::WHITE);
    let ink = Color::from_rgba8(30, 34, 32, 255);
    let muted = Color::from_rgba8(110, 118, 114, 255);
    let green = Color::from_rgba8(0, 81, 38, 255);
    let gold = Color::from_rgba8(176, 132, 20, 255);
    let line = Color::from_rgba8(222, 226, 224, 255);

    // Header band.
    fill(&mut page, 0.0, 0.0, PAGE_W as f32, 120.0, green);
    draw_text(&mut page, t("PHIẾU BÁO GIÁ", "PRICE QUOTE"), MARGIN, 78.0, 46.0, Color::WHITE, true);
    let date = vn_date(sheet.at);
    draw_text(&mut page, &date, PAGE_W as f32 - MARGIN - text_width(&date, 28.0, false), 76.0, 28.0, Color::WHITE, false);
    let mut y = 150.0;

    // The item's picture.
    if let Some(pic) = &picture {
        let scale = (inner / pic.width() as f32).min(pic_h / pic.height().max(1) as f32);
        let (w, h) = (pic.width() as f32 * scale, pic.height() as f32 * scale);
        fill(&mut page, MARGIN, y, inner, pic_h, Color::from_rgba8(244, 246, 245, 255));
        if let Some(src) = tiny_skia::PixmapRef::from_bytes(pic.as_raw(), pic.width(), pic.height()) {
            let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bicubic, ..Default::default() };
            page.draw_pixmap(0, 0, src, &paint, Transform::from_scale(scale, scale).post_translate(MARGIN + (inner - w) / 2.0, y + (pic_h - h) / 2.0), None);
        }
        y += pic_h + 40.0;
    }

    // Model name.
    let name_size = 40.0 * (inner / text_width(&sheet.item, 40.0, true).max(1.0)).clamp(0.4, 1.0);
    draw_text(&mut page, &sheet.item, MARGIN, y + 40.0, name_size, ink, true);
    y += 90.0;

    // The numbers.
    let rows: Vec<(&str, String, Color, f32)> = vec![
        (t("Kim loại", "Metal"), sheet.metal.clone(), ink, 34.0),
        (t("Trọng lượng vàng", "Metal weight"), format!("{} g  ({} chỉ)", decimal(sheet.grams, 3, vi), decimal(sheet.chi(), 3, vi)), ink, 34.0),
        (t("Giá vàng / chỉ", "Gold price / chỉ"), sheet.price_per_chi.map_or_else(|| t("chưa có giá", "no price").to_owned(), |p| format!("{} đ", money(p))), ink, 34.0),
        (t("Tiền vàng", "Metal amount"), sheet.amount().map_or_else(|| "—".to_owned(), |a| format!("{} đ", money(a))), gold, 44.0),
    ];
    for (label, value, color, size) in rows {
        draw_text(&mut page, label, MARGIN, y + 42.0, 30.0, muted, false);
        draw_text(&mut page, &value, PAGE_W as f32 - MARGIN - text_width(&value, size, true), y + 44.0, size, color, true);
        fill(&mut page, MARGIN, y + 62.0, inner, 2.0, line);
        y += 64.0;
    }

    // Stones.
    if !sheet.stones.is_empty() {
        y += 20.0;
        draw_text(&mut page, t("Đá", "Stones"), MARGIN, y + 30.0, 32.0, ink, true);
        y += 46.0;
        for (name, count, carat) in &sheet.stones {
            let right = format!("{count} {}  ·  {} ct", t("viên", "pcs"), decimal(*carat, 2, vi));
            draw_text(&mut page, name, MARGIN, y + 30.0, 28.0, ink, false);
            draw_text(&mut page, &right, PAGE_W as f32 - MARGIN - text_width(&right, 28.0, false), y + 30.0, 28.0, ink, false);
            y += 46.0;
        }
        let total = format!("{} {} ct = {} g  ·  {} {} g", t("Tổng đá", "Stones"), decimal(sheet.stone_carat, 2, vi), decimal(sheet.stone_grams, 3, vi),
            t("cả món", "whole item"), decimal(sheet.grams + sheet.stone_grams, 3, vi));
        draw_text(&mut page, &total, MARGIN, y + 30.0, 28.0, ink, true);
        y += 46.0;
    }

    // Where the price came from.
    y += 40.0;
    if !sheet.price_note.is_empty() {
        let note: String = sheet.price_note.chars().take(90).collect();
        draw_text(&mut page, &note, MARGIN, y, 22.0, muted, false);
    }
    draw_text(&mut page, t("Trọng lượng tính từ mẫu 3D (OM9).", "Weight computed from the 3D model (OM9)."), MARGIN, y + 34.0, 22.0, muted, false);
    Ok(page)
}

/// Render and save as PNG.
pub fn write_png(sheet: &QuoteSheet, picture: Option<&[u8]>, path: &Path) -> Result<()> {
    // `quote=` names the file itself: only ever a picture, never a drawing written over.
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) { return Err(Error::Invalid("quote sheet file (.png)")); }
    let page = render(sheet, picture)?;
    let bytes = page.encode_png().map_err(|e| Error::Io(format!("quote sheet: {e}")))?;
    let tmp = path.with_extension("png.part");
    std::fs::write(&tmp, bytes).map_err(|e| Error::Io(format!("quote sheet: {e}")))?;
    std::fs::rename(&tmp, path).map_err(|e| Error::Io(format!("quote sheet: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_vietnam_time_and_money_has_dot_thousands() {
        // 2026-12-29 13:30 UTC is 20:30 in Vietnam.
        assert_eq!(vn_date(1_798_551_000), "29/12/2026 20:30");
        assert_eq!(vn_date(0), "01/01/1970 07:00");
        assert_eq!(money(4_510_076.4), "4.510.076");
        assert_eq!((decimal(4.935, 3, true).as_str(), decimal(4.935, 3, false).as_str()), ("4,935", "4.935"));
    }

    #[test]
    fn a_sheet_draws_vietnamese_text_and_the_picture() {
        let mut pic = image::RgbaImage::new(40, 30);
        for p in pic.pixels_mut() { *p = image::Rgba([200, 160, 40, 255]); }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(pic).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let sheet = QuoteSheet { vi: true, item: "Nhẫn nữ ổ 6 ly".into(), metal: "Vàng vàng 18K (18KY)".into(), grams: 3.75,
            price_per_chi: Some(9_146_000.0), stones: vec![("Kim cương Tròn 1,30 mm".into(), 12, 0.11)], stone_grams: 0.022, stone_carat: 0.11,
            price_note: "Giá SJC bán ra nữ trang".into(), at: 1_798_551_000, tint: None };
        assert_eq!(sheet.amount(), Some(9_146_000.0));
        let page = render(&sheet, Some(&png)).unwrap();
        assert_eq!(page.width(), PAGE_W);
        // Header, text and picture all left ink on the page.
        let dark = page.pixels().iter().filter(|p| p.red() < 60 && p.green() < 60).count();
        let picture = page.pixels().iter().filter(|p| p.red() == 200 && p.green() == 160).count();
        assert!(dark > 2_000 && picture > 1_000, "dark {dark} picture {picture}");
        assert!(text_width("Vàng", 30.0, false) > 30.0);
        let out = std::env::temp_dir().join(format!("om9-quote-{}.png", std::process::id()));
        write_png(&sheet, None, &out).unwrap();
        assert!(std::fs::metadata(&out).unwrap().len() > 1000);
        assert!(write_png(&sheet, None, &out.with_extension("om9")).is_err());
        let _ = std::fs::remove_file(out);
    }
}
