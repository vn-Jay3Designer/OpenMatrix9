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
    wireframe_objects: crate::display::ObjectStyle,
    shaded_objects: crate::display::ObjectStyle,
    ghosted_objects: crate::display::ObjectStyle,
    pub(super) look: crate::display::ViewLook,
    /// Size of the whole interface, text included, in percent.
    pub(super) interface_percent: u32,
    pub(super) autosave: super::autosave::AutosavePreferences,
    dimension: DimensionDefaults,
    /// Pixels of this screen in a millimetre, measured by Zoom 1:1 Calibrate. 0: not yet.
    pub(super) screen_pixels_per_mm: f64,
}

/// Style of new dimensions, kept between sessions.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct DimensionDefaults {
    height_mm: f64,
    arrow_mm: f64,
    precision: usize,
    scale: f64,
    #[serde(default)]
    unit: Option<om9_core::geometry::Unit>,
    #[serde(default)]
    hide_unit: bool,
}

impl Default for DimensionDefaults {
    fn default() -> Self {
        Self::of(&Default::default())
    }
}

fn unit_name(unit: Option<om9_core::geometry::Unit>) -> &'static str {
    unit.map_or("Same as the drawing", |u| om9_core::annotation::unit_suffix(u).trim())
}

impl DimensionDefaults {
    fn of(style: &om9_core::annotation::Style) -> Self {
        Self { height_mm: style.height_mm, arrow_mm: style.arrow_mm, precision: style.precision, scale: style.scale, unit: style.unit, hide_unit: style.hide_unit }
    }
    fn style(self) -> om9_core::annotation::Style {
        om9_core::annotation::Style { height_mm: self.height_mm, arrow_mm: self.arrow_mm, precision: self.precision, scale: self.scale, unit: self.unit, hide_unit: self.hide_unit, model: None }
    }
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            zoom_scale: 0.9,
            single_click_maximize: false,
            wireframe_grid: Default::default(),
            shaded_grid: Default::default(),
            ghosted_grid: Default::default(),
            wireframe_objects: Default::default(),
            shaded_objects: Default::default(),
            ghosted_objects: Default::default(),
            look: Default::default(),
            interface_percent: 100,
            autosave: Default::default(),
            dimension: Default::default(),
            screen_pixels_per_mm: 0.0,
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

    pub(super) fn objects(self, mode: om9_scene::workspace::DisplayMode) -> crate::display::ObjectStyle {
        use om9_scene::workspace::DisplayMode::*;
        match mode {
            Wireframe => self.wireframe_objects,
            Shaded => self.shaded_objects,
            Ghosted => self.ghosted_objects,
        }
    }

    /// One display mode's settings, by the label of its page.
    fn display_mode(&mut self, label: &str) -> Option<(&mut crate::display::GridVisibility, &mut crate::display::ObjectStyle)> {
        Some(match label {
            "Wireframe" => (&mut self.wireframe_grid, &mut self.wireframe_objects),
            "Shaded" => (&mut self.shaded_grid, &mut self.shaded_objects),
            "Ghosted" => (&mut self.ghosted_grid, &mut self.ghosted_objects),
            _ => return None,
        })
    }

    fn valid(self) -> bool {
        (0.05..=0.999).contains(&self.zoom_scale)
            && self.look.valid()
            && (0.0..=50.0).contains(&self.screen_pixels_per_mm)
            && [self.wireframe_objects, self.shaded_objects, self.ghosted_objects].iter().all(|style| style.valid())
            && (80..=160).contains(&self.interface_percent)
            && self.autosave.valid()
            && self.dimension.style().validate().is_ok()
    }
}

#[derive(Default)]
pub(super) struct Options {
    pub(super) preferences: Preferences,
    pub(super) draft: Option<Draft>,
    pub(super) page: Option<Selection>,
    /// Asked for by a link inside a page, taken when the frame ends.
    pub(super) goto: Option<Selection>,
    /// The field being typed in, with the values from before it: Esc goes back to them.
    pub(super) typing: Option<(egui::Id, Box<(Draft, om9_core::transaction::UndoPolicy)>)>,
    /// The values OM9 ships with, taken before any saved setting is read.
    factory: Option<Draft>,
    path: Option<PathBuf>,
}

