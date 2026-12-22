// SPDX-License-Identifier: LGPL-2.1-or-later
//! Auto save: the copy is written while work goes on, disappears once it is
//! not needed, and opens as an unsaved drawing after a crash.
#![cfg(feature = "test-fixtures")]
use eframe::egui;
use om9_app::{file_lifecycle::{FileKind, FileOutcome}, startup::AppConfig, ui::MatrixApp};
use std::{path::{Path, PathBuf}, time::{Duration, Instant}};

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("om9-autosave-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn start(&self) -> (MatrixApp, egui::Context) {
        let config = AppConfig { layout_path: Some(self.0.join("layout.json")), ..Default::default() };
        let mut app = MatrixApp::start(&config).unwrap();
        app.test_autosave_interval(Duration::ZERO);
        (app, egui::Context::default())
    }
    fn session_folders(&self) -> usize { std::fs::read_dir(self.0.join("autosave")).map_or(0, |entries| entries.count()) }
}
impl Drop for Folder { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

fn frame(app: &mut MatrixApp, ctx: &egui::Context) -> Duration {
    let started = Instant::now();
    let mut output = ctx.run_ui(egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1280., 900.))),
        focused: true, ..Default::default()
    }, |ui| app.show(ui));
    output.textures_delta.clear();
    started.elapsed()
}
fn until(app: &mut MatrixApp, ctx: &egui::Context, what: &str, done: impl Fn(&MatrixApp) -> bool) -> Duration {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut longest = Duration::ZERO;
    loop {
        longest = longest.max(frame(app, ctx));
        if done(app) { return longest; }
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn run(app: &mut MatrixApp, lines: &[&str]) { for line in lines { app.controller.submit(line).unwrap_or_else(|error| panic!("{line}: {error}")); } }
fn save_as(app: &mut MatrixApp, path: &Path) {
    app.controller.begin_file_operation(FileKind::SaveAs).unwrap();
    let token = app.controller.file_operation().unwrap().token();
    let mut outcome = app.controller.accept_file_path(token, path).unwrap();
    while outcome != FileOutcome::Saved {
        if let Some(result) = app.controller.poll_file_save_worker() { outcome = result.unwrap(); }
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn big_stack(test: fn()) { std::thread::Builder::new().stack_size(32 << 20).spawn(test).unwrap().join().unwrap(); }

#[test]
fn the_copy_follows_the_drawing_and_goes_away_with_a_save() {
    big_stack(|| {
        let folder = Folder::new("copy");
        let (mut app, ctx) = folder.start();
        frame(&mut app, &ctx);
        assert_eq!(folder.session_folders(), 0, "an unchanged drawing needs no copy");
        run(&mut app, &["Point", "1,2,3"]);
        until(&mut app, &ctx, "first copy", |app| app.test_autosave_copy().is_some());
        let copy = app.test_autosave_copy().unwrap().to_owned();
        assert!(app.controller.active_file_path().is_none() && app.controller.is_dirty().unwrap());
        assert_eq!(app.controller.coordinator().undo_len(), 1);
        let first = std::fs::read(&copy).unwrap();
        run(&mut app, &["Point", "4,5,6"]);
        until(&mut app, &ctx, "second copy", |app| std::fs::read(app.test_autosave_copy().unwrap()).unwrap() != first);
        save_as(&mut app, &folder.0.join("mine.om9"));
        frame(&mut app, &ctx);
        assert!(app.test_autosave_copy().is_none() && !copy.exists());
        drop(app);
        assert_eq!(folder.session_folders(), 0);
    });
}

fn crash_and_recover(name: &str, commands: &[&str], count: usize) {
    let folder = Folder::new(name);
    let (mut app, ctx) = folder.start();
    run(&mut app, commands);
    until(&mut app, &ctx, "commands", |app| app.controller.document().entities.len() == count && !app.controller.is_running());
    until(&mut app, &ctx, "copy", |app| app.test_autosave_copy().is_some());
    let expected = app.controller.document().entities.clone();
    // A second OM9 must not take the drawing of one that still runs.
    let (other, _) = folder.start();
    assert_eq!(other.test_recovered_count(), 0);
    drop(other);
    drop(app); // no close request: the same as a crash

    let (mut app, ctx) = folder.start();
    assert_eq!(app.test_recovered_count(), 1);
    frame(&mut app, &ctx);
    app.test_open_recovered(&ctx).unwrap();
    until(&mut app, &ctx, "recovery", |app| app.test_autosave_copy().is_some());
    let opened = &app.controller.document().entities;
    assert_eq!(opened.keys().collect::<Vec<_>>(), expected.keys().collect::<Vec<_>>());
    for (id, entity) in &expected { assert_eq!(opened[id].placement, entity.placement); }
    assert!(app.controller.active_file_path().is_none(), "Save must ask for a name");
    assert!(app.controller.is_dirty().unwrap());
    save_as(&mut app, &folder.0.join("kept.om9"));
    frame(&mut app, &ctx);
    assert!(app.test_autosave_copy().is_none());
    drop(app);
    assert_eq!(folder.session_folders(), 0);
}

#[test]
fn a_crashed_drawing_opens_again_as_unsaved() {
    big_stack(|| crash_and_recover("points", &["Point", "1,2,3", "Point", "4,5,6"], 2));
}

#[cfg(feature = "occt-brep")]
#[test]
fn a_crashed_solid_drawing_opens_again_as_unsaved() {
    big_stack(|| crash_and_recover("solid", &["Sphere", "0,0,0", "5"], 1));
}

#[test]
fn a_failed_copy_is_shown_until_one_is_written() {
    big_stack(|| {
        let folder = Folder::new("failure");
        // A file where the folder belongs: no copy can be written.
        std::fs::write(folder.0.join("autosave"), b"").unwrap();
        let (mut app, ctx) = folder.start();
        run(&mut app, &["Point", "1,2,3"]);
        until(&mut app, &ctx, "failure", |app| app.test_autosave_failure().is_some());
        frame(&mut app, &ctx);
        assert!(ctx.data(|data| data.get_temp::<egui::Rect>(egui::Id::new("autosave-warning-rect"))).is_some());
        assert!(app.transcript.history().contains(app.test_autosave_failure().unwrap()));
        std::fs::remove_file(folder.0.join("autosave")).unwrap();
        until(&mut app, &ctx, "copy", |app| app.test_autosave_copy().is_some());
        assert!(app.test_autosave_failure().is_none());
    });
}

#[test]
fn a_file_named_at_start_opens_with_the_users_settings_and_auto_save() {
    big_stack(|| {
        let folder = Folder::new("startup");
        let path = folder.0.join("drawing.om9");
        let (mut app, _) = folder.start();
        run(&mut app, &["Point", "1,2,3"]);
        save_as(&mut app, &path);
        drop(app);
        let (mut app, ctx) = folder.start();
        app.open_at_startup(path.clone());
        until(&mut app, &ctx, "open", |app| app.controller.active_file_path() == Some(path.as_path()));
        assert_eq!(app.controller.document().entities.len(), 1);
        run(&mut app, &["Point", "4,5,6"]);
        until(&mut app, &ctx, "copy", |app| app.test_autosave_copy().is_some());
    });
}

#[test]
fn typed_file_commands_are_not_completed_to_other_names() {
    big_stack(|| {
        let folder = Folder::new("typed");
        for (typed, kind) in [("save", FileKind::Save), ("saveas", FileKind::SaveAs), ("Save", FileKind::Save)] {
            let (mut app, ctx) = folder.start();
            app.test_autosave_interval(Duration::from_secs(600));
            run(&mut app, &["Point", "1,2,3"]);
            frame(&mut app, &ctx);
            ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("matrix-command-transcript")));
            frame(&mut app, &ctx);
            for event in [egui::Event::Text(typed.into()),
                egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }] {
                let mut output = ctx.run_ui(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1280., 900.))),
                    focused: true, events: vec![event], ..Default::default()
                }, |ui| app.show(ui));
                output.textures_delta.clear();
            }
            let operation = app.controller.file_operation().unwrap_or_else(|| panic!("{typed}: {}", app.transcript.history()));
            assert_eq!(operation.intent(), om9_app::file_lifecycle::FileIntent::Command(kind), "{typed}");
        }
    });
}
