// SPDX-License-Identifier: LGPL-2.1-or-later
//! Open, Import and drop of files that are not `.om9`.
#![cfg(feature = "occt-brep")]

use eframe::egui;
use om9_app::{
    file_lifecycle::{FileKind, FileOutcome, FilePhase},
    session::Controller,
    ui::MatrixApp,
};
use om9_core::{Result, geometry::Geometry, model::Document};
use std::path::{Path, PathBuf};

const SQUARE: &str = "o plate\nv 0 0 0\nv 10 0 0\nv 10 10 0\nv 0 10 0\nf 1 2 3 4\n";

struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("om9-foreign-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }
}
impl Drop for Folder {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

fn wait(controller: &mut Controller, mut outcome: Result<FileOutcome>) -> Result<FileOutcome> {
    loop {
        if controller.file_open_worker_pending() {
            if let Some(result) = controller.poll_file_open_worker() { outcome = result; }
        } else if controller.file_save_worker_pending() {
            if let Some(result) = controller.poll_file_save_worker() { outcome = result; }
        } else {
            return outcome;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}
fn open(path: &Path) -> Result<Controller> {
    let mut controller = Controller::new(Document::with_template_tolerance("test"), om9_app::document_limits())?;
    controller.begin_file_operation(FileKind::Open)?;
    let token = controller.file_operation().unwrap().token();
    let started = controller.request_file_open_worker(token, path);
    wait(&mut controller, started)?;
    Ok(controller)
}
fn save_as(controller: &mut Controller, path: &Path) -> Result<FileOutcome> {
    let token = controller.file_operation().unwrap().token();
    let started = controller.accept_file_path(token, path);
    wait(controller, started)
}

#[test]
fn save_after_opening_obj_asks_for_an_om9_name_and_keeps_the_source() {
    let folder = Folder::new();
    let source = folder.file("Nhẫn.OBJ", SQUARE);
    let mut controller = open(&source).unwrap();
    assert_eq!(controller.document().entities.len(), 1);
    assert!(controller.active_file_path().is_none(), "the source must never be a save target");
    assert!(!controller.is_dirty().unwrap());
    assert_eq!(controller.suggested_save_path(), Some(folder.0.join("Nhẫn.om9")));

    assert_eq!(controller.begin_file_operation(FileKind::Save).unwrap(), FileOutcome::Pending);
    assert_eq!(controller.file_operation().unwrap().phase(), FilePhase::SavePath);
    assert!(save_as(&mut controller, &source).is_err(), "Save must refuse the OBJ name");
    let target = folder.0.join("Nhẫn.om9");
    assert_eq!(save_as(&mut controller, &target).unwrap(), FileOutcome::Saved);
    assert_eq!(std::fs::read_to_string(&source).unwrap(), SQUARE);
    assert!(controller.foreign_open().is_none());
    assert_eq!(open(&target).unwrap().document().entities.len(), 1);
}

#[test]
fn import_is_one_undo_step_on_the_current_layer() {
    let folder = Folder::new();
    let source = folder.file("a.stl", "solid a\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid a\n");
    let mut controller = Controller::new(Document::with_template_tolerance("test"), om9_app::document_limits()).unwrap();
    let layers = controller.document().layers.len();
    controller.import_foreign_file(&source).unwrap();
    let document = controller.document();
    assert_eq!(document.layers.len(), layers);
    let entity = document.entities.values().next().unwrap();
    assert!(matches!(entity.geometry, Geometry::Mesh(_)));
    assert_eq!(entity.attributes.layer, document.current_layer);
    controller.undo().unwrap();
    assert!(controller.document().entities.is_empty());
}

#[test]
fn damaged_and_empty_files_leave_the_document_alone() {
    let folder = Folder::new();
    for (name, text) in [("bad.3dm", "not a rhino file"), ("bad.stl", "solid"), ("empty.obj", "")] {
        let path = folder.file(name, text);
        let mut controller = Controller::new(Document::with_template_tolerance("test"), om9_app::document_limits()).unwrap();
        assert!(controller.import_foreign_file(&path).is_err(), "{name}");
        assert!(controller.document().entities.is_empty());
        assert!(!controller.foreign_import_pending());
    }
}

/// The strict archive reader refuses this Rhino 4 file with "source table
/// dimension_styles: source skipped/converted table records". Its geometry is
/// fine, so Open, Import and a paste from Rhino all have to bring it in.
#[test]
#[ignore = "requires OM9_EXCHANGE_NATIVE, the worker processes and OM9_OPENNURBS_INCLUDE with its example files"]
fn converted_dimension_styles_do_not_block_the_geometry() {
    let source = PathBuf::from(std::env::var_os("OM9_OPENNURBS_INCLUDE").expect("OM9_OPENNURBS_INCLUDE"))
        .join("example_files/V4/v4_example_file.3dm");
    let opened = open(&source).unwrap();
    assert_eq!(opened.document().entities.len(), 19);
    let summary = opened.foreign_open().unwrap().1.summary(false);
    assert!(summary.contains("skipped 6 texts and dimensions") && summary.contains("skipped 2 lights"), "{summary}");

    let new = || Controller::new(Document::with_template_tolerance("test"), om9_app::document_limits()).unwrap();
    let mut controller = new();
    controller.import_foreign_file(&source).unwrap();
    assert_eq!(controller.document().entities.len(), 19);

    let mut controller = new();
    let notices = controller.paste_3dm(&std::fs::read(&source).unwrap(), None).unwrap();
    assert_eq!(controller.document().entities.len(), 19);
    assert!(notices.iter().any(|notice| notice.contains('6') && notice.contains('2')), "{notices:?}");
    controller.undo().unwrap();
    assert!(controller.document().entities.is_empty());
}

#[derive(Debug)]
struct Dropped(PathBuf);
impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path { &self.0 }
    fn bytes(&self) -> std::result::Result<Vec<u8>, String> { std::fs::read(&self.0).map_err(|error| error.to_string()) }
}
fn frame(app: &mut MatrixApp, context: &egui::Context, events: Vec<egui::Event>, dropped: &[&Path]) -> egui::FullOutput {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 900.))),
        events,
        dropped_files: dropped.iter().map(|path| std::sync::Arc::new(Dropped(path.to_path_buf())) as _).collect(),
        ..Default::default()
    };
    let mut output = context.run_ui(input, |ui| app.show(ui));
    output.textures_delta.clear();
    output
}
fn settle(app: &mut MatrixApp, context: &egui::Context) {
    for _ in 0..2000 {
        frame(app, context, vec![], &[]);
        if !app.controller.file_open_worker_pending() && !app.controller.foreign_import_pending() && app.controller.file_operation().is_none() { break; }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    for _ in 0..3 { frame(app, context, vec![], &[]); }
}
fn text_at(output: &egui::FullOutput, wanted: &str) -> Option<egui::Pos2> {
    fn find(shape: &egui::Shape, wanted: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == wanted => Some(text.pos + text.galley.size() / 2.),
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, wanted)),
            _ => None,
        }
    }
    output.shapes.iter().find_map(|shape| find(&shape.shape, wanted))
}