#[derive(Clone)]
pub(super) struct Draft {
    pub(super) preferences: Preferences,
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
    /// Also give the drawing's own dimensions this style.
    restyle: bool,
    pub(super) keyboard: super::keyboard::Page,
    pub(super) aliases: super::aliases::Page,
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
            return Err(Error::Invalid("Options values"));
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
    pub(super) fn keep_screen_scale(&mut self, pixels_per_mm: f64) -> Result<()> {
        let mut next = self.options.preferences;
        next.screen_pixels_per_mm = pixels_per_mm;
        self.options.save(next)?;
        self.options.preferences = next;
        Ok(())
    }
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
            restyle: false,
            keyboard: super::keyboard::Page::of(&self.keyboard.map),
            aliases: self.aliases_draft(),
        }
    }

    pub(super) fn remember_factory_options(&mut self) {
        self.options.factory = Some(self.options_draft());
    }

    /// Put one page back to the values OM9 ships with. Like any other change
    /// it is only a draft until OK.
    pub(super) fn reset_options_page(&self, page: Selection, draft: &mut Draft, undo: &mut om9_core::transaction::UndoPolicy) {
        let Some(factory) = self.options.factory.clone() else { return };
        let (from, to) = (&factory.preferences, &mut draft.preferences);
        match page.page.label {
            "Annotation" | "Dimensions" | "Default" => {
                draft.restyle |= draft.dimension_style != factory.dimension_style;
                draft.dimension_style = factory.dimension_style;
            }
            "Grid" => {
                draft.grid_snap = factory.grid_snap;
                draft.snap_step = factory.snap_step;
                to.look.grid_count = from.look.grid_count;
                to.look.grid_spacing_um = from.look.grid_spacing_um;
                to.look.grid_major_every = from.look.grid_major_every;
            }
            "Appearance" => {
                let grid = to.look;
                to.look = crate::display::ViewLook {
                    grid_count: grid.grid_count,
                    grid_spacing_um: grid.grid_spacing_um,
                    grid_major_every: grid.grid_major_every,
                    ..from.look
                };
                to.interface_percent = from.interface_percent;
            }
            "Files" => to.autosave = from.autosave,
            "General" => *undo = Default::default(),
            "Gumball" => {
                draft.gumball = factory.gumball;
                draft.gumball_settings = factory.gumball_settings;
            }
            "Keyboard" => draft.keyboard = factory.keyboard,
            "Aliases" => draft.aliases = factory.aliases,
            "Modeling Aids" => {
                draft.object_snaps = factory.object_snaps;
                draft.ortho = factory.ortho;
                draft.planar = factory.planar;
                draft.project = factory.project;
                draft.smarttrack = factory.smarttrack;
            }
            "View" => {
                to.zoom_scale = from.zoom_scale;
                to.single_click_maximize = from.single_click_maximize;
            }
            label => {
                let mut from = *from;
                if let (Some(from), Some(to)) = (from.display_mode(label), to.display_mode(label)) {
                    *to.0 = *from.0;
                    *to.1 = *from.1;
                }
            }
        }
    }

    /// Every page except Keyboard and Aliases: a person's own shortcuts are only
    /// cleared from their own page.
    pub(super) fn reset_all_options(&self, draft: &mut Draft, undo: &mut om9_core::transaction::UndoPolicy) {
        for page in DOCUMENT.children.iter().chain(APPLICATION.children).chain(DISPLAY_MODES.children) {
            if ![KEYBOARD.label, ALIASES.label].contains(&page.label) { self.reset_options_page(Selection::of(*page), draft, undo); }
        }
    }

    pub(super) fn apply_interface_size(&self, ctx: &egui::Context) {
        ctx.set_zoom_factor(self.options.preferences.interface_percent as f32 / 100.);
    }

    /// New and opened drawings use the saved dimension style.
    pub(super) fn apply_dimension_defaults(&mut self) {
        let _ = self.controller.set_annotation_style(self.options.preferences.dimension.style());
    }

    pub(super) fn apply_options_draft(&mut self, mut draft: Draft) -> Result<()> {
        draft.preferences.dimension = DimensionDefaults::of(&draft.dimension_style);
        if !draft.preferences.valid() {
            return Err(Error::Invalid("Options values"));
        }
        if !SNAP_STEPS.contains(&draft.snap_step) {
            return Err(Error::Invalid("Grid snap spacing"));
        }
        draft.gumball_settings.validate()?;
        draft.dimension_style.validate()?;
        if draft.restyle {
            let changed = self.controller.restyle_dimensions(&draft.dimension_style)?;
            if changed > 0 { self.transcript.append_history(&format!("Dimension style: {changed} updated")); }
        }
        let aliases = draft.aliases.checked().map_err(|(_, reason)| Error::Io(reason))?;
        self.keyboard.apply(Self::checked_keymap(&draft.keyboard)?)?;
        self.aliases.apply(aliases)?;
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
                ui.separator();
                let look = &mut draft.preferences.look;
                egui::Grid::new("grid-size").num_columns(2).spacing(egui::vec2(24., 6.)).show(ui, |ui| {
                    ui.label("Lines on each side");
                    ui.add(egui::DragValue::new(&mut look.grid_count).range(1..=200));
                    ui.end_row();
                    ui.label("Line spacing (mm)");
                    let mut spacing = f64::from(look.grid_spacing_um) / 1000.;
                    if ui.add(egui::DragValue::new(&mut spacing).range(0.01..=100.).speed(0.05).max_decimals(3)).changed() {
                        look.grid_spacing_um = (spacing * 1000.).round() as u32;
                    }
                    ui.end_row();
                    ui.label("Major line every");
                    ui.add(egui::DragValue::new(&mut look.grid_major_every).range(1..=100));
                    ui.end_row();
                });
                ui.weak(format!("Grid size: {} mm", 2. * f64::from(look.grid_count) * f64::from(look.grid_spacing_um) / 1000.));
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
            "Annotation" | "Dimensions" | "Default" => {
                let before = draft.dimension_style.clone();
                let style = &mut draft.dimension_style;
                ui.label("Size of dimension text and arrows. Kept for the next session.");
                egui::Grid::new("dimension-default-fields").show(ui, |ui| {
                    ui.label("Text height (mm)");
                    let height = ui.add(egui::DragValue::new(&mut style.height_mm).range(0.001..=1e6).speed(0.05));
                    ui.ctx().data_mut(|data| data.insert_temp(egui::Id::new("options-text-height-rect"), height.rect));
                    ui.end_row();
                    ui.label("Arrow size (mm)");
                    ui.add(egui::DragValue::new(&mut style.arrow_mm).range(0.001..=1e6).speed(0.05));
                    ui.end_row();
                    ui.label("Display precision");
                    ui.add(egui::DragValue::new(&mut style.precision).range(0..=8));
                    ui.end_row();
                    ui.label("Units");
                    egui::ComboBox::from_id_salt("dimension-units").selected_text(unit_name(style.unit)).show_ui(ui, |ui| {
                        use om9_core::geometry::Unit;
                        for unit in [None, Some(Unit::Millimeter), Some(Unit::Centimeter), Some(Unit::Inch)] {
                            ui.selectable_value(&mut style.unit, unit, unit_name(unit));
                        }
                    });
                    ui.end_row();
                    ui.label("Show the unit after the number");
                    let mut show = !style.hide_unit;
                    ui.checkbox(&mut show, "");
                    style.hide_unit = !show;
                    ui.end_row();
                    ui.label("Model space scale");
                    ui.add(egui::DragValue::new(&mut style.scale).range(0.001..=1e6));
                    ui.end_row();
                });
                if draft.dimension_style != before { draft.restyle = true; }
                ui.checkbox(&mut draft.restyle, "Also change the dimensions already in this drawing");
            }
            "Appearance" => appearance_page(ui, &mut draft.preferences),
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
            label @ ("Wireframe" | "Shaded" | "Ghosted") => {
                if let Some((grid, objects)) = draft.preferences.display_mode(label) {
                    display_mode_page(ui, grid, objects);
                }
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

/// A display mode added later gets the same page.
fn display_mode_page(ui: &mut egui::Ui, grid: &mut crate::display::GridVisibility, objects: &mut crate::display::ObjectStyle) {
    ui.strong("Grid");
    ui.horizontal(|ui| {
        ui.checkbox(&mut grid.lines, "Show grid lines");
        ui.checkbox(&mut grid.axes, "Show grid axes");
    });
    ui.separator();
    ui.strong("Points");
    ui.checkbox(&mut objects.points, "Show points");
    egui::Grid::new("display-points").num_columns(2).spacing(egui::vec2(24., 6.)).show(ui, |ui| {
        ui.label("Point size");
        let size = ui.add(egui::DragValue::new(&mut objects.point_px).range(2..=20).suffix(" px").speed(0.1));
        ui.ctx().data_mut(|data| data.insert_temp(egui::Id::new("options-point-size-rect"), size.rect));
        ui.end_row();
        ui.label("Edit and control point size");
        ui.add(egui::DragValue::new(&mut objects.grip_px).range(3..=20).suffix(" px").speed(0.1));
        ui.end_row();
    });
    for (title, show, line) in [
        ("Curves", "Show curves", &mut objects.curves),
        ("Surfaces", "Show surface edges and isocurves", &mut objects.surfaces),
        ("Meshes", "Show mesh wires", &mut objects.meshes),
    ] {
        ui.separator();
        ui.strong(title);
        ui.horizontal(|ui| {
            ui.checkbox(&mut line.show, show);
            ui.add_space(12.);
            ui.label("Line width");
            ui.add_enabled(line.show, egui::DragValue::new(&mut line.width).range(1..=8).speed(0.05));
        });
    }
}

fn appearance_page(ui: &mut egui::Ui, draft: &mut Preferences) {
    ui.strong("Size");
    egui::Grid::new("appearance-sizes").num_columns(2).spacing(egui::vec2(24., 6.)).show(ui, |ui| {
        ui.label("Text and interface");
        ui.add(egui::DragValue::new(&mut draft.interface_percent).range(80..=160).suffix(" %"));
        ui.end_row();
    });
    ui.separator();
    ui.strong("Viewport colors");
    egui::Grid::new("appearance-colors").num_columns(2).spacing(egui::vec2(24., 6.)).show(ui, |ui| {
        let look = &mut draft.look;
        for (label, color) in [
            ("Background", &mut look.background),
            ("Shaded background", &mut look.shaded_background),
            ("Selected objects", &mut look.selected),
            ("Grid lines", &mut look.grid_minor),
            ("Major grid lines", &mut look.grid_major),
            ("X axis", &mut look.axis_x),
            ("Y axis", &mut look.axis_y),
            ("Z axis", &mut look.axis_z),
        ] {
            ui.label(label);
            ui.color_edit_button_srgb(color);
            ui.end_row();
        }
    });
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
const FILES: Page = leaf("Files");
const KEYBOARD: Page = leaf("Keyboard");
const ALIASES: Page = leaf("Aliases");
const DISPLAY_MODES: Page = Page { label: "Display Modes", children: &[leaf("Wireframe"), leaf("Shaded"), leaf("Ghosted")] };
const VIEW: Page = Page { label: "View", children: &[DISPLAY_MODES, leaf("OpenGL")] };
const DIMENSIONS: Page = Page { label: "Dimensions", children: &[leaf("Default")] };
const DOCUMENT: Page = Page {
    label: "Document Properties",
    children: &[Page { label: "Annotation", children: &[DIMENSIONS] }, leaf("Grid"), leaf("Units")],
};
const APPLICATION: Page = Page {
    label: "OM9 Options",
    children: &[ALIASES, leaf("Appearance"), FILES, GENERAL, leaf("Gumball"), KEYBOARD, leaf("Modeling Aids"), VIEW],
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

    pub(super) fn is_aliases(self) -> bool {
        self.page.label == ALIASES.label
    }

    pub(super) fn is_files(self) -> bool {
        self.page.label == FILES.label
    }

    /// Pages that only show information have nothing to reset.
    pub(super) fn can_reset(self) -> bool {
        !matches!(self.page.label, "Document Properties" | "OM9 Options" | "Units" | "OpenGL" | "Display Modes")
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

pub(super) fn aliases() -> Selection {
    Selection::of(ALIASES)
}

/// A page by the name Rhino's `OptionsPage` gives it.
pub(super) fn named(name: &str) -> Option<Selection> {
    DOCUMENT.children.iter().chain(APPLICATION.children).chain(VIEW.children)
        .find(|page| page.label.replace(' ', "").eq_ignore_ascii_case(&name.replace(' ', ""))).map(|page| Selection::of(*page))
}

pub(super) fn general() -> Selection {
    Selection::of(GENERAL)
}

pub(super) fn document_properties() -> Selection {
    Selection::of(DOCUMENT)
}
