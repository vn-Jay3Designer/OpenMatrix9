// SPDX-License-Identifier: LGPL-2.1-or-later
//! Floating panels and viewport previews/VCH handles for Channel Builder, Micro Prong Cutter,
//! Bright Cut Channel, and Bright Cutter (`OM9-L2-04-17`, manual book 2 pp. 280–286).

use eframe::egui;
use om9_core::cutters::{
    boolean::{BooleanMode, CutterKeep},
    channel::{ChannelEnd, ChannelExtType},
    microprong::MicroProngMode,
};
use om9_core::geometry::Transform;
use om9_scene::camera::Viewport;

use super::MatrixApp;
use crate::session::channel_cutters::RowTool;

const WIRE: egui::Color32 = egui::Color32::from_rgb(122, 224, 152);
const CUT_WIRE: egui::Color32 = egui::Color32::from_rgb(245, 194, 118);

fn number_row(ui: &mut egui::Ui, label: &str, value: &mut f64, suffix: &str) -> bool {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(
                egui::DragValue::new(value)
                    .speed(0.25)
                    .suffix(suffix)
                    .max_decimals(2),
            )
            .changed()
        })
        .inner
    })
    .inner
}

fn toggle_row(ui: &mut egui::Ui, label: &str, value: &mut bool) -> bool {
    ui.checkbox(value, label).changed()
}

fn choice_row<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    label: &str,
    id: &str,
    value: &mut T,
    all: &[T],
    name: fn(T) -> &'static str,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(id).selected_text(name(*value)).show_ui(ui, |ui| {
            for choice in all {
                if ui.selectable_label(*value == *choice, name(*choice)).clicked() {
                    *value = *choice;
                    changed = true;
                }
            }
        });
    });
    changed
}

fn cap_row(ui: &mut egui::Ui, label: &str, id: &str, value: &mut ChannelEnd) -> bool {
    choice_row(ui, label, id, value, &ChannelEnd::ALL, ChannelEnd::label)
}

fn ext_row(ui: &mut egui::Ui, label: &str, id: &str, value: &mut ChannelExtType) -> bool {
    choice_row(ui, label, id, value, &ChannelExtType::ALL, ChannelExtType::label)
}

/// Start and End with Mirror and Flip AB: End is its own only while Mirror is off.
fn ends_rows(ui: &mut egui::Ui, start: &mut f64, end: &mut f64, mirror: &mut bool, flip: &mut bool) -> bool {
    let mut changed = number_row(ui, "Start", start, " mm");
    if !*mirror {
        changed |= number_row(ui, "End", end, " mm");
    }
    ui.horizontal(|ui| {
        changed |= toggle_row(ui, "Mirror", mirror);
        if !*mirror {
            changed |= toggle_row(ui, "Flip AB", flip);
        }
    });
    changed
}

impl MatrixApp {
    /// Draw live wireframe previews for the active Channel / Micro Prong / Bright Cut session.
    pub(super) fn row_cutters_preview_ui(
        &self,
        ui: &egui::Ui,
        view: &om9_scene::workspace::ViewState,
        viewport: Viewport,
        rect: egui::Rect,
    ) {
        let Some(session) = self.controller.row_cutter_session() else {
            return;
        };
        let Ok(projector) = view.camera.projector(viewport) else {
            return;
        };
        let painter = ui.painter_at(rect);
        let identity = Transform::identity();
        let cutter_stroke = egui::Stroke::new(1.25, WIRE);
        for mesh in &session.cutters {
            let edges = super::gem::gem_preview_edges(mesh);
            for [a, b] in
                super::gem::gem_preview_segments_with_edges(mesh, &identity, &projector, &edges)
            {
                painter.line_segment([a, b], cutter_stroke);
            }
        }
        for cut in &session.cuts {
            let cut_stroke = egui::Stroke::new(1.1, CUT_WIRE);
            let edges = super::gem::gem_preview_edges(&cut.result);
            for [a, b] in
                super::gem::gem_preview_segments_with_edges(&cut.result, &identity, &projector, &edges)
            {
                painter.line_segment([a, b], cut_stroke);
            }
        }
        let hud_text = if session.pick_gems && session.stones.is_empty() {
            "Pick Gem(s) in viewport".to_owned()
        } else if session.pick_surface && session.targets.is_empty() {
            "Pick Target Surface(s) in viewport".to_owned()
        } else {
            format!(
                "{} · {} stone(s) · {:.2} mm³",
                session.tool.label(),
                session.stones.len(),
                session.total_volume_mm3()
            )
        };
        let hud_pos = egui::pos2(rect.right() - 12.0, rect.top() + 10.0);
        let galley = ui.fonts_mut(|f| {
            f.layout_no_wrap(hud_text, egui::FontId::proportional(11.5), WIRE)
        });
        let bg = egui::Rect::from_min_size(
            egui::pos2(hud_pos.x - galley.size().x - 14.0, hud_pos.y),
            galley.size() + egui::vec2(14.0, 8.0),
        );
        painter.rect_filled(bg, 4.0, egui::Color32::from_rgba_unmultiplied(18, 26, 22, 200));
        painter.rect_stroke(
            bg,
            4.0,
            egui::Stroke::new(1.0, WIRE.gamma_multiply(0.45)),
            egui::StrokeKind::Inside,
        );
        painter.galley(bg.min + egui::vec2(7.0, 4.0), galley, WIRE);
    }

