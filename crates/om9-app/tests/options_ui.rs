// SPDX-License-Identifier: LGPL-2.1-or-later
use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, Rect, Shape, Vec2};
use om9_app::ui::MatrixApp;
use om9_core::model::Document;

fn frame(app: &mut MatrixApp, ctx: &egui::Context, events: Vec<Event>) -> egui::FullOutput {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280., 900.))),
            focused: true,
            events,
            ..Default::default()
        },
        |ui| app.show(ui),
    );
    output.textures_delta.clear();
    output
}

fn click(app: &mut MatrixApp, ctx: &egui::Context, pos: Pos2) {
    frame(app, ctx, vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        frame(
            app,
            ctx,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }],
        );
    }
}

fn text_position(app: &mut MatrixApp, ctx: &egui::Context, label: &str) -> Pos2 {
    fn find(shape: &Shape, label: &str) -> Option<Pos2> {
        match shape {
            Shape::Text(text) if text.galley.job.text == label => {
                Some(text.pos + text.galley.size() / 2.)
            }
            Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
            _ => None,
        }
    }
    for _ in 0..4 {
        let result = frame(app, ctx, vec![]);
        if let Some(pos) = result.shapes.iter().find_map(|shape| {
            find(&shape.shape, label).filter(|pos| shape.clip_rect.contains(*pos))
        }) {
            return pos;
        }
    }
    let output = frame(app, ctx, vec![]);
    let visible: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Text(text) if shape.clip_rect.contains(text.pos + text.galley.size() / 2.) => {
                Some(text.galley.job.text.as_str())
            }
            _ => None,
        })
        .collect();
    panic!("Options text not visible: {label}. Visible text: {visible:?}");
}

fn control_position(app: &mut MatrixApp, ctx: &egui::Context, id: &str) -> Pos2 {
    for _ in 0..3 {
        frame(app, ctx, vec![]);
    }
    ctx.data(|data| data.get_temp::<Rect>(egui::Id::new(id)))
        .unwrap_or_else(|| panic!("missing Options control: {id}"))
        .center()
}

fn open_options(app: &mut MatrixApp, ctx: &egui::Context) {
    frame(app, ctx, vec![]);
    let command = app.command_input_rect().unwrap().center();
    click(app, ctx, command);
    frame(app, ctx, vec![Event::Text("Options".into())]);
    press_key(app, ctx, Key::Enter);
    text_position(app, ctx, "Single-click maximize");
}

