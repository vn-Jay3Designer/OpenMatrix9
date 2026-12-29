// SPDX-License-Identifier: LGPL-2.1-or-later
//! View menu windows: Picture Frame (a picture to model over), Blueprint (a box of pictures)
//! and View Manager (saved camera positions). All three are saved with the drawing.
use super::*;
use crate::pictureframe::{PictureFrame, RasterAsset};
use om9_core::geometry::Point3;
use std::path::{Path, PathBuf};

/// The picture dialog on screen: where its answer goes.
#[derive(Clone, PartialEq, Eq)]
enum Target {
    Frame,
    Blueprint(usize),
    /// An option of the running command that takes a picture.
    Option(String),
    /// A folder of the Emboss library.
    Library(&'static str),
    /// An option of the running command that names a picture to write.
    Written(String),
}

struct FrameForm {
    path: String,
    width: f64,
    view: ViewId,
    vertical: bool,
    error: Option<String>,
}

#[derive(Default)]
struct BlueprintForm {
    /// Top, Front, Side and Back.
    paths: [String; 4],
    width: f64,
    error: Option<String>,
}

#[derive(Default)]
pub(super) struct ViewPictures {
    frame: Option<FrameForm>,
    blueprint: Option<BlueprintForm>,
    views: Option<String>,
    /// The depth picture lying over a viewport until the next click or key.
    depth: Option<(ViewId, egui::TextureHandle, u64)>,
    pick: Option<Target>,
}

const SIDES: [(&str, &str, &str); 4] = [
    ("Top", "Trên", "Looking Down"), ("Front", "Trước", "Through Finger"), ("Side", "Bên", "Side View"), ("Back", "Sau", "Back"),
];

fn read_picture(path: &str) -> Result<RasterAsset> {
    let path = Path::new(path.trim().trim_matches('"'));
    let name = path.file_stem().ok_or(Error::Missing("picture file"))?.to_string_lossy().into_owned();
    let bytes = std::fs::read(path).map_err(|error| Error::Io(error.to_string()))?;
    RasterAsset::from_encoded(name, bytes)
}

/// The axes a picture lies on when seen upright in `view`.
fn view_axes(view: &om9_scene::workspace::ViewState) -> (Point3, Point3) {
    let camera = &view.camera;
    let sub = |a: Point3, b: Point3| -> Point3 { std::array::from_fn(|i| a[i] - b[i]) };
    let cross = |a: Point3, b: Point3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let unit = |a: Point3| { let n = a.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-12); a.map(|v| v / n) };
    let forward = unit(sub(camera.target, camera.eye));
    let right = unit(cross(forward, camera.up));
    (right, cross(right, forward))
}

fn placed(asset: RasterAsset, x: Point3, y: Point3, centre: Point3, width: f64) -> Result<PictureFrame> {
    let mut plane = om9_scene::camera::CPlane::world_xy();
    plane.x = x;
    plane.y = y;
    let height = width * f64::from(asset.height_px) / f64::from(asset.width_px);
    let origin = std::array::from_fn(|i| centre[i] - x[i] * width / 2.0 - y[i] * height / 2.0);
    let mut frame = PictureFrame::import_png(asset, &plane, origin, width)?;
    frame.opacity = 0.6;
    frame.locked = true;
    Ok(frame)
}

impl MatrixApp {
    pub(super) fn open_view_picture_command(&mut self, text: &str) -> bool {
        let is = |names: &[&str]| names.iter().any(|name| text.trim().trim_start_matches(['_', '\'']).eq_ignore_ascii_case(name));
        if is(&["ViewBackgroundBitmapPictureFrame", "PictureFrame"]) {
            let active = self.controller.workspace.active;
            let view = if active == ViewId::Perspective { ViewId::LookingDown } else { active };
            self.view_pictures.frame = Some(FrameForm { path: String::new(), width: 25.0, view, vertical: false, error: None });
        } else if is(&["ClayooCreationBlueprint", "Blueprint", "ClayBluePrint"]) {
            self.view_pictures.blueprint = Some(BlueprintForm { width: 25.0, ..Default::default() });
        } else if is(&["ViewManager", "gvViewManager", "NamedView"]) {
            self.view_pictures.views = Some(String::new());
        } else if is(&["ViewShowZBuffer", "ShowZBuffer"]) {
            let view = self.controller.workspace.active;
            let (Some(ctx), Some(rect)) = (self.current_ui_context.clone(), self.view_rects.get(&view)) else { return true };
            let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
            match self.depth_picture(view, [rect.width() as usize, rect.height() as usize]) {
                Some(image) => {
                    self.view_pictures.depth = Some((view, ctx.load_texture("z-buffer", image, Default::default()), ctx.cumulative_frame_nr()));
                    self.status.info(if vi { "Ảnh độ sâu: gần thì sáng, xa thì tối. Bấm chuột hoặc phím bất kỳ để tắt." }
                        else { "Z-buffer: near is light, far is dark. Click or press a key to close." });
                }
                None => { self.status.warning(if vi { "Khung nhìn này chưa có mặt hoặc khối nào" } else { "There is no surface or solid in this viewport" }); }
            }
        } else {
            return false;
        }
        true
    }

