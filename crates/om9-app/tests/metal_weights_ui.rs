// SPDX-License-Identifier: LGPL-2.1-or-later
//! Headless egui coverage of the Metal Weights builder controls.
#![cfg(feature = "occt-brep")]
use eframe::egui::{self, Event, Modifiers, Pos2, Rect, Shape, Vec2};
use om9_app::{session::InvocationOrigin, ui::MatrixApp};
use om9_core::model::Document;

thread_local! {
    /// Screen height of the test window: a tall one shows the whole panel without scrolling.
    static HEIGHT: std::cell::Cell<f32> = const { std::cell::Cell::new(900.) };
}

fn frame(app: &mut MatrixApp, ctx: &egui::Context, events: Vec<Event>) -> egui::FullOutput {
    let mut output = ctx.run_ui(egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280., HEIGHT.with(|h| h.get())))),
        events, ..Default::default()
    }, |ui| app.show(ui));
    output.textures_delta.clear();
    output
}

fn find_text(shape: &Shape, needle: &str) -> Option<Pos2> {
    match shape {
        Shape::Text(text) if text.galley.job.text == needle => Some(text.pos + text.galley.size() / 2.),
        Shape::Vec(shapes) => shapes.iter().find_map(|shape| find_text(shape, needle)),
        _ => None,
    }
}

fn texts(shape: &Shape, out: &mut Vec<String>) {
    match shape {
        Shape::Text(text) => out.push(text.galley.job.text.clone()),
        Shape::Vec(shapes) => for shape in shapes { texts(shape, out); },
        _ => {}
    }
}

fn click(app: &mut MatrixApp, ctx: &egui::Context, point: Pos2) {
    for pressed in [true, false] {
        frame(app, ctx, vec![Event::PointerMoved(point), Event::PointerButton {
            pos: point, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
        }]);
    }
}

fn wait_metal(app: &mut MatrixApp, ctx: &egui::Context) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while app.controller.metal_worker_pending() {
        frame(app, ctx, vec![]);
        assert!(std::time::Instant::now() < deadline, "metal worker timeout");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Click the section header `label` (the panel must show it).
fn scroll_down(app: &mut MatrixApp, ctx: &egui::Context, inside: &str, by: f32) {
    let out = frame(app, ctx, vec![]);
    let over = out.shapes.iter().find_map(|item| find_text(&item.shape, inside)).expect("panel text");
    frame(app, ctx, vec![Event::PointerMoved(over), Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point, delta: Vec2::new(0., -by), modifiers: Modifiers::NONE, phase: egui::TouchPhase::Move,
    }]);
    for _ in 0..3 { frame(app, ctx, vec![]); }
}

fn open_section(app: &mut MatrixApp, ctx: &egui::Context, _inside: &str, label: &str) {
    for _ in 0..4 { frame(app, ctx, vec![]); }
    let out = frame(app, ctx, vec![]);
    let header = out.shapes.iter().find_map(|item| find_text(&item.shape, label))
        .unwrap_or_else(|| { let mut found = Vec::new(); for item in &out.shapes { texts(&item.shape, &mut found); } panic!("{label}: {found:?}") });
    click(app, ctx, header);
    frame(app, ctx, vec![]);
}