fn press_key(app: &mut MatrixApp, ctx: &egui::Context, key: Key) {
    for pressed in [true, false] {
        frame(
            app,
            ctx,
            vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
    }
}

#[test]
fn options_tree_grid_draft_cancel_and_apply() {
    let mut app = MatrixApp::new(Document::with_template_tolerance("Options test")).unwrap();
    let ctx = egui::Context::default();
    let original = app.controller.grid_snap();
    let document = app.controller.document().clone();
    for (button, expected) in [
        (None, original),
        (Some("options-cancel-rect"), original),
        (Some("undo-apply-rect"), !original),
    ] {
        open_options(&mut app, &ctx);
        let grid = control_position(&mut app, &ctx, "options-tree-grid-rect");
        click(&mut app, &ctx, grid);
        let snap = control_position(&mut app, &ctx, "options-grid-snap-rect");
        click(&mut app, &ctx, snap);
        assert_eq!(
            app.controller.grid_snap(),
            original,
            "draft applied before OK"
        );
        if let Some(button) = button {
            let close = control_position(&mut app, &ctx, button);
            click(&mut app, &ctx, close);
        } else {
            press_key(&mut app, &ctx, Key::Escape);
        }
        assert_eq!(app.controller.grid_snap(), expected);
        assert_eq!(app.controller.document(), &document);
    }
}

#[test]
fn options_single_click_maximize_changes_viewport_clicks() {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(check_single_click_maximize)
        .unwrap()
        .join()
        .unwrap();
}

fn check_single_click_maximize() {
    let directory = std::env::temp_dir().join(format!("om9-options-test-{}", std::process::id()));
    let config = om9_app::startup::AppConfig {
        layout_path: Some(directory.join("layout.json")),
        ..Default::default()
    };
    let mut app = MatrixApp::start(&config).unwrap();
    let ctx = egui::Context::default();
    open_options(&mut app, &ctx);
    let toggle = control_position(&mut app, &ctx, "options-maximize-rect");
    click(&mut app, &ctx, toggle);
    let ok = control_position(&mut app, &ctx, "undo-apply-rect");
    click(&mut app, &ctx, ok);
    let preferences_file = directory.join("options.json");
    let preferences = std::fs::read_to_string(&preferences_file)
        .unwrap_or_else(|error| panic!("Options did not write changed preferences: {error}"));
    assert!(
        preferences.contains("\"single_click_maximize\":true"),
        "{preferences}"
    );
    let title = text_position(&mut app, &ctx, "Perspective");
    assert!(app.controller.workspace.maximized.is_none());
    click(&mut app, &ctx, title);
    assert_eq!(
        app.controller.workspace.maximized.map(|view| view.title()),
        Some("Perspective")
    );
    std::fs::remove_file(preferences_file).unwrap();
}

/// Every page in the tree opens with working content: no placeholder rows, no old names.
/// OM9_SHOT_DIR=<dir> also writes a picture of each page.
#[test]
fn options_lists_only_working_pages() {
    fn texts(shape: &Shape, out: &mut Vec<String>) {
        match shape {
            Shape::Text(text) => out.push(text.galley.job.text.clone()),
            Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),
            _ => {}
        }
    }
    let mut app = MatrixApp::new(Document::with_template_tolerance("Options pages")).unwrap();
    let ctx = egui::Context::default();
    // The main menu has a Render tab; Options must not add another one.
    let render = |app: &mut MatrixApp| {
        frame(app, &ctx, vec![]);
        let mut shown = Vec::new();
        for shape in frame(app, &ctx, vec![]).shapes { texts(&shape.shape, &mut shown); }
        shown.iter().filter(|text| text.contains("Render")).count()
    };
    let menu_render = render(&mut app);
    open_options(&mut app, &ctx);
    let mut heights = Vec::new();
    // View is the page shown first; its name is also a menu, so it is not clicked.
    for page in [
        "View", "Document Properties", "Annotation", "Dimensions", "Default", "Grid", "Units", "OM9 Options", "Appearance",
        "Files", "General", "Gumball", "Keyboard", "Modeling Aids", "Display Modes", "Wireframe", "Shaded", "Ghosted", "OpenGL",
    ] {
        if page != "View" {
            // The side palette shows "Wireframe" too: take the row above Shaded.
            let label = if page == "Wireframe" {
                let next = text_position(&mut app, &ctx, "Shaded");
                next - (text_position(&mut app, &ctx, "Ghosted") - next)
            } else { text_position(&mut app, &ctx, page) };
            heights.push(label.y);
            click(&mut app, &ctx, label);
        }
        frame(&mut app, &ctx, vec![]);
        let mut shown = Vec::new();
        for shape in frame(&mut app, &ctx, vec![]).shapes {
            texts(&shape.shape, &mut shown);
        }
        assert!(shown.iter().filter(|text| *text == page).count() >= 2, "{page}: tree label and heading");
        for old in ["Unavailable", "Clayoo", "Web Browser", "Idle Processor", "Alerter", "Rhino"] {
            assert!(!shown.iter().any(|text| text.contains(old)), "{page} shows {old}");
        }
        assert!(render(&mut app) <= menu_render, "{page} mentions Render");
        if let Some(dir) = std::env::var_os("OM9_SHOT_DIR") {
            let out = std::path::Path::new(&dir).join(format!("options-{}.png", page.replace(' ', "-").to_lowercase()));
            om9_app::ui_replay::screenshot(&mut app, [1280., 900.], 1.5, 20, &out).unwrap();
        }
    }
    assert!(heights.windows(2).all(|pair| pair[0] < pair[1]), "tree order {heights:?}");
}

