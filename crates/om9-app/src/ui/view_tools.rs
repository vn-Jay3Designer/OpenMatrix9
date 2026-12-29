// SPDX-License-Identifier: LGPL-2.1-or-later
//! View menu tools that belong to the window: Zoom Window and Zoom Dynamic take the next drag,
//! Set Crosshairs follows the pointer, Zoom 1:1 knows the size of a millimetre on this screen.
//! They leave a running command alone, as in Rhino.
use super::*;
use eframe::egui::Pos2;

pub(super) const ZOOM_WINDOW: &str = "ViewZoomZoomWindow";
pub(super) const ZOOM_DYNAMIC: &str = "ViewZoomZoomDynamic";
pub(super) const ZOOM_1_1: &str = "ViewZoomZoom1To1";
pub(super) const CALIBRATE_1_1: &str = "ViewZoomZoom1To1Calibrate";
pub(super) const CROSSHAIRS: &str = "OthersSetCrosshairs";

/// The bar of the calibration window, in pixels of the screen.
const BAR: f32 = 400.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool { Window, Dynamic }

#[derive(Default)]
pub(super) struct ViewTools {
    tool: Option<Tool>,
    /// The drag of the tool: its view, where it started and where it is.
    drag: Option<(ViewId, Pos2, Pos2)>,
    crosshairs: bool,
    /// The bar's measured length being typed.
    calibrate: Option<String>,
}

impl MatrixApp {
    /// Runs a View command that needs the window. None: not one of these.
    pub(super) fn view_tool_command(&mut self, name: &str) -> Option<Result<()>> {
        Some(match name {
            ZOOM_WINDOW | ZOOM_DYNAMIC => {
                let tool = if name == ZOOM_WINDOW { Tool::Window } else { Tool::Dynamic };
                self.view_tools.tool = Some(tool);
                self.view_tools.drag = None;
                self.status.info(match tool {
                    Tool::Window => "Drag a window to zoom",
                    Tool::Dynamic => "Drag up to zoom in, down to zoom out",
                });
                Ok(())
            }
            CROSSHAIRS => {
                self.view_tools.crosshairs ^= true;
                self.status.info(if self.view_tools.crosshairs { "Crosshairs on" } else { "Crosshairs off" });
                Ok(())
            }
            CALIBRATE_1_1 => { self.view_tools.calibrate = Some(String::new()); Ok(()) }
            ZOOM_1_1 => {
                let scale = self.options.preferences.screen_pixels_per_mm;
                if scale <= 0.0 {
                    // Without the size of the screen the result would only look right.
                    self.view_tools.calibrate = Some(String::new());
                    return Some(Ok(()));
                }
                self.zoom_one_to_one(scale)
            }
            _ => return None,
        })
    }

    fn zoom_one_to_one(&mut self, pixels_per_mm: f64) -> Result<()> {
        let id = self.controller.workspace.active;
        let rect = self.view_rects.get(&id).ok_or(Error::Missing("active viewport"))?;
        let millimetres = f64::from(rect.height() * self.pixels_per_point) / pixels_per_mm;
        let span = millimetres / self.controller.document().page_unit.factor();
        let view = self.controller.workspace.views.get_mut(&id).ok_or(Error::Missing("active viewport"))?;
        let now = match view.camera.projection {
            om9_scene::camera::Projection::Orthographic { vertical_span_mm } => vertical_span_mm,
            // Full size on the plane through the target.
            om9_scene::camera::Projection::Perspective { vertical_fov_rad } => {
                let d: f64 = (0..3).map(|i| (view.camera.eye[i] - view.camera.target[i]).powi(2)).sum::<f64>().sqrt();
                2.0 * d * (vertical_fov_rad * 0.5).tan()
            }
        };
        view.camera.zoom(span / now)
    }

