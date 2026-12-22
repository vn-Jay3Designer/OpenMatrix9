// SPDX-License-Identifier: LGPL-2.1-or-later
use super::*;

const SNAP_STEPS: [f64; 4] = [0.1, 0.25, 0.5, 1.0];

pub(super) fn style_dialog(ui: &mut egui::Ui) {
    use egui::{FontId, TextStyle};
    let heading = super::typography::semibold(ui.ctx(), 17.);
    let style = ui.style_mut();
    style.text_styles.insert(TextStyle::Heading, heading);
    style.text_styles.insert(TextStyle::Body, FontId::proportional(13.));
    style.text_styles.insert(TextStyle::Button, FontId::proportional(13.));
    style.text_styles.insert(TextStyle::Small, FontId::proportional(12.));
    style.spacing.item_spacing = egui::vec2(8., 4.);
    style.spacing.button_padding = egui::vec2(6., 2.);
    style.spacing.interact_size.y = 22.;

}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Preferences {
    pub(super) zoom_scale: f64,
    pub(super) single_click_maximize: bool,
    wireframe_grid: crate::display::GridVisibility,
    shaded_grid: crate::display::GridVisibility,
    ghosted_grid: crate::display::GridVisibility,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            zoom_scale: 0.9,
            single_click_maximize: false,
            wireframe_grid: Default::default(),
            shaded_grid: Default::default(),
            ghosted_grid: Default::default(),
        }
    }
}

impl Preferences {
    pub(super) fn grid(
        self,
        mode: om9_scene::workspace::DisplayMode,
    ) -> crate::display::GridVisibility {
        use om9_scene::workspace::DisplayMode::*;
        match mode {
            Wireframe => self.wireframe_grid,
            Shaded => self.shaded_grid,
            Ghosted => self.ghosted_grid,
        }
    }

    fn valid(self) -> bool {
        (0.05..=0.999).contains(&self.zoom_scale)
    }
}

#[derive(Default)]
pub(super) struct Options {
    pub(super) preferences: Preferences,
    pub(super) draft: Option<Draft>,
    pub(super) page: Option<Selection>,
    path: Option<PathBuf>,
}

#[derive(Clone)]
pub(super) struct Draft {
    preferences: Preferences,
    grid_snap: bool,
    snap_step: f64,
    object_snaps: bool,
    ortho: bool,
    planar: bool,
    project: bool,
    smarttrack: bool,
    gumball: om9_scene::gumball_view::Mode,
    gumball_settings: crate::session::gumball::GumballSettings,
    dimension_style: om9_core::annotation::Style,
    pub(super) keyboard: super::keyboard::Page,
}

impl Options {
    pub(super) fn load(&mut self, path: &std::path::Path) -> Result<()> {
        self.path = Some(path.to_owned());
        use std::io::Read;
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(Error::Io(error.to_string())),
        };
        let mut bytes = Vec::new();
        file.take(4097)
            .read_to_end(&mut bytes)
            .map_err(|e| Error::Io(e.to_string()))?;
        if bytes.len() > 4096 {
            return Err(Error::Budget("Options preferences file"));
        }
        let preferences: Preferences =
            serde_json::from_slice(&bytes).map_err(|_| Error::Invalid("Options preferences"))?;
        if !preferences.valid() {
            return Err(Error::Invalid("Zoom scale"));
        }
        self.preferences = preferences;
        Ok(())
    }

    fn save(&self, preferences: Preferences) -> Result<()> {
        if preferences == self.preferences {
            return Ok(());
        }
        let Some(path) = &self.path else {
            return Ok(());
        };
        let parent = path
            .parent()
            .ok_or(Error::Invalid("Options preferences path"))?;
        let bytes =
            serde_json::to_vec(&preferences).map_err(|_| Error::Invalid("Options preferences"))?;
        std::fs::create_dir_all(parent).map_err(|e| Error::Io(e.to_string()))?;
        let staging = parent.join(format!(".options-{}.tmp", uuid::Uuid::new_v4()));
        std::fs::write(&staging, bytes).map_err(|e| Error::Io(e.to_string()))?;
        if let Err(error) = std::fs::rename(&staging, path) {
            let _ = std::fs::remove_file(staging);
            return Err(Error::Io(error.to_string()));
        }
        Ok(())
    }
}