#[test]
fn builder_opens_without_selection_and_calculates_after_selecting_a_solid() {
    let mut app = MatrixApp::new(Document::with_template_tolerance("metal panel")).unwrap();
    app.controller.submit("Box 10 20 30").unwrap();
    let id = *app.controller.document().entities.keys().next().unwrap();
    app.controller.clear_selection();
    app.controller.dispatch("OM9-TOOLS-006", InvocationOrigin::Menu).unwrap();
    assert!(app.controller.metal_panel_open());
    assert!(app.controller.metal_report().is_none());
    app.controller.select_objects(&[id]).unwrap();
    let before = app.controller.document().clone();
    let undo = app.controller.coordinator().undo_len();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, vec![]);
    let out = frame(&mut app, &ctx, vec![]);
    let point = out.shapes.iter().find_map(|item| find_text(&item.shape, "Calculate"))
        .unwrap_or_else(|| { let mut found = Vec::new(); for item in &out.shapes { texts(&item.shape, &mut found); } panic!("Calculate button visible in builder: {found:?}") });
    click(&mut app, &ctx, point);
    assert!(app.controller.metal_worker_pending());
    wait_metal(&mut app, &ctx);
    let report = app.controller.metal_catalog_report().expect("catalog report");
    let gold = report.estimates.iter().find(|(_, result)| result.entries[0].material_id == "gold_18k_yellow").unwrap();
    assert!((gold.1.total_volume_mm3 - 6000.).abs() < 1e-6);
    assert!((gold.1.total_grams - 92.46).abs() < 1e-6);
    let previous = report.clone();
    // The filters sit under "Weighing settings", closed once there is a result.
    HEIGHT.with(|h| h.set(2400.));
    open_section(&mut app, &ctx, "ALL METALS COMPARED", "Weighing settings");
    let out = frame(&mut app, &ctx, vec![]);
    let reference = out.shapes.iter().find_map(|item| find_text(&item.shape, "OM9 reference")).unwrap();
    click(&mut app, &ctx, reference);
    app.controller.submit("Calculate").unwrap();
    wait_metal(&mut app, &ctx);
    assert_eq!(app.controller.metal_catalog_report(), Some(&previous));
    for _ in 0..3 { frame(&mut app, &ctx, vec![]); }
    let out = frame(&mut app, &ctx, vec![]);
    let reference = out.shapes.iter().find_map(|item| find_text(&item.shape, "OM9 reference")).unwrap_or(reference);
    click(&mut app, &ctx, reference);
    // The panel grows to fit the new table: let its size settle before reading positions.
    for _ in 0..3 { frame(&mut app, &ctx, vec![]); }
    scroll_down(&mut app, &ctx, "Weighing settings", 1500.);
    let out = frame(&mut app, &ctx, vec![]);
    let dropdown = out.shapes.iter().find_map(|item| find_text(&item.shape, "All visible materials"))
        .unwrap_or_else(|| { let mut found = Vec::new(); for item in &out.shapes { texts(&item.shape, &mut found); } panic!("dropdown: {found:?}") });
    click(&mut app, &ctx, dropdown);
    // Let the dropdown finish opening (it grows over a few frames).
    for _ in 0..10 { frame(&mut app, &ctx, vec![]); std::thread::sleep(std::time::Duration::from_millis(20)); }
    let out = frame(&mut app, &ctx, vec![]);
    // The open dropdown paints last; the metal table also lists the row.
    let platinum = out.shapes.iter().filter_map(|item| find_text(&item.shape, "Platinum (PLAT)")).last().expect("material dropdown");
    click(&mut app, &ctx, platinum);
    assert_eq!(app.controller.metal_panel_material(), Some("platinum_950"));
    app.controller.submit("Calculate").unwrap();
    wait_metal(&mut app, &ctx);
    assert!((app.controller.metal_report().unwrap().grams - 120.6).abs() < 1e-6);
    app.controller.submit("MetalWeights all").unwrap();
    assert!(app.controller.metal_worker_pending());
    wait_metal(&mut app, &ctx);
    assert_eq!(app.controller.metal_catalog_report().unwrap().estimates.len(), app.controller.metal_registry().len());
    app.controller.submit("MetalWeights material=platinum_950").unwrap();
    assert!(app.controller.metal_worker_pending());
    wait_metal(&mut app, &ctx);
    assert!((app.controller.metal_report().unwrap().grams - 120.6).abs() < 1e-6);
    assert_eq!(app.controller.document(), &before);
    assert_eq!(app.controller.coordinator().undo_len(), undo);
}

