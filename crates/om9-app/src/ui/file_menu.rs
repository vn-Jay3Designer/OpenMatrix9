// SPDX-License-Identifier: LGPL-2.1-or-later
//! The windows of the File menu: Notes, User Library, User Library Add and Print.
//!
//! The user library is a plain folder (`UserLibrary` beside OM9's settings): a sub-folder is a
//! category, a `.3dm` or `.om9` file in it is a design, and the picture of the same name next to
//! it is its preview. Files copied there by hand show up too.
use super::*;
use eframe::egui::{Align2, FontId, Pos2};
use std::path::{Path, PathBuf};

const LIBRARY_FOLDER: &str = "UserLibrary";
/// The largest preview picture read, and its longest side.
const MAX_PICTURE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PICTURE_SIDE: u32 = 4096;
const MAX_ITEMS: usize = 2000;

struct Design {
    name: String,
    path: PathBuf,
    picture: Option<egui::TextureHandle>,
}

struct Library {
    root: PathBuf,
    categories: Vec<String>,
    /// Empty: the designs kept in the library folder itself.
    category: String,
    designs: Vec<Design>,
    selected: Option<usize>,
    size: f32,
    error: Option<String>,
}

struct Addition {
    root: PathBuf,
    categories: Vec<String>,
    category: String,
    name: String,
    error: Option<String>,
}

/// The print sheet's settings; kept for the next time.
#[derive(Clone)]
struct Sheet {
    open: bool,
    view: ViewId,
    extents: bool,
    /// Paper millimetres for one model millimetre; 0 fits the page.
    scale: f64,
    colour: bool,
}
impl Default for Sheet {
    fn default() -> Self {
        Self { open: false, view: ViewId::LookingDown, extents: true, scale: 1.0, colour: false }
    }
}

/// What the Emboss commands offer by name, one folder each: drawn profiles and projects that
/// the commands save, pictures that are added here.
const EMBOSS_FOLDERS: [(&str, &str, &str); 4] = [("profiles", "Profiles", "Biên dạng"), ("textures", "Textures", "Hoa văn"),
    ("stamps", "Stamps", "Con dấu"), ("projects", "Projects", "Bản đã lưu")];
const PICTURES: [&str; 7] = ["png", "jpg", "jpeg", "bmp", "tif", "tiff", "pgm"];

struct Emboss {
    folder: usize,
    items: Vec<Design>,
    /// The drawn profile of each item: its heights from the edge to the middle.
    lines: Vec<Vec<f32>>,
    selected: Option<usize>,
    error: Option<String>,
}

impl Emboss {
    fn read(&mut self, ctx: &egui::Context) {
        let drawn = matches!(EMBOSS_FOLDERS[self.folder].0, "profiles" | "projects");
        let Some(folder) = crate::session::emboss_resources().map(|root| root.join(EMBOSS_FOLDERS[self.folder].0)) else { return };
        self.selected = None;
        self.items = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path())
            .filter(|path| path.is_file() && path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                let e = e.to_ascii_lowercase();
                if drawn { e == "json" } else { PICTURES.contains(&e.as_str()) }
            })).take(MAX_ITEMS)
            .map(|path| Design { name: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(), picture: preview(ctx, &path), path }).collect();
        self.items.sort_by_key(|item| item.name.to_lowercase());
        self.lines = self.items.iter().map(|item| {
            if EMBOSS_FOLDERS[self.folder].0 != "profiles" || std::fs::metadata(&item.path).is_ok_and(|m| m.len() > MAX_PICTURE_BYTES) { return Vec::new(); }
            std::fs::read(&item.path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
        }).collect();
    }
}

#[derive(Default)]
pub(super) struct FileMenu {
    /// Text and height of the Text Block being written.
    text_block: Option<(String, f64)>,
    notes: Option<String>,
    library: Option<Library>,
    addition: Option<Addition>,
    emboss: Option<Emboss>,
    sheet: Sheet,
}