impl MatrixApp {
    pub(super) fn options_draft(&self) -> Draft {
        Draft {
            preferences: self.options.preferences,
            grid_snap: self.controller.grid_snap(),
            snap_step: self.controller.grid_snap_step_mm(),
            object_snaps: self.object_snaps_enabled(),
            ortho: self.controller.ortho(),
            planar: self.controller.planar(),
            project: self.controller.project(),
            smarttrack: self.smarttrack_enabled(),
            gumball: self.gumball_mode(),
            gumball_settings: self.controller.gumball_settings(),
            dimension_style: self.controller.annotation_style().clone(),
            keyboard: super::keyboard::Page::of(&self.keyboard.map),
        }
    }

    pub(super) fn apply_options_draft(&mut self, draft: Draft) -> Result<()> {
        if !draft.preferences.valid() {
            return Err(Error::Invalid("Zoom scale"));
        }
        if !SNAP_STEPS.contains(&draft.snap_step) {
            return Err(Error::Invalid("Grid snap spacing"));
        }
        draft.gumball_settings.validate()?;
        draft.dimension_style.validate()?;
        self.keyboard.apply(Self::checked_keymap(&draft.keyboard)?)?;
        self.options.save(draft.preferences)?;
        self.options.preferences = draft.preferences;
        self.controller.set_grid_snap(draft.grid_snap);
        self.controller.set_grid_snap_step_mm(draft.snap_step);
        if draft.object_snaps != self.object_snaps_enabled() {
            self.set_object_snaps_enabled(draft.object_snaps);
        }
        if draft.smarttrack != self.smarttrack_enabled() {
            self.set_smarttrack_enabled(draft.smarttrack);
        }
        self.controller.set_ortho(draft.ortho);
        self.controller.set_planar(draft.planar);
        self.controller.set_project(draft.project);
        if self.controller.gumball_settings() != draft.gumball_settings {
            self.controller
                .apply_gumball_settings(draft.gumball_settings)?;
        }
        self.controller
            .set_annotation_style(draft.dimension_style)?;
        self.set_gumball_mode(draft.gumball);
        Ok(())
    }