#[cfg(feature = "test-fixtures")]
#[test]
fn object_material_panel_binds_density_and_calculates_selected_instance() {
    use om9_core::{exchange::RenderMaterial, geometry::Geometry, identity::MaterialId, model::{Definition, Entity}};
    let render = MaterialId::new();
    let mut document = Document::with_template_tolerance("metal object panel");
    document.exchange.materials.insert(render, RenderMaterial { id: render, name: "My render".into(), diffuse: [128; 4] });
    let seed = document.clone();
    let dir = std::env::temp_dir().join(format!("om9-metal-ui-binding-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("catalog.json");
    let mut app = MatrixApp::new(document).unwrap();
    app.load_user_metal_catalog(&path).unwrap();
    app.controller.submit("Box 10 5 2").unwrap();
    let source = app.controller.document().entities.values().next().unwrap().geometry.clone();
    let mut leaf = Entity::new("solid", source, None);
    leaf.attributes.material_source = 1;
    leaf.attributes.material = Some(render);
    let definition = Definition::new("definition", vec![leaf]);
    let root = Entity::new("instance", Geometry::Instance(definition.id), None);
    let id = root.id;
    app.controller.test_insert_metal_definitions(vec![definition], vec![root]).unwrap();
    app.controller.select_objects(&[id]).unwrap();
    app.controller.dispatch("OM9-TOOLS-006", InvocationOrigin::Menu).unwrap();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, vec![]);
    let out = frame(&mut app, &ctx, vec![]);
    let checkbox = out.shapes.iter().find_map(|item| find_text(&item.shape, "Use Object Materials")).unwrap();
    click(&mut app, &ctx, checkbox);
    assert!(app.controller.metal_panel_object_materials());
    let out = frame(&mut app, &ctx, vec![]);
    let dropdown = out.shapes.iter().find_map(|item| find_text(&item.shape, "Unassigned")).unwrap();
    click(&mut app, &ctx, dropdown);
    let out = frame(&mut app, &ctx, vec![]);
    let platinum = out.shapes.iter().find_map(|item| find_text(&item.shape, "Platinum (PLAT)")).unwrap();
    click(&mut app, &ctx, platinum);
    assert_eq!(app.controller.bound_metal_material(render), Some("platinum_950"));
    app.controller.submit("Calculate").unwrap();
    wait_metal(&mut app, &ctx);
    let report = app.controller.metal_report().unwrap();
    assert!((report.volume_mm3 - 100.).abs() < 1e-6);
    assert!((report.grams - 2.01).abs() < 1e-6);
    let mut reopened = MatrixApp::new(seed).unwrap();
    reopened.load_user_metal_catalog(&path).unwrap();
    assert_eq!(reopened.controller.bound_metal_material(render), Some("platinum_950"));
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn builder_creates_a_persistent_user_material() {
    let dir = std::env::temp_dir().join(format!("om9-metal-ui-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("metal-catalog.json");
    let mut app = MatrixApp::new(Document::new("user material")).unwrap();
    app.load_user_metal_catalog(&path).unwrap();
    app.controller.dispatch("OM9-TOOLS-006", InvocationOrigin::Menu).unwrap();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, vec![]);
    let out = frame(&mut app, &ctx, vec![]);
    let header = out.shapes.iter().find_map(|item| find_text(&item.shape, "Add user material")).unwrap();
    click(&mut app, &ctx, header);
    frame(&mut app, &ctx, vec![Event::PointerMoved(Pos2::new(100., 600.)), Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point, delta: Vec2::new(0., -1000.),
        modifiers: Modifiers::NONE, phase: egui::TouchPhase::Move,
    }]);
    frame(&mut app, &ctx, vec![]);
    for (key, value) in [("id", "my_alloy"), ("name", "My alloy"), ("density", "12.5"), ("provenance", "supplier data")] {
        let rect: Rect = ctx.memory(|memory| memory.data.get_temp(egui::Id::new(("metal-user-field", key)))).unwrap();
        click(&mut app, &ctx, rect.center());
        frame(&mut app, &ctx, vec![Event::Text(value.into())]);
    }
    let out = frame(&mut app, &ctx, vec![]);
    let save = out.shapes.iter().find_map(|item| find_text(&item.shape, "Save material")).unwrap();
    click(&mut app, &ctx, save);
    assert_eq!(app.controller.metal_registry().get("my_alloy").unwrap().density_g_cm3, 12.5);
    frame(&mut app, &ctx, vec![]);
    let edit: Rect = ctx.memory(|m| m.data.get_temp(egui::Id::new(("metal-user-edit", "my_alloy")))).unwrap();
    click(&mut app, &ctx, edit.center());
    frame(&mut app, &ctx, vec![Event::PointerMoved(Pos2::new(100., 600.)), Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point, delta: Vec2::new(0., -1000.),
        modifiers: Modifiers::NONE, phase: egui::TouchPhase::Move,
    }]);
    frame(&mut app, &ctx, vec![]);
    let field: Rect = ctx.memory(|m| m.data.get_temp(egui::Id::new(("metal-user-field", "density")))).unwrap();
    click(&mut app, &ctx, field.center());
    let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
    frame(&mut app, &ctx, vec![Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: ctrl }]);
    frame(&mut app, &ctx, vec![Event::Text("13.5".into())]);
    let out = frame(&mut app, &ctx, vec![]);
    let save = out.shapes.iter().find_map(|item| find_text(&item.shape, "Save changes")).unwrap();
    click(&mut app, &ctx, save);
    assert_eq!(app.controller.metal_registry().get("my_alloy").unwrap().density_g_cm3, 13.5);
    let mut reopened = MatrixApp::new(Document::new("reopened")).unwrap();
    reopened.load_user_metal_catalog(&path).unwrap();
    assert_eq!(reopened.controller.metal_registry().get("my_alloy").unwrap().density_g_cm3, 13.5);
    let delete: Rect = ctx.memory(|m| m.data.get_temp(egui::Id::new(("metal-user-delete", "my_alloy")))).unwrap();
    click(&mut app, &ctx, delete.center());
    assert!(app.controller.metal_registry().get("my_alloy").is_err());
    reopened.load_user_metal_catalog(&path).unwrap();
    assert!(reopened.controller.metal_registry().get("my_alloy").is_err());
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn metal_panel_renders_catalog_table_with_grams_dwt_and_chi() {
    let mut app = MatrixApp::new(Document::with_template_tolerance("metal table ui")).unwrap();
    app.controller.submit("Box 10 20 30").unwrap();
    let box_id = *app.controller.document().entities.keys().next().unwrap();
    app.controller.select_objects(&[box_id]).unwrap();
    app.controller.dispatch("OM9-TOOLS-006", InvocationOrigin::Menu).unwrap();

    let ctx = egui::Context::default();
    frame(&mut app, &ctx, vec![]);
    let out = frame(&mut app, &ctx, vec![]);
    let calc = out.shapes.iter().find_map(|item| find_text(&item.shape, "Calculate")).unwrap();
    click(&mut app, &ctx, calc);
    wait_metal(&mut app, &ctx);

    let out = frame(&mut app, &ctx, vec![]);
    let mut visible_texts = Vec::new();
    for item in &out.shapes {
        texts(&item.shape, &mut visible_texts);
    }
    assert!(visible_texts.iter().any(|t| t.contains("6000")), "expected volume in panel: {visible_texts:?}");
    assert!(visible_texts.iter().any(|t| t.contains("92.460 g")), "expected 18k gold grams in table: {visible_texts:?}");
    assert!(visible_texts.iter().any(|t| t.contains("24.656")), "expected chi in table: {visible_texts:?}");
}

#[cfg(feature = "test-fixtures")]
#[test]
fn metal_panel_renders_catalog_and_single_results_table_and_metal_only_filter() {
    use om9_core::{geometry::Curve, model::{Entity, Extension, GEM_EXTENSION_SLOT}};
    let mut app = MatrixApp::new(Document::with_template_tolerance("metal table ui")).unwrap();
    app.controller.submit("Box 10 20 30").unwrap();
    let box_id = *app.controller.document().entities.keys().next().unwrap();
    let mut gem = Entity::new("stone", om9_core::geometry::Geometry::Point([0., 0., 5.]), None);
    gem.extensions.insert(GEM_EXTENSION_SLOT.into(), Extension::new(1, r#"{"shape":"round","size_mm":5.0}"#).unwrap());
    let gem_id = gem.id;
    let curve = Entity::new("curve", om9_core::geometry::Geometry::Curve(Curve::Line { start: [0.; 3], end: [5., 0., 0.], domain: [0., 5.] }), None);
    let curve_id = curve.id;
    app.controller.test_insert_metal_definitions(vec![], vec![gem, curve]).unwrap();
    app.controller.select_objects(&[box_id, gem_id, curve_id]).unwrap();
    app.controller.dispatch("OM9-TOOLS-006", InvocationOrigin::Menu).unwrap();

    let ctx = egui::Context::default();
    frame(&mut app, &ctx, vec![]);
    let out = frame(&mut app, &ctx, vec![]);
    let metal_only = out.shapes.iter().find_map(|item| find_text(&item.shape, "Metal Only")).expect("Metal Only button");
    click(&mut app, &ctx, metal_only);
    assert_eq!(app.controller.selected_ordered(), vec![box_id]);

    let out = frame(&mut app, &ctx, vec![]);
    let calc = out.shapes.iter().find_map(|item| find_text(&item.shape, "Calculate")).unwrap();
    click(&mut app, &ctx, calc);
    wait_metal(&mut app, &ctx);

    let out = frame(&mut app, &ctx, vec![]);
    let mut visible_texts = Vec::new();
    for item in &out.shapes {
        texts(&item.shape, &mut visible_texts);
    }
    assert!(visible_texts.iter().any(|t| t.contains("6000")), "expected volume in panel: {visible_texts:?}");
    assert!(visible_texts.iter().any(|t| t.contains("92.460 g")), "expected 18k gold grams in table: {visible_texts:?}");
    assert!(visible_texts.iter().any(|t| t.contains("24.656")), "expected chi in table: {visible_texts:?}");
}

#[test]
fn panel_shows_the_welded_body_parts_price_and_order_total() {
    HEIGHT.with(|h| h.set(2400.));
    let mut app = MatrixApp::new(Document::with_template_tolerance("metal weld ui")).unwrap();
    app.controller.submit("Box 10 10 10").unwrap();
    app.controller.submit("Box 10 10 20").unwrap();
    let ids: Vec<_> = app.controller.document().entities.keys().copied().collect();
    app.controller.select_objects(&ids).unwrap();
    app.controller.dispatch("OM9-TOOLS-006", InvocationOrigin::Menu).unwrap();
    app.controller.metal_pricing_mut().set_typed("gold_18k_yellow", Some(9_146_000.0)).unwrap();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, vec![]);
    let out = frame(&mut app, &ctx, vec![]);
    let calc = out.shapes.iter().find_map(|item| find_text(&item.shape, "Calculate")).unwrap();
    click(&mut app, &ctx, calc);
    wait_metal(&mut app, &ctx);
    let weld = app.controller.metal_weld_report().expect("weld report").clone();
    assert!((weld.union_mm3 - 2000.0).abs() < 1e-6, "{}", weld.union_mm3);
    assert!((weld.overlap_mm3() - 1000.0).abs() < 1e-6);
    let out = frame(&mut app, &ctx, vec![]);
    let mut seen = Vec::new();
    for item in &out.shapes { texts(&item.shape, &mut seen); }
    let add = out.shapes.iter().find_map(|item| find_text(&item.shape, "+ Add to order (0)")).unwrap();
    click(&mut app, &ctx, add);
    // The item's numbers come first, big.
    for needle in ["Weight", "Amount", "30.820 g", "9.146.000 đ", "75.167.925 đ"] {
        assert!(seen.iter().any(|t| t.contains(needle)), "card misses {needle}: {seen:?}");
    }
    // PER PART sits under the table; the welded body under "Weighing settings", further down.
    for item in &frame(&mut app, &ctx, vec![]).shapes { texts(&item.shape, &mut seen); }
    open_section(&mut app, &ctx, "ALL METALS COMPARED", "Weighing settings");
    scroll_down(&mut app, &ctx, "Weighing settings", 1000.);
    for _ in 0..3 { for item in &frame(&mut app, &ctx, vec![]).shapes { texts(&item.shape, &mut seen); } }
    for needle in ["Welded body", "Overlap removed", "PER PART", "30.820 g", "9.146.000"] {
        assert!(seen.iter().any(|t| t.contains(needle)), "missing {needle}: {seen:?}");
    }
    // 30.82 g = 8.21867 chỉ × 9.146.000 đ = 75.167.925 đ.
    assert!(seen.iter().any(|t| t.contains("75.167.925")), "amount: {seen:?}");
    assert_eq!(app.controller.metal_pricing().order.len(), 1);
    let order = &app.controller.metal_pricing().order[0];
    assert!((order.metal_grams - 30.82).abs() < 1e-9);
    assert!((order.amount().unwrap() - 30.82 / 3.75 * 9_146_000.0).abs() < 1e-3);
}

#[test]
fn hovering_the_welded_body_shows_its_share_metal_and_thickness() {
    let mut app = MatrixApp::new(Document::with_template_tolerance("metal hover ui")).unwrap();
    app.controller.submit("Box 10 10 10").unwrap();
    let ids: Vec<_> = app.controller.document().entities.keys().copied().collect();
    app.controller.select_objects(&ids).unwrap();
    app.controller.dispatch("OM9-TOOLS-006", InvocationOrigin::Menu).unwrap();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, vec![]);
    let out = frame(&mut app, &ctx, vec![]);
    let calc = out.shapes.iter().find_map(|item| find_text(&item.shape, "Calculate")).unwrap();
    click(&mut app, &ctx, calc);
    wait_metal(&mut app, &ctx);
    assert!(app.controller.metal_weld_report().is_some());
    let mut found = None;
    'scan: for y in (60..880).step_by(20) {
        for x in (320..1260).step_by(20) {
            let out = frame(&mut app, &ctx, vec![Event::PointerMoved(Pos2::new(x as f32, y as f32))]);
            let mut seen = Vec::new();
            for item in &out.shapes { texts(&item.shape, &mut seen); }
            if let Some(line) = seen.iter().find(|t| t.starts_with("Wall thickness here")) {
                assert!(seen.iter().any(|t| t.contains("15.410 g") && t.contains("100.0%")), "{seen:?}");
                found = Some(line.clone());
                break 'scan;
            }
        }
    }
    let line = found.expect("hover tooltip over the measured box");
    assert!(line.contains("10.00 mm"), "{line}");
}

