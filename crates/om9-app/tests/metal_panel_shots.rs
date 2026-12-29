// SPDX-License-Identifier: LGPL-2.1-or-later
//! Pictures of the Metal Weights panel for review (only with OM9_SHOT_DIR set).
#![cfg(feature = "occt-brep")]
use eframe::egui::{self, Pos2, Rect, Vec2};
use om9_addons::i18n::{Lang, Tr};
use om9_app::{session::InvocationOrigin, ui::MatrixApp};
use om9_core::model::Document;

fn frame(app: &mut MatrixApp, ctx: &egui::Context, size: [f32; 2]) {
    let mut output = ctx.run_ui(egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(size[0], size[1]))), ..Default::default()
    }, |ui| app.show(ui));
    output.textures_delta.clear();
}

#[test]
fn metal_panel_pictures() {
    let Some(dir) = std::env::var_os("OM9_SHOT_DIR") else { return };
    for (lang, tag) in [(Lang::Vi, "vi"), (Lang::En, "en")] {
        let mut app = MatrixApp::new(Document::with_template_tolerance("metal shots")).unwrap();
        app.controller.set_translator(if lang == Lang::Vi { Tr::parse("", Lang::Vi).unwrap() } else { Tr::english() });
        app.controller.submit("Box 20 2 3").unwrap();
        let id = *app.controller.document().entities.keys().next().unwrap();
        app.controller.select_objects(&[id]).unwrap();
        app.controller.dispatch("OM9-TOOLS-006", InvocationOrigin::Menu).unwrap();
        app.controller.submit("MetalWeights source=Manual").unwrap();
        for (metal, price) in [("gold_18k_yellow", 9_146_000.), ("gold_14k_yellow", 7_120_000.), ("gold_10k_yellow", 5_050_000.),
            ("gold_18k_white", 9_146_000.), ("gold_14k_white", 7_120_000.), ("gold_18k_rose", 9_146_000.), ("sterling_silver", 280_000.), ("platinum_950", 4_900_000.)] {
            app.controller.metal_pricing_mut().set_typed(metal, Some(price)).unwrap();
        }
        let ctx = egui::Context::default();
        frame(&mut app, &ctx, [1280., 900.]);
        app.controller.calculate_metal_panel().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while app.controller.metal_worker_pending() {
            frame(&mut app, &ctx, [1280., 900.]);
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let name = std::env::var("OM9_SHOT_NAME").unwrap_or_else(|_| "metal".into());
        let out = std::path::Path::new(&dir).join(format!("{name}-{tag}.png"));
        om9_app::ui_replay::screenshot(&mut app, [1280., 900.], 1.0, 20, &out).unwrap();
        if name == "after" {
            // Rows read from text copied off a price page, waiting to be checked.
            app.controller.metal_pricing_mut().read_text("Đơn vị: đồng/chỉ\nThương hiệu | Loại vàng | Giá mua vào | Giá bán ra\n\
                SJC | Nữ trang 75% | 8.950.000 | 9.300.000\nPNJ | Vàng 585 (14K) | 7.364.000 | 8.354.000\nPNJ | Vàng 416 (10K) | 4.950.000 | 5.940.000\n\
                Mi Hồng | Vàng 580 | 7.600.000 | 7.950.000\nBạc 925 | 90.000 | 96.000\nBạch kim 950 | 5.000.000 | 5.200.000");
            let out = std::path::Path::new(&dir).join(format!("review-{tag}.png"));
            om9_app::ui_replay::screenshot(&mut app, [1280., 1700.], 1.0, 20, &out).unwrap();
        }
    }
}

/// A sample quote sheet (phiếu báo giá) with the item's picture: OM9_SHOT_NAME=quote.
#[test]
fn quote_sheet_picture() {
    let Some(dir) = std::env::var_os("OM9_SHOT_DIR") else { return };
    if std::env::var("OM9_SHOT_NAME").ok().as_deref() != Some("quote") { return; }
    let mut app = MatrixApp::new(Document::with_template_tolerance("Nhẫn trơn 18K")).unwrap();
    app.controller.set_translator(Tr::parse("", Lang::Vi).unwrap());
    for step in ["Torus", "0,0,0", "9.6", "1.3"] { app.controller.submit(step).unwrap(); }
    let ids: Vec<_> = app.controller.document().entities.keys().copied().collect();
    app.controller.select_objects(&ids).unwrap();
    // The same line an MCP client sends; `quote=` weighs at once, even in the app.
    let plain = std::path::Path::new(&dir).join("phieu-bao-gia-mcp.png");
    app.controller.submit(&format!("MetalWeights material=gold_18k_yellow source=Manual price=9.146.000 quote=\"{}\"", plain.display())).unwrap();
    assert!(plain.exists());
    let sheet = app.controller.metal_quote_sheet(Some("gold_18k_yellow"), true).unwrap();
    let out = std::path::Path::new(&dir).join("phieu-bao-gia-vi.png");
    let _ = std::fs::remove_file(&out);
    // The viewports are laid out once, as in the running app before the button is clicked.
    om9_app::ui_replay::screenshot(&mut app, [1280., 900.], 1.0, 3, &std::path::Path::new(&dir).join("quote-app.png")).unwrap();
    app.start_quote_sheet_to(sheet, out.clone());
    om9_app::ui_replay::screenshot(&mut app, [1280., 900.], 1.0, 60, &std::path::Path::new(&dir).join("quote-app.png")).unwrap();
    assert!(out.exists(), "the sheet was written after the picture");
}