    pub(super) fn options_page(&self, ui: &mut egui::Ui, selection: Selection, draft: &mut Draft) {
        ui.heading(selection.page.label);
        match selection.page.label {
            "View" => view_page(ui, &mut draft.preferences),
            "Grid" => {
                let response = ui.checkbox(&mut draft.grid_snap, "Grid snap");
                ui.ctx().data_mut(|data| {
                    data.insert_temp(egui::Id::new("options-grid-snap-rect"), response.rect)
                });
                egui::ComboBox::from_label("Snap spacing (mm)")
                    .selected_text(draft.snap_step.to_string())
                    .show_ui(ui, |ui| {
                        for step in SNAP_STEPS {
                            ui.selectable_value(&mut draft.snap_step, step, step.to_string());
                        }
                    });
            }
            "Units" => {
                let doc = self.controller.document();
                ui.label(format!("Units: {:?}", doc.page_unit));
                if let Some(tolerance) = doc.tolerance() {
                    ui.label(format!("Absolute tolerance: {} mm", tolerance.absolute_mm));
                    ui.label(format!("Relative tolerance: {}", tolerance.relative));
                    ui.label(format!(
                        "Angular tolerance: {:.4}°",
                        tolerance.angular_rad.to_degrees()
                    ));
                } else {
                    ui.weak("This document has no stored tolerance.");
                }
            }
            "Dimensions" => {
                let style = &mut draft.dimension_style;
                ui.label("Used for new annotations in this session.");
                egui::Grid::new("dimension-default-fields").show(ui, |ui| {
                    ui.label("Text height (mm)");
                    ui.add(egui::DragValue::new(&mut style.height_mm).range(0.001..=1e6));
                    ui.end_row();
                    ui.label("Arrow size (mm)");
                    ui.add(egui::DragValue::new(&mut style.arrow_mm).range(0.001..=1e6));
                    ui.end_row();
                    ui.label("Display precision");
                    ui.add(egui::DragValue::new(&mut style.precision).range(0..=8));
                    ui.end_row();
                    ui.label("Annotation scale");
                    ui.add(egui::DragValue::new(&mut style.scale).range(0.001..=1e6));
                    ui.end_row();
                });
            }
            "Modeling Aids" => {
                ui.checkbox(&mut draft.object_snaps, "Enable object snaps");
                ui.checkbox(&mut draft.ortho, "Ortho");
                ui.checkbox(&mut draft.planar, "Planar");
                ui.checkbox(&mut draft.project, "Project snaps to CPlane");
                ui.checkbox(&mut draft.smarttrack, "Smart Track");
            }
            "Gumball" => {
                use crate::session::GumballAlignment;
                use om9_scene::gumball_view::Mode;
                ui.horizontal(|ui| {
                    ui.label("Handle mode");
                    for (mode, label) in [
                        (Mode::Move, "Move"),
                        (Mode::Rotate, "Rotate"),
                        (Mode::Scale, "Scale"),
                    ] {
                        ui.selectable_value(&mut draft.gumball, mode, label);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Alignment");
                    for (alignment, label) in [
                        (GumballAlignment::World, "World"),
                        (GumballAlignment::Object, "Object"),
                        (GumballAlignment::CPlane, "CPlane"),
                        (GumballAlignment::Shape, "Shape"),
                        (GumballAlignment::Custom, "Custom"),
                        (GumballAlignment::Normal, "Normal"),
                        (GumballAlignment::View, "View"),
                    ] {
                        ui.selectable_value(
                            &mut draft.gumball_settings.alignment,
                            alignment,
                            label,
                        );
                    }
                });
                ui.checkbox(&mut draft.gumball_settings.snappy, "Snappy drag");
                let mut strength_percent = draft.gumball_settings.drag_strength * 100.;
                if ui
                    .add(
                        egui::Slider::new(&mut strength_percent, 1.0..=200.0)
                            .suffix("%")
                            .text("Drag strength"),
                    )
                    .changed()
                {
                    draft.gumball_settings.drag_strength = strength_percent / 100.;
                }
            }
            "OpenGL" => {
                if let Some(state) = &self.gpu_state {
                    let adapter = state.adapter.get_info();
                    ui.label(format!("GPU: {}", adapter.name));
                    ui.label(format!("Backend: {:?}", adapter.backend));
                } else {
                    ui.label("GPU adapter unavailable in this session");
                }
            }
            "Display Modes" => {
                ui.label("Grid in each display mode:");
                let preferences = &mut draft.preferences;
                egui::Grid::new("display-mode-grids").num_columns(3).spacing(egui::vec2(24., 6.)).show(ui, |ui| {
                    for (name, grid) in [
                        ("Wireframe", &mut preferences.wireframe_grid),
                        ("Shaded", &mut preferences.shaded_grid),
                        ("Ghosted", &mut preferences.ghosted_grid),
                    ] {
                        ui.label(name);
                        ui.checkbox(&mut grid.lines, "Show grid lines");
                        ui.checkbox(&mut grid.axes, "Show grid axes");
                        ui.end_row();
                    }
                });
            }
            "Document Properties" => {
                ui.label(&self.controller.document().name);
            }
            _ => {
                ui.label("Choose a page on the left.");
            }
        }
    }
}

fn view_page(ui: &mut egui::Ui, draft: &mut Preferences) {
    ui.strong("Zoom");
    ui.horizontal(|ui| {
        ui.label("Scale factor");
        ui.add(
            egui::DragValue::new(&mut draft.zoom_scale)
                .range(0.05..=0.999)
                .speed(0.005),
        );
    });
    ui.strong("Viewport properties");
    let response = ui.checkbox(&mut draft.single_click_maximize, "Single-click maximize");
    ui.ctx()
        .data_mut(|data| data.insert_temp(egui::Id::new("options-maximize-rect"), response.rect));
}

/// Only pages that work are listed. Add a page here together with its content.
#[derive(Clone, Copy)]
struct Page {
    label: &'static str,
    children: &'static [Page],
}

const fn leaf(label: &'static str) -> Page {
    Page { label, children: &[] }
}

const GENERAL: Page = leaf("General");
const KEYBOARD: Page = leaf("Keyboard");
const VIEW: Page = Page { label: "View", children: &[leaf("Display Modes"), leaf("OpenGL")] };
const DOCUMENT: Page = Page {
    label: "Document Properties",
    children: &[leaf("Dimensions"), leaf("Grid"), leaf("Units")],
};
const APPLICATION: Page = Page {
    label: "OM9 Options",
    children: &[GENERAL, leaf("Gumball"), KEYBOARD, leaf("Modeling Aids"), VIEW],
};

#[derive(Clone, Copy)]
pub(super) struct Selection {
    page: Page,
    id: egui::Id,
}

impl Selection {
    const fn of(page: Page) -> Self {
        Self { page, id: egui::Id::NULL }
    }