/// A text is on screen: drawn inside its clip rect, not scrolled or cut off to the side.
fn visible(out: &egui::FullOutput, needle: &str) -> bool {
    fn rects(shape: &Shape, needle: &str, found: &mut Vec<Rect>) {
        match shape {
            Shape::Text(text) if text.galley.job.text.contains(needle) => found.push(Rect::from_min_size(text.pos, text.galley.size())),
            Shape::Vec(shapes) => for shape in shapes { rects(shape, needle, found); },
            _ => {}
        }
    }
    out.shapes.iter().any(|item| {
        let mut found = Vec::new();
        rects(&item.shape, needle, &mut found);
        found.iter().any(|r| item.clip_rect.contains_rect(r.shrink(0.5)))
    })
}

#[test]
fn the_default_width_panel_shows_price_source_price_and_amount_without_scrolling() {
    let mut app = MatrixApp::new(Document::with_template_tolerance("metal narrow ui")).unwrap();
    app.controller.submit("Box 10 10 10").unwrap();
    let ids: Vec<_> = app.controller.document().entities.keys().copied().collect();
    app.controller.select_objects(&ids).unwrap();
    app.controller.dispatch("OM9-TOOLS-006", InvocationOrigin::Menu).unwrap();
    app.controller.metal_pricing_mut().set_typed("gold_18k_yellow", Some(9_146_000.0)).unwrap();
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, vec![]);
    let out = frame(&mut app, &ctx, vec![]);
    let calc = out.shapes.iter().find_map(|item| find_text(&item.shape, "Calculate")).unwrap();
    click(&mut app, &ctx, calc);
    wait_metal(&mut app, &ctx);
    frame(&mut app, &ctx, vec![]);
    let out = frame(&mut app, &ctx, vec![]);
    // 1000 mm³ of 18KY (15.41) = 15.41 g = 4.10933 chỉ × 9.146.000 đ = 37.583.963 đ.
    for needle in ["Price:", "SJC", "15.410 g", "9.146.000", "37.583.963"] {
        let mut seen = Vec::new();
        for item in &out.shapes { texts(&item.shape, &mut seen); }
        assert!(visible(&out, needle), "{needle} is hidden: {seen:?}");
    }
}