fn sub_folders(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root).into_iter().flatten().flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok()).take(MAX_ITEMS).collect();
    names.sort_by_key(|name| name.to_lowercase());
    names
}

fn picture(ctx: &egui::Context, design: &Path) -> Option<egui::TextureHandle> {
    preview(ctx, &["png", "jpg", "bmp"].iter().map(|ext| design.with_extension(ext)).find(|path| path.is_file())?)
}

fn preview(ctx: &egui::Context, path: &Path) -> Option<egui::TextureHandle> {
    if std::fs::metadata(path).ok()?.len() > MAX_PICTURE_BYTES { return None; }
    let (width, height) = image::image_dimensions(path).ok()?;
    if width.max(height) > MAX_PICTURE_SIDE { return None; }
    let small = image::open(path).ok()?.thumbnail(320, 320).to_rgba8();
    let size = [small.width() as usize, small.height() as usize];
    Some(ctx.load_texture(path.to_string_lossy(), egui::ColorImage::from_rgba_unmultiplied(size, &small), Default::default()))
}

impl Library {
    fn open(ctx: &egui::Context, root: PathBuf) -> Self {
        let mut library = Self { categories: sub_folders(&root), root, category: String::new(), designs: Vec::new(),
            selected: None, size: 130.0, error: None };
        if let Some(first) = library.categories.first() { library.category = first.clone(); }
        library.read(ctx);
        library
    }
    fn read(&mut self, ctx: &egui::Context) {
        self.selected = None;
        self.designs = std::fs::read_dir(self.root.join(&self.category)).into_iter().flatten().flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("3dm") || ext.eq_ignore_ascii_case("om9")))
            .take(MAX_ITEMS)
            .map(|path| Design {
                name: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
                picture: picture(ctx, &path),
                path,
            }).collect();
        self.designs.sort_by_key(|design| design.name.to_lowercase());
    }
}

/// A name that is one file or folder name on Windows too.
fn plain_name(text: &str) -> Option<&str> {
    let text = text.trim();
    let fits = !text.is_empty() && text.len() <= 120 && !text.ends_with('.')
        && !text.contains(|c: char| c.is_control() || "<>:\"/\\|?*".contains(c));
    fits.then_some(text)
}

impl MatrixApp {
    /// The File menu's own windows, by menu code or typed name.
    pub(super) fn open_file_menu_command(&mut self, text: &str) -> bool {
        let is = |names: &[&str]| names.iter().any(|name| text.trim().trim_start_matches(['_', '\'']).eq_ignore_ascii_case(name));
        let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
        let library = self.aliases.path.as_deref().and_then(Path::parent).map(|folder| folder.join(LIBRARY_FOLDER));
        if is(&["FileImport", "Import"]) {
            self.three_dm_request = Some(false);
        } else if is(&["FileSaveSmall", "SaveSmall"]) || is(&["FileSaveSmallAs", "SaveSmallAs"]) {
            use crate::file_lifecycle::FileKind;
            self.controller.request_small_save();
            let kind = if is(&["FileSaveSmall", "SaveSmall"]) { FileKind::Save } else { FileKind::SaveAs };
            self.invoke(kind.feature_id(), InvocationOrigin::Menu);
        } else if is(&["FileNotes", "Notes"]) {
            self.file_menu.notes = Some(self.project_manager.active().notes.clone());
        } else if is(&["FileUserLibrary", "UserLibrary"]) {
            match (library, self.current_ui_context.clone()) {
                (Some(root), Some(ctx)) => {
                    let _ = std::fs::create_dir_all(&root);
                    self.file_menu.library = Some(Library::open(&ctx, root));
                }
                _ => { self.status.error(if vi { "Không tìm thấy thư mục cài đặt của OM9" } else { "OM9's settings folder was not found" }); }
            }
        } else if is(&["FileUserLibraryAdd", "UserLibraryAdd", "gvSaveCurrentModelLibraryFormat"]) {
            if self.controller.document().entities.is_empty() {
                self.status.warning(if vi { "Bản vẽ đang trống, chưa có gì để thêm" } else { "The drawing is empty: nothing to add" });
            } else if let Some(root) = library {
                self.file_menu.addition = Some(Addition { categories: sub_folders(&root), category: String::new(),
                    name: self.controller.document().name.clone(), root, error: None });
            }
        } else if is(&["EmbossClayEmbossResources", "ClayEmbossResources"]) {
            if let Some(ctx) = self.current_ui_context.clone() {
                let mut emboss = Emboss { folder: 0, items: Vec::new(), lines: Vec::new(), selected: None, error: None };
                emboss.read(&ctx);
                self.file_menu.emboss = Some(emboss);
            }
        } else if is(&["FilePrint", "Print"]) {
            self.file_menu.sheet.view = self.controller.workspace.active;
            self.file_menu.sheet.open = true;
        } else {
            return false;
        }
        true
    }

