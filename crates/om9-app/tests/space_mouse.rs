// SPDX-License-Identifier: LGPL-2.1-or-later
//! 3D mouse reports through the real window frame path.
use eframe::egui::{self, Event, Pos2, Rect, Vec2};
use om9_app::ui::MatrixApp;
use om9_core::{
    geometry::{Geometry, Mesh},
    model::{Document, Entity},
};
use om9_scene::{
    camera::{Camera, Viewport},
    workspace::ViewId,
};
use std::time::Instant;

struct Window {
    app: MatrixApp,
    context: egui::Context,
    time: f64,
}

impl Window {
    fn new() -> Self {
        Self::with(Document::new("3D mouse"))
    }
    fn with(document: Document) -> Self {
        let app = MatrixApp::new(document).unwrap();
        let mut window = Self { app, context: egui::Context::default(), time: 0. };
        window.frame(vec![]);
        window
    }
    fn frame(&mut self, events: Vec<Event>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280., 800.))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let app = &mut self.app;
        let mut output = self.context.run_ui(input, |ui| app.show(ui));
        output.textures_delta.clear();
        self.time += 0.04;
    }
    /// Holds the cap for `frames` rendered frames; the headless clock runs with `time`.
    fn hold(&mut self, id: u8, axes: [i16; 3], frames: usize) {
        for _ in 0..frames {
            let data: Vec<u8> =
                std::iter::once(id).chain(axes.iter().flat_map(|a| a.to_le_bytes())).collect();
            self.app.space_mouse.report(0xc635, &data, Instant::now());
            std::thread::sleep(std::time::Duration::from_millis(20));
            self.time += 0.02;
            self.frame(vec![]);
        }
        self.app.space_mouse.rest();
    }
    fn camera(&self, id: ViewId) -> Camera {
        self.app.controller.workspace.views[&id].camera.clone()
    }
}

fn on_large_stack(test: fn()) {
    std::thread::Builder::new().stack_size(64 << 20).spawn(test).unwrap().join().unwrap();
}

#[test]
fn the_cap_moves_only_the_active_view() {
    on_large_stack(|| {
        let mut window = Window::new();
        window.app.controller.workspace.active = ViewId::Perspective;
        let before = ViewId::ALL.map(|id| window.camera(id));
        window.hold(2, [0, 0, 350], 5);
        for (id, old) in ViewId::ALL.into_iter().zip(&before) {
            let new = window.camera(id);
            if id == ViewId::Perspective {
                assert!(new.eye != old.eye && new.target == old.target, "orbit about the target");
            } else {
                assert_eq!(new, *old, "{}", id.title());
            }
        }
    });
}

#[test]
fn a_parallel_view_pans_and_zooms_but_never_turns() {
    on_large_stack(|| {
        let mut window = Window::new();
        window.app.controller.workspace.active = ViewId::LookingDown;
        let before = window.camera(ViewId::LookingDown);
        window.hold(2, [350, 350, 350], 4);
        assert_eq!(window.camera(ViewId::LookingDown), before);
        window.hold(1, [350, 0, 0], 4);
        let after = window.camera(ViewId::LookingDown);
        assert!(after.target[0] < before.target[0], "the model follows the cap to the right");
    });
}

#[test]
fn f6_from_a_device_key_opens_the_command_panel() {
    on_large_stack(|| {
        let mut window = Window::new();
        assert!(!window.app.f6_open);
        window.frame(vec![Event::Key {
            key: egui::Key::F6,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(window.app.f6_open);
    });
}

/// A bumpy square of `side * side * 2` triangles around `center`, facing up.
fn sheet(center: [f64; 3], size: f64, side: u32) -> Document {
    let mut document = Document::new("3D mouse");
    let vertices = (0..=side)
        .flat_map(|y| (0..=side).map(move |x| [x, y].map(|v| (f64::from(v) / f64::from(side) - 0.5) * size)))
        .map(|[x, y]| [center[0] + x, center[1] + y, center[2] + 0.01 * (x * 3.).sin()])
        .collect();
    let row = side + 1;
    let faces = (0..side)
        .flat_map(|y| (0..side).map(move |x| y * row + x))
        .map(|corner| vec![corner, corner + 1, corner + row + 1, corner + row])
        .collect();
    let mesh = Mesh { vertices, faces, normals: vec![], colors: vec![], corner_uvs: vec![] };
    let entity = Entity::new("Sheet", Geometry::Mesh(mesh), document.current_layer);
    document.entities.insert(entity.id, entity);
    document
}

fn screen(window: &Window, camera: &Camera, point: [f64; 3]) -> [f64; 2] {
    let rect = window.app.view_rects[&ViewId::Perspective];
    let viewport = Viewport {
        origin: [f64::from(rect.min.x), f64::from(rect.min.y)],
        size: [f64::from(rect.width()), f64::from(rect.height())],
    };
    camera.project(point, viewport).unwrap().unwrap().screen
}

#[test]
fn the_model_in_view_turns_around_its_own_middle() {
    on_large_stack(|| {
        let center = [4., 3., 2.];
        let mut window = Window::with(sheet(center, 3., 8));
        window.app.controller.workspace.active = ViewId::Perspective;
        let before = window.camera(ViewId::Perspective);
        window.hold(2, [0, 0, 200], 4);
        let after = window.camera(ViewId::Perspective);
        let (a, b) = (screen(&window, &before, center), screen(&window, &after, center));
        assert!((a[0] - b[0]).abs() < 0.5 && (a[1] - b[1]).abs() < 0.5, "{a:?} {b:?}");
        assert!(after.eye != before.eye && after.target != before.target);
    });
}

#[test]
fn a_close_up_turns_around_the_surface_in_the_middle() {
    on_large_stack(|| {
        // The sheet is far larger than the frame, so its own middle is no use as a center.
        let mut window = Window::with(sheet([60., 60., 10.], 400., 60));
        window.app.controller.workspace.active = ViewId::Perspective;
        let before = window.camera(ViewId::Perspective);
        let rect = window.app.view_rects[&ViewId::Perspective];
        let viewport = Viewport {
            origin: [f64::from(rect.min.x), f64::from(rect.min.y)],
            size: [f64::from(rect.width()), f64::from(rect.height())],
        };
        let scene = window.app.controller.scene().unwrap();
        let center = om9_app::space_mouse::orbit_center(scene, &before, viewport).unwrap();
        assert!((center[2] - 10.).abs() < 0.5, "{center:?}");
        window.hold(1, [0, 100, 0], 3);
        let after = window.camera(ViewId::Perspective);
        assert!((0..3).all(|a| after.eye[a].is_finite()) && after.far_mm >= before.far_mm);
    });
}

#[test]
fn the_right_key_fits_the_model() {
    on_large_stack(|| {
        let center = [40., 30., 20.];
        let mut window = Window::with(sheet(center, 3., 8));
        window.app.controller.workspace.active = ViewId::Perspective;
        window.app.space_mouse.report(0xc635, &[3, 0b10, 0], Instant::now());
        window.frame(vec![]);
        let target = window.camera(ViewId::Perspective).target;
        assert!((0..3).all(|a| (target[a] - center[a]).abs() < 0.1), "{target:?}");
    });
}