    /// Before egui reads the frame's input: a view tool takes the left button from everything
    /// else until its drag ends.
    pub(super) fn view_tool_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.pixels_per_point = ctx.pixels_per_point();
        let Some(tool) = self.view_tools.tool else { return };
        let mut events = Vec::with_capacity(raw.events.len());
        for event in raw.events.drain(..) {
            match event {
                egui::Event::Key { key: Key::Escape, pressed: true, .. } => {
                    self.view_tools.tool = None;
                    self.view_tools.drag = None;
                    self.status.info("");
                }
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, .. } if self.view_tools.tool.is_some() => {
                    if pressed {
                        let over = self.view_rects.iter().find(|(_, rect)| rect.contains(pos)).map(|(id, _)| *id);
                        // Outside the viewports (a menu, a panel) the click is an ordinary one.
                        let Some(view) = over else {
                            self.view_tools.tool = None;
                            events.push(event);
                            continue;
                        };
                        self.view_tools.drag = Some((view, pos, pos));
                        self.controller.workspace.active = view;
                    } else if let Some((view, from, _)) = self.view_tools.drag.take() {
                        self.view_tools.tool = None;
                        self.status.info("");
                        if tool == Tool::Window {
                            let result = self.zoom_to_window(view, Rect::from_two_pos(from, pos));
                            if result.is_err() { self.feedback(result); }
                        }
                    }
                }
                egui::Event::PointerMoved(pos) => {
                    if let Some((view, _, last)) = &mut self.view_tools.drag {
                        let moved = pos.y - last.y;
                        *last = pos;
                        if tool == Tool::Dynamic && let Some(state) = self.controller.workspace.views.get_mut(view) {
                            let _ = state.camera.zoom((f64::from(moved) * 0.01).exp());
                        }
                    }
                    events.push(event);
                }
                other => events.push(other),
            }
        }
        raw.events = events;
        ctx.request_repaint();
    }

    /// The view shows what lies in `window`.
    fn zoom_to_window(&mut self, id: ViewId, window: Rect) -> Result<()> {
        if window.width() < 4.0 || window.height() < 4.0 { return Err(Error::Invalid("drag a window with a width and a height")); }
        let rect = *self.view_rects.get(&id).ok_or(Error::Missing("viewport"))?;
        let viewport = Viewport { origin: [f64::from(rect.min.x), f64::from(rect.min.y)], size: [f64::from(rect.width()), f64::from(rect.height())] };
        let view = self.controller.workspace.views.get_mut(&id).ok_or(Error::Missing("viewport"))?;
        let mut camera = view.camera.clone();
        // The middle of the window on the plane through the target becomes the target.
        let ray = camera.ray([f64::from(window.center().x), f64::from(window.center().y)], viewport)?;
        let n: [f64; 3] = std::array::from_fn(|i| camera.target[i] - camera.eye[i]);
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let t = dot(std::array::from_fn(|i| camera.target[i] - ray.origin[i]), n) / dot(ray.direction, n);
        if !t.is_finite() { return Err(Error::Invalid("zoom window")); }
        camera.center_at(std::array::from_fn(|i| ray.origin[i] + ray.direction[i] * t))?;
        camera.zoom(f64::from((window.width() / rect.width()).max(window.height() / rect.height())))?;
        view.camera = camera;
        Ok(())
    }

    /// The window being dragged, the crosshairs and the calibration window.
    pub(super) fn view_tools_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let line = Stroke::new(1.0, Color32::from_white_alpha(170));
        if self.view_tools.tool == Some(Tool::Window) && let Some((view, from, to)) = self.view_tools.drag
            && let Some(rect) = self.view_rects.get(&view)
        {
            ui.painter().with_clip_rect(*rect).rect_stroke(Rect::from_two_pos(from, to), 0.0, Stroke::new(1.0, Color32::WHITE), egui::StrokeKind::Inside);
        }
        if self.view_tools.crosshairs && let Some(at) = ctx.pointer_hover_pos()
            && let Some(rect) = self.view_rects.values().find(|rect| rect.contains(at))
        {
            let painter = ui.painter().with_clip_rect(*rect);
            painter.hline(rect.x_range(), at.y, line);
            painter.vline(at.x, rect.y_range(), line);
        }
        let Some(mut text) = self.view_tools.calibrate.take() else { return };
        let vietnamese = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
        let say = |en: &'static str, vi: &'static str| if vietnamese { vi } else { en };
        let (mut open, mut ok) = (true, false);
        egui::Window::new(say("Zoom 1:1 Calibration", "Hiệu chỉnh Zoom 1:1")).id("zoom-1-1".into()).collapsible(false).resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).open(&mut open).show(&ctx, |ui| {
                ui.label(say("Measure this bar on the screen with calipers", "Đo thanh này trên màn hình bằng thước kẹp"));
                let (bar, _) = ui.allocate_exact_size(Vec2::new(BAR / ctx.pixels_per_point(), 18.0), Sense::hover());
                ui.painter().rect_filled(bar, 0.0, Color32::from_rgb(230, 180, 60));
                ui.horizontal(|ui| {
                    ui.label(say("Length of the bar (mm)", "Chiều dài thanh (mm)"));
                    let field = ui.add(egui::TextEdit::singleline(&mut text).desired_width(70.0));
                    if text.is_empty() { field.request_focus(); }
                    ok = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ok |= ui.button("OK").clicked();
                });
            });
        if !open || ctx.input(|i| i.key_pressed(Key::Escape)) { return; }
        if !ok { self.view_tools.calibrate = Some(text); return; }
        match text.trim().replace(',', ".").parse::<f64>() {
            // From a phone to a wall: 1 to 50 pixels per millimetre.
            Ok(mm) if (f64::from(BAR) / 50.0..=f64::from(BAR)).contains(&mm) => {
                let scale = f64::from(BAR) / mm;
                let result = self.keep_screen_scale(scale).and_then(|()| self.zoom_one_to_one(scale));
                self.feedback(result);
            }
            _ => {
                self.status.warning(say("Type the length of the bar in millimetres", "Nhập chiều dài thanh bằng milimét"));
                self.view_tools.calibrate = Some(text);
            }
        }
    }
}