    pub(super) fn pick_emboss_picture(&mut self, folder: &'static str) { self.view_pictures.pick = Some(Target::Library(folder)); }

    /// The options that take a picture file open the picture dialog.
    pub(super) fn picks_picture(&mut self, code: &str, option: &str) -> bool {
        let takes = matches!((code, option), ("EmbossClayEmboss" | "EmbossMatrixArt" | "TextureBuilder", "Image"));
        if takes { self.view_pictures.pick = Some(Target::Option(option.to_owned())); }
        let writes = (code, option) == ("EmbossClayEmboss", "ImageFile");
        if writes { self.view_pictures.pick = Some(Target::Written(option.to_owned())); }
        takes || writes
    }

    /// The native picture dialog, opened between frames.
    pub(super) fn service_picture_picker(&mut self, frame: &eframe::Frame) {
        let Some(target) = self.view_pictures.pick.take() else { return };
        let chosen = if matches!(target, Target::Written(_)) { crate::native_picker::pick_heightfield(frame) } else { crate::native_picker::pick_picture(frame) };
        let path: PathBuf = match chosen {
            Ok(Some(path)) => path,
            Ok(None) => return,
            Err(error) => { self.status.error(&error.to_string()); return; }
        };
        let text = path.to_string_lossy().into_owned();
        match target {
            Target::Frame => if let Some(form) = &mut self.view_pictures.frame { form.path = text; },
            Target::Library(folder) => self.add_emboss_picture(folder, &path),
            Target::Option(name) | Target::Written(name) => {
                let result = self.controller.set_addon_dialog_value(&name, &text);
                self.feedback(result);
            }
            Target::Blueprint(side) => if let Some(form) = &mut self.view_pictures.blueprint { form.paths[side] = text; },
        }
    }

    pub(super) fn view_pictures_ui(&mut self, ctx: &egui::Context) {
        let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
        self.picture_frame_ui(ctx, vi);
        self.blueprint_ui(ctx, vi);
        self.view_manager_ui(ctx, vi);
        self.depth_ui(ctx);
    }

    /// The distance of every pixel of a viewport, nearest light and farthest dark.
    fn depth_picture(&self, view: ViewId, size: [usize; 2]) -> Option<egui::ColorImage> {
        use om9_scene::scene::RenderBuffers;
        let [width, height] = size;
        if width < 2 || height < 2 { return None; }
        let camera = &self.controller.workspace.views.get(&view)?.camera;
        let projector = camera.projector(om9_scene::camera::Viewport { origin: [0.0; 2], size: [width as f64, height as f64] }).ok()?;
        let mut near = vec![f64::INFINITY; width * height];
        for object in self.controller.scene()?.objects.iter().filter(|object| object.visible) {
            let RenderBuffers::Mesh { vertices, triangles, .. } = object.buffers.as_ref() else { continue };
            let points: Vec<_> = vertices.iter().map(|p| {
                let world = object.preview.point(object.transform.point(*p).ok()?).ok()?;
                projector.project(world).ok().flatten()
            }).collect();
            for (corner, _) in triangles {
                let [Some(a), Some(b), Some(c)] = corner.map(|i| points.get(i as usize).and_then(|p| p.as_ref())) else { continue };
                let area = (b.screen[0] - a.screen[0]) * (c.screen[1] - a.screen[1]) - (b.screen[1] - a.screen[1]) * (c.screen[0] - a.screen[0]);
                if area.abs() < 1e-12 { continue; }
                let span = |k: usize, most: usize| {
                    let all = [a.screen[k], b.screen[k], c.screen[k]];
                    let (lo, hi) = all.iter().fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
                    ((lo - 0.5).ceil().max(0.0) as usize, ((hi - 0.5).floor().min(most as f64 - 1.0) + 1.0).max(0.0) as usize)
                };
                let ((x0, x1), (y0, y1)) = (span(0, width), span(1, height));
                for y in y0..y1 {
                    for x in x0..x1 {
                        let p = [x as f64 + 0.5, y as f64 + 0.5];
                        let v = ((c.screen[0] - b.screen[0]) * (p[1] - b.screen[1]) - (c.screen[1] - b.screen[1]) * (p[0] - b.screen[0])) / area;
                        let w = ((a.screen[0] - c.screen[0]) * (p[1] - c.screen[1]) - (a.screen[1] - c.screen[1]) * (p[0] - c.screen[0])) / area;
                        if v < 0.0 || w < 0.0 || v + w > 1.0 { continue; }
                        let depth = a.depth * v + b.depth * w + c.depth * (1.0 - v - w);
                        let pixel = &mut near[y * width + x];
                        *pixel = pixel.min(depth);
                    }
                }
            }
        }
        let (lo, hi) = near.iter().filter(|v| v.is_finite()).fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
        if lo > hi { return None; }
        let pixels = near.iter().map(|v| if v.is_finite() {
            Color32::from_gray((255.0 - (v - lo) / (hi - lo).max(1e-12) * 205.0).round() as u8)
        } else { Color32::BLACK }).collect();
        Some(egui::ColorImage::new(size, pixels))
    }

    fn depth_ui(&mut self, ctx: &egui::Context) {
        let Some((view, texture, since)) = &self.view_pictures.depth else { return };
        // The Enter that started the command is not the key that closes the picture.
        let settled = ctx.cumulative_frame_nr() > *since + 1;
        let Some(rect) = self.view_rects.get(view).copied() else { self.view_pictures.depth = None; return };
        let area = egui::Area::new("z-buffer".into()).order(egui::Order::Foreground).fixed_pos(rect.min).show(ctx, |ui| {
            ui.add(egui::Image::new((texture.id(), rect.size())).sense(egui::Sense::click())).clicked()
        });
        if settled && (area.inner || ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. })))) { self.view_pictures.depth = None; }
    }

    fn picture_frame_ui(&mut self, ctx: &egui::Context, vi: bool) {
        let Some(mut form) = self.view_pictures.frame.take() else { return };
        let (mut open, mut add) = (true, false);
        egui::Window::new(if vi { "Khung ảnh" } else { "Picture Frame" }).id("picture-frame".into()).default_pos(self.over_viewports()).default_width(360.0)
            .open(&mut open).show(ctx, |ui| {
                egui::Grid::new("picture-frame-grid").num_columns(2).show(ui, |ui| {
                    ui.label(if vi { "Ảnh" } else { "Picture" });
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut form.path).desired_width(190.0));
                        if ui.button("…").clicked() { self.view_pictures.pick = Some(Target::Frame); }
                    });
                    ui.end_row();
                    ui.label(if vi { "Khung nhìn" } else { "Viewport" });
                    egui::ComboBox::from_id_salt("picture-frame-view").selected_text(form.view.title()).show_ui(ui, |ui| {
                        for view in [ViewId::LookingDown, ViewId::ThroughFinger, ViewId::SideView] {
                            ui.selectable_value(&mut form.view, view, view.title());
                        }
                    });
                    ui.end_row();
                    ui.label(if vi { "Chiều rộng (mm)" } else { "Width (mm)" });
                    ui.add(egui::DragValue::new(&mut form.width).range(0.1..=10_000.0).speed(0.1));
                    ui.end_row();
                });
                ui.checkbox(&mut form.vertical, if vi { "Đứng, vuông góc mặt phẳng của khung nhìn" } else { "Vertical: upright on the viewport's plane" });
                if let Some(error) = &form.error { ui.colored_label(Color32::from_rgb(235, 120, 90), error); }
                add = ui.add_enabled(!form.path.trim().is_empty(), egui::Button::new(if vi { "Đặt ảnh" } else { "Place" })).clicked();
                if !self.pictureframes.is_empty() { ui.separator(); }
                let mut remove = None;
                for (index, frame) in self.pictureframes.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut frame.visible, frame.asset.name.as_str());
                        let mut width = frame.width_mm;
                        if ui.add(egui::DragValue::new(&mut width).range(0.1..=10_000.0).speed(0.1).suffix(" mm")).changed() {
                            // The picture grows about its own middle.
                            let locked = std::mem::replace(&mut frame.locked, false);
                            let old = (frame.width_mm, frame.height_mm);
                            if frame.set_width(width).is_ok() {
                                for i in 0..3 {
                                    frame.origin[i] -= frame.x_axis[i] * (frame.width_mm - old.0) / 2.0 + frame.y_axis[i] * (frame.height_mm - old.1) / 2.0;
                                }
                            }
                            frame.locked = locked;
                        }
                        ui.add(egui::Slider::new(&mut frame.opacity, 0.05..=1.0).show_value(false))
                            .on_hover_text(if vi { "Độ đậm" } else { "Opacity" });
                        for (axis, name) in ["X", "Y", "Z"].iter().enumerate() {
                            ui.add(egui::DragValue::new(&mut frame.origin[axis]).speed(0.05).max_decimals(2).prefix(format!("{name} ")));
                        }
                        if ui.button("✕").on_hover_text(if vi { "Bỏ ảnh" } else { "Remove" }).clicked() { remove = Some(index); }
                    });
                }
                if let Some(index) = remove { self.pictureframes.remove(index); }
            });
        if add {
            let result = (|| {
                let view = self.controller.workspace.views.get(&form.view).ok_or(Error::Missing("viewport"))?;
                let (x, mut y) = view_axes(view);
                if form.vertical {
                    y = [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]];
                }
                placed(read_picture(&form.path)?, x, y, [0.0; 3], form.width)
            })();
            match result {
                Ok(frame) => { self.pictureframes.push(frame); form.path.clear(); form.error = None; }
                Err(error) => form.error = Some(crate::transcript::redact_paths(&error.to_string())),
            }
        }
        if open { self.view_pictures.frame = Some(form); }
    }

    fn blueprint_ui(&mut self, ctx: &egui::Context, vi: bool) {
        let Some(mut form) = self.view_pictures.blueprint.take() else { return };
        let (mut open, mut ok) = (true, false);
        egui::Window::new("Blueprint").id("blueprint".into()).default_pos(self.over_viewports()).resizable(false).collapsible(false).open(&mut open).show(ctx, |ui| {
            ui.label(if vi { "Hộp ảnh để dựng theo: mỗi mặt một ảnh." } else { "A box of pictures to model in, one on each side." });
            egui::Grid::new("blueprint-grid").num_columns(2).show(ui, |ui| {
                for (side, (en, viet, view)) in SIDES.iter().enumerate() {
                    ui.label(if vi { *viet } else { *en }).on_hover_text(*view);
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut form.paths[side]).desired_width(190.0));
                        if ui.button("…").clicked() { self.view_pictures.pick = Some(Target::Blueprint(side)); }
                        if ui.button("✕").clicked() { form.paths[side].clear(); }
                    });
                    ui.end_row();
                }
                ui.label(if vi { "Cạnh hộp (mm)" } else { "Box size (mm)" });
                ui.add(egui::DragValue::new(&mut form.width).range(0.1..=10_000.0).speed(0.1));
                ui.end_row();
            });
            if let Some(error) = &form.error { ui.colored_label(Color32::from_rgb(235, 120, 90), error); }
            ok = ui.add_enabled(form.paths.iter().any(|path| !path.trim().is_empty()), egui::Button::new("OK")).clicked();
        });
        if ok {
            let half = form.width / 2.0;
            // (across, up, the side's middle): each picture reads upright from outside the box.
            let sides: [(Point3, Point3, Point3); 4] = [
                ([1., 0., 0.], [0., 1., 0.], [0., 0., -half]),
                ([1., 0., 0.], [0., 0., 1.], [0., half, 0.]),
                ([0., 1., 0.], [0., 0., 1.], [-half, 0., 0.]),
                ([-1., 0., 0.], [0., 0., 1.], [0., -half, 0.]),
            ];
            let made: Result<Vec<PictureFrame>> = form.paths.iter().zip(sides).filter(|(path, _)| !path.trim().is_empty())
                .map(|(path, (x, y, centre))| placed(read_picture(path)?, x, y, centre, form.width)).collect();
            match made {
                Ok(frames) => { self.pictureframes.extend(frames); return; }
                Err(error) => form.error = Some(crate::transcript::redact_paths(&error.to_string())),
            }
        }
        if open { self.view_pictures.blueprint = Some(form); }
    }

    fn view_manager_ui(&mut self, ctx: &egui::Context, vi: bool) {
        let Some(mut name) = self.view_pictures.views.take() else { return };
        let (mut open, mut add, mut load, mut remove) = (true, false, None, None);
        egui::Window::new(if vi { "Quản lý góc nhìn" } else { "View Manager" }).id("view-manager".into()).default_pos(self.over_viewports()).default_width(260.0)
            .open(&mut open).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let field = ui.add(egui::TextEdit::singleline(&mut name).desired_width(140.0).hint_text(if vi { "Tên góc nhìn" } else { "View name" }));
                    add = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
                    add |= ui.button(if vi { "Lưu góc này" } else { "Add current view" }).clicked();
                });
                for (index, view) in self.display_preferences.named_views.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.button(&view.name).on_hover_text(if vi { "Về góc nhìn này" } else { "Load this view" }).clicked() { load = Some(index); }
                        if ui.button("✕").on_hover_text(if vi { "Xoá" } else { "Delete" }).clicked() { remove = Some(index); }
                    });
                }
            });
        if add {
            if name.trim().is_empty() {
                name = format!("{} {}", if vi { "Góc" } else { "View" }, self.display_preferences.named_views.len() + 1);
            }
            let title = name.trim().to_owned();
            let camera = self.controller.workspace.views[&self.controller.workspace.active].camera.clone();
            self.display_preferences.named_views.retain(|view| view.name != title);
            self.display_preferences.named_views.push(crate::display::NamedView { name: title, camera });
            name.clear();
        }
        if let Some(index) = load {
            let camera = self.display_preferences.named_views[index].camera.clone();
            let active = self.controller.workspace.active;
            if let Some(view) = self.controller.workspace.views.get_mut(&active) {
                let revision = view.camera.revision.wrapping_add(1);
                view.camera = camera;
                view.camera.revision = revision;
            }
        }
        if let Some(index) = remove { self.display_preferences.named_views.remove(index); }
        if open { self.view_pictures.views = Some(name); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_z_buffer_is_light_where_the_object_is_near() {
        let mut app = MatrixApp::new(om9_core::model::Document::with_template_tolerance("depth")).unwrap();
        assert!(app.depth_picture(ViewId::LookingDown, [200, 200]).is_none(), "nothing to show");
        for line in ["Box", "-5,-5,0", "5,5,0", "4"] { app.controller.submit(line).unwrap(); }
        let flat = app.depth_picture(ViewId::LookingDown, [200, 200]).unwrap();
        let grey = |x: usize, y: usize| flat.pixels[y * 200 + x].r();
        assert_eq!((grey(100, 100), grey(0, 0)), (255, 0), "the top is one height, outside is empty");
        let seen = app.depth_picture(ViewId::Perspective, [200, 200]).unwrap();
        let greys: std::collections::BTreeSet<u8> = seen.pixels.iter().map(|p| p.r()).collect();
        assert!(greys.len() > 20 && greys.contains(&255) && greys.contains(&0) && greys.contains(&50), "{greys:?}");
        // The Enter that starts the command leaves the picture on; the next key takes it away.
        let keys = |app: &mut MatrixApp, steps: &[serde_json::Value]| { crate::ui_replay::replay_app(app, [1280., 800.], 1.0, steps).unwrap(); };
        keys(&mut app, &[serde_json::json!({"click": [700, 98]}), serde_json::json!({"text": "ShowZBuffer"}), serde_json::json!({"key": "Enter"}), serde_json::json!({"wait": 3})]);
        assert!(app.view_pictures.depth.is_some());
        // A second replay counts its frames from zero again.
        app.view_pictures.depth.as_mut().unwrap().2 = 0;
        keys(&mut app, &[serde_json::json!({"wait": 3}), serde_json::json!({"key": "Enter"})]);
        assert!(app.view_pictures.depth.is_none());
        if let Some(dir) = std::env::var_os("OM9_SHOT_DIR") {
            let bytes: Vec<u8> = seen.pixels.iter().map(|p| p.r()).collect();
            image::save_buffer(Path::new(&dir).join("depth.png"), &bytes, 200, 200, image::ColorType::L8).unwrap();
        }
    }
}