fn type_value(app: &mut MatrixApp, ctx: &egui::Context, control: &str, value: &str) {
    let position = control_position(app, ctx, control);
    click(app, ctx, position);
    frame(app, ctx, vec![Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND }]);
    frame(app, ctx, vec![Event::Text(value.into())]);
    press_key(app, ctx, Key::Tab);
}

fn open_page(app: &mut MatrixApp, ctx: &egui::Context, page: &str) {
    open_options(app, ctx);
    let label = text_position(app, ctx, page);
    click(app, ctx, label);
    frame(app, ctx, vec![]);
}

fn press(app: &mut MatrixApp, ctx: &egui::Context, control: &str) {
    let position = control_position(app, ctx, control);
    click(app, ctx, position);
}

/// Values stay for the next start, Reset gives the shipped ones back, and
/// both wait for OK.
#[test]
fn options_values_persist_and_reset_returns_the_shipped_ones() {
    std::thread::Builder::new().stack_size(16 * 1024 * 1024).spawn(|| {
        let directory = std::env::temp_dir().join(format!("om9-options-reset-{}", std::process::id()));
        let config = om9_app::startup::AppConfig { layout_path: Some(directory.join("layout.json")), ..Default::default() };
        let read = || serde_json::from_slice::<serde_json::Value>(&std::fs::read(directory.join("options.json")).unwrap()).unwrap();
        let ctx = egui::Context::default();
        let mut app = MatrixApp::start(&config).unwrap();
        open_page(&mut app, &ctx, "Shaded");
        type_value(&mut app, &ctx, "options-point-size-rect", "12");
        press(&mut app, &ctx, "undo-apply-rect");
        assert_eq!(read()["shaded_objects"]["point_px"], 12);
        assert_eq!(read()["wireframe_objects"]["point_px"], 5, "each mode has its own size");
        open_page(&mut app, &ctx, "Default");
        type_value(&mut app, &ctx, "options-text-height-rect", "4");
        press(&mut app, &ctx, "undo-apply-rect");
        assert_eq!(read()["dimension"]["height_mm"], 4.);
        drop(app);

        let ctx = egui::Context::default();
        let mut app = MatrixApp::start(&config).unwrap();
        for (page, reset, close, points, height) in [
            ("Shaded", "options-reset-rect", "options-cancel-rect", 12, 4.),
            ("Shaded", "options-reset-rect", "undo-apply-rect", 5, 4.),
            ("Files", "options-reset-all-rect", "undo-apply-rect", 5, 2.5),
        ] {
            open_page(&mut app, &ctx, page);
            press(&mut app, &ctx, reset);
            press(&mut app, &ctx, close);
            assert_eq!(read()["shaded_objects"]["point_px"], points, "{page} {reset} {close}");
            assert_eq!(read()["dimension"]["height_mm"], height, "{page} {reset} {close}");
        }
        drop(app);
        std::fs::remove_dir_all(directory).unwrap();
    }).unwrap().join().unwrap();
}

#[test]
fn a_new_text_height_changes_the_drawing_dimensions_in_one_undo_step() {
    use om9_core::annotation::Annotation;
    let mut app = MatrixApp::new(Document::with_template_tolerance("Dimension size")).unwrap();
    for x in [0, 20] {
        app.controller.dispatch(om9_app::session::annotation::FEATURES[0], om9_app::session::InvocationOrigin::Cmd).unwrap();
        for point in [format!("{x},0,0"), format!("{},4,0", x + 3), format!("{x},8,0")] { app.controller.submit(&point).unwrap(); }
    }
    let heights = |app: &MatrixApp| app.controller.document().entities.values()
        .map(|entity| Annotation::read(entity).unwrap().style.height_mm).collect::<Vec<_>>();
    assert_eq!(heights(&app), [2.5, 2.5]);
    let ctx = egui::Context::default();
    open_page(&mut app, &ctx, "Default");
    type_value(&mut app, &ctx, "options-text-height-rect", "1");
    press(&mut app, &ctx, "undo-apply-rect");
    assert_eq!(heights(&app), [1., 1.]);
    app.controller.undo().unwrap();
    assert_eq!(heights(&app), [2.5, 2.5]);
}