    /// Interactive VCH handles for row cutters on the first stone.
    pub(super) fn row_cutters_handles_ui(
        &mut self,
        ui: &mut egui::Ui,
        view: &om9_scene::workspace::ViewState,
        viewport: Viewport,
        rect: egui::Rect,
    ) {
        let Some(session) = self.controller.row_cutter_session() else {
            return;
        };
        if session.pick_gems && session.stones.is_empty() || session.pick_surface && session.targets.is_empty() {
            return;
        }
        let Some(stone) = session.stones.first().cloned() else {
            return;
        };
        let (r, wide) = (stone.spec.length_mm * 0.5, stone.spec.width_mm * 0.5);
        let pavilion = stone.spec.pavilion_depth_mm + stone.spec.girdle_mm * 0.5;
        let crown = stone.spec.crown_height_mm + stone.spec.girdle_mm * 0.5;
        let yellow = egui::Color32::from_rgb(245, 224, 72);
        let orange = egui::Color32::from_rgb(245, 168, 76);
        let violet = egui::Color32::from_rgb(176, 108, 245);
        let handles: Vec<(&'static str, &str, [f64; 3], egui::Color32)> = match session.tool {
            RowTool::ChannelBuilder => {
                let c = &session.channel;
                vec![
                    ("ch_width", "Width", [0.0, wide * c.width_percent / 100.0, c.z_offset_mm], yellow),
                    ("ch_height", "Height", [0.0, 0.0, c.z_offset_mm - pavilion * c.height_percent / 100.0], yellow),
                    ("ch_z", "Z Offset", [-r * 0.5, 0.0, c.z_offset_mm], yellow),
                    ("ch_ext", "Extension", [-r - c.extension_a_mm, 0.0, c.z_offset_mm], yellow),
                    ("ch_cap", "Cap Length", [-r - c.extension_a_mm - c.cap_length_a_mm, 0.0, c.z_offset_mm + crown], orange),
                ]
            }
            RowTool::MicroProng => {
                let m = &session.microprong;
                let half = (r - m.width_adjustment_mm * 0.5).max(0.05);
                let mid = if m.middle_width_mm > 0.0 { m.middle_width_mm * 0.5 } else { half };
                let reach = wide + m.length_mm;
                vec![
                    ("mp_len", "Length", [0.0, reach, -m.drop_mm], yellow),
                    ("mp_drop", "Drop", [0.0, 0.0, -m.drop_mm], yellow),
                    ("mp_height", "Height", [0.0, 0.0, -m.height_mm - m.drop_mm], yellow),
                    ("mp_mid_w", "Middle Width", [mid, 0.0, -m.drop_mm], orange),
                    ("mp_w_adj", "Width Adjustment", [half, reach, -m.drop_mm], yellow),
                    ("mp_bend", "Bend", [0.0, -reach, -m.bend_mm - m.drop_mm], orange),
                    ("mp_start", "Start", [-half - m.start_mm, 0.0, -m.drop_mm], violet),
                ]
            }
            RowTool::BrightCutChannel => {
                let b = &session.bright;
                vec![
                    ("br_height", "Height", [0.0, 0.0, crown + b.height_mm], yellow),
                    ("br_depth", "Depth", [0.0, 0.0, -b.depth_mm], orange),
                    ("br_out", "Outside", [0.0, wide + b.outside_mm, 0.0], yellow),
                    ("br_space", "Spacing", [0.0, -b.spacing_mm * 0.5, 0.0], yellow),
                    ("br_taper", "Taper", [0.0, 0.0, -b.taper_mm], orange),
                    ("br_start", "Start", [-r, wide + b.outside_mm + b.start_mm, 0.0], violet),
                ]
            }
            RowTool::BrightCutter => {
                let b = &session.bright;
                let x = b.length_mm * b.scale_2d_percent / 100.0;
                let (sin, cos) = b.rotation_deg.to_radians().sin_cos();
                vec![
                    ("br_height", "Height", [0.0, 0.0, crown + b.height_mm], yellow),
                    ("br_depth", "Depth", [0.0, 0.0, -b.depth_mm], yellow),
                    ("br_len", "Length", [x * cos, x * sin, 0.0], yellow),
                    ("br_scale", "2D Scale", [-x * sin, x * cos, 0.0], orange),
                ]
            }
        };

        let painter = ui.painter_at(rect);
        let mut active_drag: Option<(&'static str, f64, f64)> = None;
        for (tag, tip, local_pt, color) in handles {
            let Ok(world) = stone.placement.point(local_pt) else {
                continue;
            };
            let Ok(Some(proj)) = view.camera.project(world, viewport) else {
                continue;
            };
            let pos = egui::pos2(proj.screen[0] as f32, proj.screen[1] as f32);
            if !rect.contains(pos) {
                continue;
            }
            let resp = ui.interact(
                egui::Rect::from_center_size(pos, egui::vec2(14.0, 14.0)),
                egui::Id::new(("row_cutter_vch", view.id.title(), tag)),
                egui::Sense::drag(),
            );
            painter.circle_filled(
                pos,
                5.0,
                if resp.hovered() || resp.dragged() { egui::Color32::WHITE } else { color },
            );
            painter.circle_stroke(pos, 5.5, egui::Stroke::new(1.5, egui::Color32::from_rgb(20, 24, 28)));
            if resp.dragged() {
                let d = resp.drag_delta();
                active_drag = Some((tag, d.x as f64, d.y as f64));
            }
            resp.on_hover_text(tip);
        }

        if let Some((tag, dx, dy)) = active_drag
            && let Some(s) = self.controller.row_cutter_session_mut()
        {
            let before = s.clone();
            match tag {
                "ch_width" => s.channel.width_percent = (s.channel.width_percent + dx).clamp(5.0, 300.0),
                "ch_height" => s.channel.height_percent = (s.channel.height_percent + dy).clamp(5.0, 500.0),
                "ch_z" => s.channel.z_offset_mm = (s.channel.z_offset_mm - dy * 0.02).clamp(-10.0, 10.0),
                "ch_ext" => s.channel.extension_a_mm = (s.channel.extension_a_mm - dx * 0.02).clamp(0.0, 20.0),
                "ch_cap" => s.channel.cap_length_a_mm = (s.channel.cap_length_a_mm - dx * 0.02).clamp(0.0, 20.0),
                "mp_len" => s.microprong.length_mm = (s.microprong.length_mm + dx * 0.02).clamp(0.0, 10.0),
                "mp_drop" => s.microprong.drop_mm = (s.microprong.drop_mm + dy * 0.02).clamp(-5.0, 5.0),
                "mp_height" => s.microprong.height_mm = (s.microprong.height_mm + dy * 0.02).clamp(0.05, 10.0),
                "mp_mid_w" => s.microprong.middle_width_mm = (s.microprong.middle_width_mm + dx * 0.02).clamp(0.0, 10.0),
                "mp_w_adj" => s.microprong.width_adjustment_mm = (s.microprong.width_adjustment_mm - dx * 0.02).clamp(0.0, 5.0),
                "mp_bend" => s.microprong.bend_mm = (s.microprong.bend_mm + dy * 0.02).clamp(-5.0, 5.0),
                "mp_start" => s.microprong.start_mm = (s.microprong.start_mm - dx * 0.02).clamp(-5.0, 5.0),
                "br_height" => s.bright.height_mm = (s.bright.height_mm - dy * 0.02).clamp(0.0, 10.0),
                "br_depth" => s.bright.depth_mm = (s.bright.depth_mm + dy * 0.02).clamp(-5.0, 5.0),
                "br_out" => s.bright.outside_mm = (s.bright.outside_mm + dx * 0.02).clamp(-5.0, 10.0),
                "br_space" => s.bright.spacing_mm = (s.bright.spacing_mm + dx * 0.02).clamp(0.0, 10.0),
                "br_taper" => s.bright.taper_mm = (s.bright.taper_mm + dy * 0.05).clamp(0.0, 50.0),
                "br_start" => s.bright.start_mm = (s.bright.start_mm + dx * 0.02).clamp(-5.0, 5.0),
                "br_len" => s.bright.length_mm = (s.bright.length_mm + dx * 0.02).clamp(0.05, 20.0),
                "br_scale" => s.bright.scale_2d_percent = (s.bright.scale_2d_percent - dy).clamp(1.0, 1000.0),
                _ => {}
            }
            if s.recompute().is_err() {
                *s = before;
            }
        }
    }

    pub(super) fn row_cutters_panel_ui(&mut self, ui: &mut egui::Ui) {
        let Some(snapshot) = self.controller.row_cutter_session().cloned() else {
            return;
        };
        let mut channel = snapshot.channel;
        let mut microprong = snapshot.microprong;
        let mut bright = snapshot.bright;
        let mut boolean = snapshot.boolean;
        let mut keep = snapshot.keep;
        let mut pick_gems = snapshot.pick_gems;
        let mut pick_surface = snapshot.pick_surface;
        let mut dirty = false;
        let mut do_reset = false;
        let mut do_apply = false;
        let mut do_cancel = false;
        let mut do_load_gems = false;
        let mut do_load_targets = false;

        ui.horizontal(|ui| {
            ui.strong(snapshot.tool.label());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(format!("{} stone(s)", snapshot.stones.len()));
            });
        });
        ui.separator();