    pub(super) fn id(self) -> egui::Id {
        self.id
    }

    pub(super) fn is_keyboard(self) -> bool {
        self.page.label == KEYBOARD.label
    }

    pub(super) fn is_general(self) -> bool {
        self.page.label == GENERAL.label
    }
}

fn tree_node(ui: &mut egui::Ui, selected: &mut Option<Selection>, parent: egui::Id, depth: usize, page: Page) {
    let id = parent.with(page.label);
    let open_id = id.with("expanded");
    let mut open = ui.ctx().data(|data| data.get_temp::<bool>(open_id).unwrap_or(true));
    ui.horizontal(|ui| {
        ui.add_space(depth as f32 * 15.);
        if page.children.is_empty() {
            ui.add_space(16.);
        } else if ui
            .small_button(if open { "−" } else { "+" })
            .on_hover_text(if open { "Collapse" } else { "Expand" })
            .clicked()
        {
            open = !open;
            ui.ctx().data_mut(|data| data.insert_temp(open_id, open));
        }
        let current = selected.map_or(page.label == VIEW.label, |entry| {
            entry.id == id || entry.id == egui::Id::NULL && entry.page.label == page.label
        });
        let mut label = egui::RichText::new(page.label);
        if depth == 0 || current {
            label = label.font(super::typography::semibold(ui.ctx(), 13.));
        }
        let response = ui.selectable_label(current, label);
        if page.label == "Grid" {
            ui.ctx().data_mut(|data| {
                data.insert_temp(egui::Id::new("options-tree-grid-rect"), response.rect)
            });
        }
        if response.clicked() {
            *selected = Some(Selection { page, id });
        }
    });
    if open {
        for &child in page.children {
            tree_node(ui, selected, id, depth + 1, child);
        }
    }
}

pub(super) fn tree(ui: &mut egui::Ui, selected: &mut Option<Selection>) {
    let root = ui.id();
    tree_node(ui, selected, root, 0, DOCUMENT);
    tree_node(ui, selected, root, 0, APPLICATION);
}

pub(super) fn view() -> Selection {
    Selection::of(VIEW)
}

pub(super) fn keyboard() -> Selection {
    Selection::of(KEYBOARD)
}

pub(super) fn general() -> Selection {
    Selection::of(GENERAL)
}

pub(super) fn document_properties() -> Selection {
    Selection::of(DOCUMENT)
}