#[test]
fn a_dropped_file_opens_in_an_empty_document_and_is_offered_for_import_otherwise() {
    let folder = Folder::new();
    let first = folder.file("first.obj", SQUARE);
    let second = folder.file("second.obj", SQUARE);
    let picture = folder.file("photo.png", "");
    let mut app = MatrixApp::new(Document::with_template_tolerance("drop")).unwrap();
    let context = egui::Context::default();
    for _ in 0..3 { frame(&mut app, &context, vec![], &[]); }

    frame(&mut app, &context, vec![], &[&picture]);
    settle(&mut app, &context);
    assert!(app.controller.document().entities.is_empty());

    frame(&mut app, &context, vec![], &[&first]);
    settle(&mut app, &context);
    assert_eq!(app.controller.document().entities.len(), 1);
    assert_eq!(app.controller.suggested_save_path(), Some(folder.0.join("first.om9")));

    frame(&mut app, &context, vec![], &[&second]);
    frame(&mut app, &context, vec![], &[]);
    let output = frame(&mut app, &context, vec![], &[]);
    let at = text_at(&output, "Import into this document").expect("Import button");
    for pressed in [true, false] {
        frame(&mut app, &context, vec![egui::Event::PointerMoved(at), egui::Event::PointerButton {
            pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }], &[]);
    }
    settle(&mut app, &context);
    assert_eq!(app.controller.document().entities.len(), 2);
}