        // Gem & Surface picking strip.
        ui.horizontal(|ui| {
            if ui.button("Load Gems").clicked() {
                do_load_gems = true;
            }
            if ui.selectable_label(pick_gems, if pick_gems { "Picking…" } else { "Pick Gem" }).clicked() {
                pick_gems = !pick_gems;
                if pick_gems {
                    pick_surface = false;
                }
            }
            if ui.button("Load Target").clicked() {
                do_load_targets = true;
            }
            if ui.selectable_label(pick_surface, if pick_surface { "Picking…" } else { "Pick Srf" }).clicked() {
                pick_surface = !pick_surface;
                if pick_surface {
                    pick_gems = false;
                }
            }
        });
        ui.separator();

        egui::ScrollArea::vertical().max_height(335.0).show(ui, |ui| match snapshot.tool {
            RowTool::ChannelBuilder => {
                dirty |= number_row(ui, "Width", &mut channel.width_percent, "%");
                dirty |= number_row(ui, "Height", &mut channel.height_percent, "%");
                dirty |= number_row(ui, "Z Offset", &mut channel.z_offset_mm, " mm");
                ui.separator();
                ui.horizontal(|ui| {
                    dirty |= toggle_row(ui, "Mirror", &mut channel.mirror);
                    ui.add_enabled_ui(!channel.mirror, |ui| {
                        dirty |= toggle_row(ui, "Flip AB", &mut channel.flip);
                    });
                });
                let both = channel.mirror;
                let names = |a: &'static str, one: &'static str| if both { one } else { a };
                dirty |= number_row(ui, names("Extension A", "Extension"), &mut channel.extension_a_mm, " mm");
                dirty |= number_row(ui, names("Cap Length A", "Cap Length"), &mut channel.cap_length_a_mm, " mm");
                dirty |= number_row(ui, names("Cap Scale A", "Cap Scale"), &mut channel.cap_scale_a_percent, "%");
                dirty |= cap_row(ui, names("Cap A", "Cap"), "channel_cap_a", &mut channel.cap_a);
                dirty |= ext_row(ui, names("Ext Type A", "Ext Type"), "channel_ext_a", &mut channel.ext_type_a);
                if !both {
                    dirty |= number_row(ui, "Extension B", &mut channel.extension_b_mm, " mm");
                    dirty |= number_row(ui, "Cap Length B", &mut channel.cap_length_b_mm, " mm");
                    dirty |= number_row(ui, "Cap Scale B", &mut channel.cap_scale_b_percent, "%");
                    dirty |= cap_row(ui, "Cap B", "channel_cap_b", &mut channel.cap_b);
                    dirty |= ext_row(ui, "Ext Type B", "channel_ext_b", &mut channel.ext_type_b);
                }
                ui.separator();
                dirty |= number_row(ui, "Corner Angle", &mut channel.corner_angle, "");
                dirty |= toggle_row(ui, "Tweak Corners", &mut channel.tweak_corners);
                dirty |= toggle_row(ui, "Middle Profile", &mut channel.middle_profile);
                dirty |= toggle_row(ui, "Closed", &mut channel.closed);
            }
            RowTool::MicroProng => {
                ui.horizontal(|ui| {
                    ui.label("Mode");
                    for mode in MicroProngMode::ALL {
                        if ui.selectable_label(microprong.mode == mode, mode.label()).clicked()
                            && microprong.mode != mode
                        {
                            microprong.mode = mode;
                            dirty = true;
                        }
                    }
                });
                ui.separator();
                dirty |= number_row(ui, "Drop", &mut microprong.drop_mm, " mm");
                dirty |= number_row(ui, "Middle Width", &mut microprong.middle_width_mm, " mm");
                dirty |= number_row(ui, "Width Adjustment", &mut microprong.width_adjustment_mm, " mm");
                dirty |= number_row(ui, "Height", &mut microprong.height_mm, " mm");
                dirty |= number_row(ui, "Bend", &mut microprong.bend_mm, " mm");
                dirty |= number_row(ui, "Length", &mut microprong.length_mm, " mm");
                dirty |= ends_rows(ui, &mut microprong.start_mm, &mut microprong.end_mm, &mut microprong.mirror, &mut microprong.flip);
            }
            RowTool::BrightCutChannel => {
                dirty |= number_row(ui, "Height", &mut bright.height_mm, " mm");
                dirty |= number_row(ui, "Spacing", &mut bright.spacing_mm, " mm");
                dirty |= number_row(ui, "Taper", &mut bright.taper_mm, " mm");
                dirty |= number_row(ui, "Depth", &mut bright.depth_mm, " mm");
                dirty |= number_row(ui, "Outside", &mut bright.outside_mm, " mm");
                dirty |= ends_rows(ui, &mut bright.start_mm, &mut bright.end_mm, &mut bright.mirror, &mut bright.flip);
            }
            RowTool::BrightCutter => {
                dirty |= number_row(ui, "Angle", &mut bright.rotation_deg, "°");
                dirty |= number_row(ui, "Cut Angle", &mut bright.cut_angle_deg, "°");
                dirty |= number_row(ui, "Depth", &mut bright.depth_mm, " mm");
                dirty |= number_row(ui, "Height", &mut bright.height_mm, " mm");
                dirty |= number_row(ui, "Length", &mut bright.length_mm, " mm");
                dirty |= number_row(ui, "2D Scale", &mut bright.scale_2d_percent, "%");
            }
        });

        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Boolean");
            egui::ComboBox::from_id_salt("row_cutter_boolean")
                .selected_text(boolean.label())
                .show_ui(ui, |ui| {
                    for mode in BooleanMode::ALL {
                        if ui.selectable_label(boolean == mode, mode.label()).clicked()
                            && boolean != mode
                        {
                            boolean = mode;
                            dirty = true;
                        }
                    }
                });
            ui.label("Preserve");
            egui::ComboBox::from_id_salt("row_cutter_keep")
                .selected_text(keep.label())
                .show_ui(ui, |ui| {
                    for choice in [CutterKeep::Preserve, CutterKeep::Remove] {
                        if ui.selectable_label(keep == choice, choice.label()).clicked()
                            && keep != choice
                        {
                            keep = choice;
                            dirty = true;
                        }
                    }
                });
        });

        if !snapshot.message.is_empty() {
            ui.small(&snapshot.message);
        }

        ui.horizontal(|ui| {
            if ui.button("Reset").clicked() {
                do_reset = true;
            }
            if ui.button("Cancel").clicked() {
                do_cancel = true;
            }
            if ui.button("Apply").clicked() {
                do_apply = true;
            }
        });

        if let Some(session) = self.controller.row_cutter_session_mut() {
            session.pick_gems = pick_gems;
            session.pick_surface = pick_surface;
        }
        if do_cancel {
            self.controller.row_cutter_cancel();
            return;
        }
        if do_reset {
            if let Some(session) = self.controller.row_cutter_session_mut() {
                let _ = session.reset();
            }
            return;
        }
        if do_load_gems {
            let _ = self.controller.row_cutter_load_selected_gems();
        }
        if do_load_targets {
            let _ = self.controller.row_cutter_load_selected_targets();
        }
        if dirty {
            if let Some(session) = self.controller.row_cutter_session_mut() {
                let before = session.clone();
                if boolean.cuts() && session.targets.is_empty() {
                    // Turning the Boolean on asks for the surface first, as the manual says.
                    boolean = BooleanMode::Off;
                    session.pick_surface = true;
                }
                session.channel = channel;
                session.microprong = microprong;
                session.bright = bright;
                session.boolean = boolean;
                session.keep = keep;
                if let Err(error) = session.recompute() {
                    *session = before;
                    session.message = error.to_string();
                }
            }
        }
        if do_apply {
            let _ = self.controller.row_cutter_commit();
        }
    }
}