/// Files names the folder of the automatic copies and has a button for it.
/// OM9_SHOT_DIR=<dir> also writes a picture.
#[test]
fn the_files_page_shows_where_copies_are_kept() {
    std::thread::Builder::new().stack_size(16 * 1024 * 1024).spawn(|| {
        let directory = std::env::temp_dir().join(format!("om9-options-files-{}", std::process::id()));
        let config = om9_app::startup::AppConfig { layout_path: Some(directory.join("layout.json")), ..Default::default() };
        let mut app = MatrixApp::start(&config).unwrap();
        let ctx = egui::Context::default();
        open_page(&mut app, &ctx, "Files");
        text_position(&mut app, &ctx, &directory.join("autosave").display().to_string());
        control_position(&mut app, &ctx, "options-autosave-folder-rect");
        if let Some(dir) = std::env::var_os("OM9_SHOT_DIR") {
            om9_app::ui_replay::screenshot(&mut app, [1280., 900.], 1.5, 20, &std::path::Path::new(&dir).join("options-files-folder.png")).unwrap();
        }
        drop(app);
        let _ = std::fs::remove_dir_all(directory);
    }).unwrap().join().unwrap();
}

/// Keys and aliases made, changed and deleted by hand on their pages run their
/// command, stay for the next start and go out to a file and back.
#[test]
fn keys_and_aliases_made_in_options_run_their_commands() {
    fn chord(app: &mut MatrixApp, ctx: &egui::Context, key: Key, modifiers: Modifiers) {
        for _ in 0..2 { frame(app, ctx, vec![]); }
        for pressed in [true, false] {
            frame(app, ctx, vec![Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers }]);
        }
        for _ in 0..3 { frame(app, ctx, vec![]); }
    }
    fn button(app: &mut MatrixApp, ctx: &egui::Context, label: &str) {
        let at = text_position(app, ctx, label);
        click(app, ctx, at);
        frame(app, ctx, vec![]);
    }
    fn line(app: &mut MatrixApp, ctx: &egui::Context, text: &str) {
        for _ in 0..2 { frame(app, ctx, vec![]); }
        frame(app, ctx, vec![Event::Text(text.into())]);
        press_key(app, ctx, Key::Enter);
        for _ in 0..3 { frame(app, ctx, vec![]); }
    }
    /// The prompt of the running command, which is then cancelled.
    fn running(app: &mut MatrixApp, ctx: &egui::Context) -> String {
        let prompt = app.controller.prompt_text().to_string();
        for _ in 0..3 { press_key(app, ctx, Key::Escape); }
        prompt
    }
    const CTRL: Modifiers = Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };
    std::thread::Builder::new().stack_size(16 * 1024 * 1024).spawn(|| {
        let directory = std::env::temp_dir().join(format!("om9-options-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let config = om9_app::startup::AppConfig { layout_path: Some(directory.join("layout.json")), ..Default::default() };
        let ctx = egui::Context::default();
        let mut app = MatrixApp::start(&config).unwrap();
        frame(&mut app, &ctx, vec![]);
        let idle = running(&mut app, &ctx);
        line(&mut app, &ctx, "Circle");
        let circle = running(&mut app, &ctx);
        line(&mut app, &ctx, "Polyline");
        let chain = running(&mut app, &ctx);
        assert!(circle != idle && chain != idle && circle != chain, "{idle} / {circle} / {chain}");

        // A key with Add, a second one left in the fields when OK is pressed.
        open_page(&mut app, &ctx, "Keyboard");
        button(&mut app, &ctx, "Choose key");
        chord(&mut app, &ctx, Key::G, CTRL);
        press(&mut app, &ctx, "keyboard-macro-field");
        frame(&mut app, &ctx, vec![Event::Text("! _Circle".into())]);
        button(&mut app, &ctx, "Add");
        button(&mut app, &ctx, "Choose key");
        chord(&mut app, &ctx, Key::F9, Modifiers::NONE);
        press(&mut app, &ctx, "keyboard-macro-field");
        frame(&mut app, &ctx, vec![Event::Text("! _Polyline".into())]);
        press(&mut app, &ctx, "undo-apply-rect");
        chord(&mut app, &ctx, Key::G, CTRL);
        assert_eq!(running(&mut app, &ctx), circle);
        chord(&mut app, &ctx, Key::F9, Modifiers::NONE);
        assert_eq!(running(&mut app, &ctx), chain);

        // An alias from New, typed into its row.
        open_page(&mut app, &ctx, "Aliases");
        button(&mut app, &ctx, "New");
        frame(&mut app, &ctx, vec![Event::Text("qz".into())]);
        press_key(&mut app, &ctx, Key::Tab);
        frame(&mut app, &ctx, vec![Event::Text("! _Circle".into())]);
        press(&mut app, &ctx, "undo-apply-rect");
        line(&mut app, &ctx, "QZ");
        assert_eq!(running(&mut app, &ctx), circle);
        drop(app);

        // Both are there at the next start; then the alias is changed in place.
        let ctx = egui::Context::default();
        let mut app = MatrixApp::start(&config).unwrap();
        frame(&mut app, &ctx, vec![]);
        chord(&mut app, &ctx, Key::G, CTRL);
        assert_eq!(running(&mut app, &ctx), circle);
        line(&mut app, &ctx, "qz");
        assert_eq!(running(&mut app, &ctx), circle);
        open_page(&mut app, &ctx, "Aliases");
        let cell = text_position(&mut app, &ctx, "! _Circle");
        click(&mut app, &ctx, cell);
        frame(&mut app, &ctx, vec![Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND }]);
        frame(&mut app, &ctx, vec![Event::Text("! _Polyline".into())]);
        press(&mut app, &ctx, "undo-apply-rect");
        line(&mut app, &ctx, "qz");
        assert_eq!(running(&mut app, &ctx), chain);

        // Delete takes both away again, and Cancel keeps them.
        let files = || ["aliases.txt", "keyboard.txt"].map(|name| std::fs::read_to_string(directory.join(name)).unwrap_or_default());
        let kept = files();
        for (close, gone) in [("options-cancel-rect", false), ("undo-apply-rect", true)] {
            open_page(&mut app, &ctx, "Aliases");
            let cell = text_position(&mut app, &ctx, "qz");
            click(&mut app, &ctx, cell);
            button(&mut app, &ctx, "Delete");
            let page = text_position(&mut app, &ctx, "Keyboard");
            click(&mut app, &ctx, page);
            let cell = text_position(&mut app, &ctx, "F9");
            click(&mut app, &ctx, cell);
            button(&mut app, &ctx, "Delete");
            press(&mut app, &ctx, close);
            assert_eq!(files() == kept, !gone, "{close}: {:?}", files());
        }
        chord(&mut app, &ctx, Key::F9, Modifiers::NONE);
        assert_eq!(running(&mut app, &ctx), idle);
        line(&mut app, &ctx, "qz");
        assert_eq!(running(&mut app, &ctx), idle);
        chord(&mut app, &ctx, Key::G, CTRL);
        assert_eq!(running(&mut app, &ctx), circle, "the other key stays");
        drop(app);
        std::fs::remove_dir_all(directory).unwrap();
    }).unwrap().join().unwrap();
}