    /// Where a window opens: over the viewports, clear of the menu and the command line.
    pub(super) fn over_viewports(&self) -> Pos2 {
        self.view_rects.values().map(|rect| rect.min).reduce(|a, b| a.min(b)).map_or(Pos2::new(80.0, 80.0), |p| p + egui::vec2(48.0, 48.0))
    }

    pub(super) fn file_menu_ui(&mut self, ctx: &egui::Context) {
        let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
        self.notes_ui(ctx, vi);
        self.user_library_ui(ctx, vi);
        self.library_addition_ui(ctx, vi);
        self.print_ui(ctx, vi);
        self.text_block_ui(ctx, vi);
        self.emboss_resources_ui(ctx, vi);
    }

    /// Clay Emboss Resources: the profiles, textures and stamps the Emboss commands offer.
    fn emboss_resources_ui(&mut self, ctx: &egui::Context, vi: bool) {
        let place = self.over_viewports();
        let Some(mut emboss) = self.file_menu.emboss.take() else { return };
        let (mut open, mut remove, mut read) = (true, false, false);
        egui::Window::new(if vi { "Tài nguyên chạm nổi" } else { "Clay Emboss Resources" }).id("emboss-resources".into()).default_pos(place)
            .default_size([480.0, 380.0]).open(&mut open).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (index, folder) in EMBOSS_FOLDERS.iter().enumerate() {
                        read |= ui.selectable_value(&mut emboss.folder, index, if vi { folder.2 } else { folder.1 }).changed();
                    }
                });
                let folder = EMBOSS_FOLDERS[emboss.folder].0;
                egui::ScrollArea::vertical().max_height((ui.available_height() - 40.0).max(120.0)).auto_shrink([false, false]).show(ui, |ui| {
                    if emboss.items.is_empty() {
                        ui.label(match (folder, vi) {
                            ("profiles", true) => "Chưa có biên dạng. Trong Clay Emboss, chọn ProfileCurve rồi SaveProfile để cất vào đây.",
                            ("profiles", false) => "No profiles yet. In Clay Emboss, use ProfileCurve and then SaveProfile.",
                            ("projects", true) => "Chưa có bản nào. Trong Clay Emboss, dùng SaveProject để cất vào đây.",
                            ("projects", false) => "No projects yet. In Clay Emboss, use SaveProject.",
                            (_, true) => "Chưa có ảnh. Bấm Thêm để chọn ảnh.",
                            (_, false) => "No pictures yet. Press Add to choose one.",
                        });
                    }
                    ui.horizontal_wrapped(|ui| {
                        for (index, item) in emboss.items.iter().enumerate() {
                            let (rect, response) = ui.allocate_exact_size(egui::vec2(100.0, 118.0), Sense::click());
                            let image = Rect::from_min_size(rect.min, Vec2::splat(100.0));
                            ui.painter().rect_filled(image, 3.0, Color32::from_gray(30));
                            if let Some(texture) = &item.picture {
                                let scale = image.width() / texture.size_vec2().max_elem();
                                ui.painter().image(texture.id(), Rect::from_center_size(image.center(), texture.size_vec2() * scale),
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                            } else if let Some(line) = emboss.lines.get(index).filter(|line| line.len() > 1) {
                                let points = line.iter().enumerate().map(|(i, h)| Pos2::new(image.left() + 8.0 + i as f32 / (line.len() - 1) as f32 * 84.0,
                                    image.bottom() - 20.0 - h * 60.0)).collect();
                                ui.painter().with_clip_rect(image).add(egui::Shape::line(points, Stroke::new(1.5, Color32::from_gray(210))));
                            }
                            let picked = emboss.selected == Some(index);
                            let ink = if picked { Color32::from_rgb(230, 180, 60) } else { Color32::from_gray(200) };
                            if picked || response.hovered() { ui.painter().rect_stroke(image, 3.0, Stroke::new(1.5, ink), egui::StrokeKind::Inside); }
                            ui.painter().with_clip_rect(rect).text(rect.left_bottom(), Align2::LEFT_BOTTOM, &item.name, FontId::proportional(12.0), ink);
                            if response.clicked() { emboss.selected = Some(index); }
                        }
                    });
                });
                if let Some(error) = &emboss.error { ui.colored_label(Color32::from_rgb(235, 120, 90), error); }
                ui.horizontal(|ui| {
                    if matches!(folder, "textures" | "stamps") && ui.button(if vi { "Thêm ảnh…" } else { "Add…" }).clicked() {
                        self.pick_emboss_picture(folder);
                    }
                    let label = match (vi, emboss.selected.and_then(|i| emboss.items.get(i))) {
                        (true, Some(item)) => format!("Xoá {}", item.name),
                        (false, Some(item)) => format!("Delete {}", item.name),
                        (true, None) => "Xoá".into(),
                        (false, None) => "Delete".into(),
                    };
                    remove = ui.add_enabled(emboss.selected.is_some(), egui::Button::new(label)).clicked();
                    read |= ui.button(if vi { "Đọc lại" } else { "Refresh" }).clicked();
                });
            });
        if remove && let Some(item) = emboss.selected.and_then(|i| emboss.items.get(i)) {
            emboss.error = std::fs::remove_file(&item.path).err().map(|e| e.to_string());
            read = true;
        }
        if read { emboss.read(ctx); }
        if open { self.file_menu.emboss = Some(emboss); }
    }

    /// Copy a chosen picture into a folder of the Emboss library, never over another one.
    pub(super) fn add_emboss_picture(&mut self, folder: &str, from: &Path) {
        let done = (|| -> std::result::Result<(), String> {
            image::image_dimensions(from).map_err(|e| e.to_string())?;
            let to = crate::session::emboss_resources().ok_or("OM9's settings folder was not found")?.join(folder);
            std::fs::create_dir_all(&to).map_err(|e| e.to_string())?;
            let to = to.join(from.file_name().ok_or("the picture has no name")?);
            if to.exists() { return Err(format!("{} is in the library already", to.file_name().unwrap_or_default().to_string_lossy())); }
            std::fs::copy(from, &to).map(|_| ()).map_err(|e| e.to_string())
        })();
        let ctx = self.current_ui_context.clone();
        if let Some(emboss) = &mut self.file_menu.emboss {
            emboss.error = done.err();
            if let Some(ctx) = ctx { emboss.read(&ctx); }
        }
    }

    /// The text of a Text Block: several lines and their height, beside the command line.
    fn text_block_ui(&mut self, ctx: &egui::Context, vi: bool) {
        let place = self.over_viewports();
        let Some(first) = self.controller.annotation_text_block() else {
            self.file_menu.text_block = None;
            return;
        };
        let opened = self.file_menu.text_block.is_none();
        let (mut text, mut height) = self.file_menu.text_block.take().unwrap_or(first);
        let (mut open, mut ok) = (true, false);
        egui::Window::new(if vi { "Khối chữ" } else { "Text" }).id("text-block".into()).default_pos(place).default_width(320.0).collapsible(false)
            .open(&mut open).show(ctx, |ui| {
                let edit = ui.add(egui::TextEdit::multiline(&mut text).desired_width(f32::INFINITY).desired_rows(4));
                if opened { edit.request_focus(); }
                ui.horizontal(|ui| {
                    ui.label(if vi { "Cao (mm)" } else { "Height (mm)" });
                    ui.add(egui::DragValue::new(&mut height).range(0.001..=1e6).speed(0.05));
                    ok = ui.button("OK").clicked();
                    ok |= edit.has_focus() && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));
                });
            });
        if !open { self.controller.cancel(); return; }
        if ok {
            let result = self.controller.finish_annotation_text(text.trim_end(), height);
            let failed = result.is_err();
            self.feedback(result);
            if !failed { return; }
        }
        self.file_menu.text_block = Some((text, height));
    }

    fn notes_ui(&mut self, ctx: &egui::Context, vi: bool) {
        let place = self.over_viewports();
        let Some(mut text) = self.file_menu.notes.take() else { return };
        let mut open = true;
        egui::Window::new(if vi { "Ghi chú" } else { "Notes" }).id("file-notes".into()).default_pos(place).default_size([380.0, 300.0])
            .open(&mut open).show(ctx, |ui| {
                ui.label(if vi { "Ghi chú được lưu cùng bản vẽ." } else { "Notes are saved with the drawing." });
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let edit = egui::TextEdit::multiline(&mut text).char_limit(crate::project_manager::MAX_NOTES / 4)
                        .desired_width(f32::INFINITY).desired_rows(14);
                    if ui.add(edit).changed() && let Err(error) = self.project_manager.set_notes(&text) {
                        self.status.error(&error.to_string());
                    }
                });
            });
        if open { self.file_menu.notes = Some(text); }
    }

    fn user_library_ui(&mut self, ctx: &egui::Context, vi: bool) {
        let place = self.over_viewports();
        let Some(mut library) = self.file_menu.library.take() else { return };
        let mut open = true;
        let mut chosen = None;
        egui::Window::new(if vi { "Thư viện của tôi" } else { "User Library" }).id("user-library".into()).default_pos(place)
            .default_size([560.0, 420.0]).open(&mut open).show(ctx, |ui| {
                let mut read = false;
                ui.horizontal(|ui| {
                    egui::ComboBox::from_label(if vi { "Nhóm" } else { "Category" })
                        .selected_text(if library.category.is_empty() { "—" } else { library.category.as_str() })
                        .show_ui(ui, |ui| {
                            for name in std::iter::once(String::new()).chain(library.categories.iter().cloned()) {
                                let label = if name.is_empty() { "—".to_owned() } else { name.clone() };
                                read |= ui.selectable_value(&mut library.category, name, label).changed();
                            }
                        });
                    ui.add(egui::Slider::new(&mut library.size, 70.0..=280.0).show_value(false));
                    if ui.button(if vi { "Đọc lại" } else { "Refresh" }).clicked() {
                        library.categories = sub_folders(&library.root);
                        read = true;
                    }
                });
                if read { library.read(ctx); }
                let height = (ui.available_height() - 40.0).max(120.0);
                egui::ScrollArea::vertical().max_height(height).auto_shrink([false, false]).show(ui, |ui| {
                    if library.designs.is_empty() {
                        ui.label(if vi { "Nhóm này chưa có mẫu. Dùng File > User Library Add để thêm bản vẽ đang mở." }
                            else { "No designs here yet. File > User Library Add puts the open drawing in." });
                    }
                    ui.horizontal_wrapped(|ui| {
                        for (index, design) in library.designs.iter().enumerate() {
                            let size = egui::vec2(library.size, library.size + 20.0);
                            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                            let image = Rect::from_min_size(rect.min, Vec2::splat(library.size));
                            ui.painter().rect_filled(image, 3.0, Color32::from_gray(30));
                            if let Some(texture) = &design.picture {
                                let scale = (image.width() / texture.size_vec2().x).min(image.height() / texture.size_vec2().y);
                                let place = Rect::from_center_size(image.center(), texture.size_vec2() * scale);
                                ui.painter().image(texture.id(), place, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                            }
                            let ink = if library.selected == Some(index) { Color32::from_rgb(230, 180, 60) } else { Color32::from_gray(200) };
                            if library.selected == Some(index) || response.hovered() {
                                ui.painter().rect_stroke(image, 3.0, Stroke::new(1.5, ink), egui::StrokeKind::Inside);
                            }
                            ui.painter().with_clip_rect(rect).text(rect.left_bottom(), Align2::LEFT_BOTTOM, &design.name, FontId::proportional(12.0), ink);
                            if response.clicked() { library.selected = Some(index); }
                            if response.double_clicked() { chosen = Some((index, false)); }
                        }
                    });
                });
                if let Some(error) = &library.error { ui.colored_label(Color32::from_rgb(235, 120, 90), error); }
                ui.horizontal(|ui| {
                    let ready = library.selected.filter(|_| !self.controller.is_running());
                    if ui.add_enabled(ready.is_some(), egui::Button::new(if vi { "Thêm vào bản vẽ" } else { "Import" })).clicked() {
                        chosen = ready.map(|index| (index, false));
                    }
                    if ui.add_enabled(ready.is_some(), egui::Button::new(if vi { "Mở" } else { "Open" })).clicked() {
                        chosen = ready.map(|index| (index, true));
                    }
                });
            });
        if let Some((index, whole)) = chosen {
            let path = library.designs[index].path.clone();
            if whole {
                self.open_dropped(ctx, path);
                return;
            }
            if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("3dm")) {
                self.import_queue.push_back(path);
                ctx.request_repaint();
            } else {
                library.error = Some(if vi { "Tệp .om9 chỉ mở được, không thêm vào bản vẽ khác" } else { "An .om9 file can be opened, not imported" }.to_owned());
            }
        }
        if open { self.file_menu.library = Some(library); }
    }

    fn library_addition_ui(&mut self, ctx: &egui::Context, vi: bool) {
        let place = self.over_viewports();
        let Some(mut addition) = self.file_menu.addition.take() else { return };
        let (mut open, mut save) = (true, false);
        egui::Window::new(if vi { "Thêm vào thư viện của tôi" } else { "User Library Add" }).id("user-library-add".into()).default_pos(place)
            .resizable(false).collapsible(false).open(&mut open).show(ctx, |ui| {
                egui::Grid::new("user-library-add-grid").num_columns(2).show(ui, |ui| {
                    ui.label(if vi { "Tên mẫu" } else { "Name" });
                    ui.text_edit_singleline(&mut addition.name);
                    ui.end_row();
                    ui.label(if vi { "Nhóm" } else { "Category" });
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut addition.category).desired_width(150.0)
                            .hint_text(if vi { "gõ tên mới hoặc chọn" } else { "type a new one or choose" }));
                        egui::ComboBox::from_id_salt("user-library-add-category").selected_text("").width(20.0).show_ui(ui, |ui| {
                            for name in &addition.categories {
                                ui.selectable_value(&mut addition.category, name.clone(), name);
                            }
                        });
                    });
                    ui.end_row();
                });
                ui.label(if vi { "Ảnh xem trước lấy từ khung nhìn đang chọn." } else { "The preview is taken from the active viewport." });
                if let Some(error) = &addition.error { ui.colored_label(Color32::from_rgb(235, 120, 90), error); }
                save = ui.add_enabled(!self.controller.is_running(), egui::Button::new(if vi { "Thêm" } else { "Add" })).clicked();
            });
        if save {
            match self.add_to_library(&addition, vi) {
                Ok(()) => return,
                Err(error) => addition.error = Some(error),
            }
        }
        if open { self.file_menu.addition = Some(addition); }
    }

    fn add_to_library(&mut self, addition: &Addition, vi: bool) -> std::result::Result<(), String> {
        let bad = || if vi { "Tên không dùng được làm tên tệp" } else { "That name cannot be a file name" }.to_owned();
        let name = plain_name(&addition.name).ok_or_else(bad)?;
        let folder = match addition.category.trim() {
            "" => addition.root.clone(),
            category => addition.root.join(plain_name(category).ok_or_else(bad)?),
        };
        let target = folder.join(format!("{name}.3dm"));
        if target.exists() {
            return Err(if vi { "Nhóm này đã có mẫu trùng tên" } else { "The category already has a design with this name" }.to_owned());
        }
        std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        self.controller.export_3dm(&target).map_err(|error| crate::transcript::redact_paths(&error.to_string()))?;
        self.status.info(&if vi { format!("Đã thêm {name} vào thư viện") } else { format!("{name} added to the library") });
        // The picture follows in the background; a design without one still works.
        let picture = target.with_extension("png");
        if let Err(error) = self.controller.start_view_capture(true)
            .and_then(|()| self.controller.accept_library_picture(picture)) {
            self.controller.view_capture = None;
            self.status.warning(&error.to_string());
        }
        Ok(())
    }

    fn print_ui(&mut self, ctx: &egui::Context, vi: bool) {
        let place = self.over_viewports();
        let mut sheet = self.file_menu.sheet.clone();
        if !sheet.open { return; }
        let (mut open, mut print) = (true, false);
        egui::Window::new(if vi { "In" } else { "Print" }).id("file-print".into()).default_pos(place).resizable(false).collapsible(false)
            .open(&mut open).show(ctx, |ui| {
                egui::Grid::new("file-print-grid").num_columns(2).show(ui, |ui| {
                    ui.label(if vi { "Khung nhìn" } else { "Viewport" });
                    egui::ComboBox::from_id_salt("file-print-view").selected_text(sheet.view.title()).show_ui(ui, |ui| {
                        for view in [ViewId::LookingDown, ViewId::ThroughFinger, ViewId::SideView, ViewId::Perspective] {
                            ui.selectable_value(&mut sheet.view, view, view.title());
                        }
                    });
                    ui.end_row();
                    ui.label(if vi { "Vùng in" } else { "Area" });
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut sheet.extents, true, if vi { "Vừa khít mẫu" } else { "Extents" });
                        ui.selectable_value(&mut sheet.extents, false, if vi { "Cả khung nhìn" } else { "Viewport" });
                    });
                    ui.end_row();
                    ui.label(if vi { "Tỉ lệ" } else { "Scale" });
                    let parallel = sheet.view != ViewId::Perspective;
                    ui.add_enabled_ui(parallel, |ui| ui.horizontal(|ui| {
                        for (scale, name) in [(1.0, "1:1"), (2.0, "2:1"), (5.0, "5:1"), (0.0, if vi { "Vừa trang" } else { "Fit page" })] {
                            ui.selectable_value(&mut sheet.scale, scale, name);
                        }
                    }));
                    ui.end_row();
                    ui.label(if vi { "Màu" } else { "Colour" });
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut sheet.colour, false, if vi { "Nét đen" } else { "Black lines" });
                        ui.selectable_value(&mut sheet.colour, true, if vi { "Như màn hình" } else { "Display" });
                    });
                    ui.end_row();
                });
                print = ui.add_enabled(!self.controller.is_running(), egui::Button::new(if vi { "Chọn máy in…" } else { "Choose printer…" })).clicked();
            });
        sheet.open = open && !print;
        self.file_menu.sheet = sheet.clone();
        if print {
            let aspect = self.view_rects.get(&sheet.view).map_or(1.4, |rect| f64::from(rect.width() / rect.height().max(1.0)));
            let scale = (sheet.scale > 0.0 && sheet.view != ViewId::Perspective).then_some(sheet.scale);
            let result = self.controller.start_view_print(sheet.view, sheet.extents, scale, !sheet.colour, aspect);
            self.feedback(result);
        }
    }
}
