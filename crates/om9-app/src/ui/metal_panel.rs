// SPDX-License-Identifier: LGPL-2.1-or-later
//! Metal Weights panel (Tools > Metal Weights, `OM9-L2-04-19`): the welded body, every metal with
//! gram / chỉ / DWT / price per chỉ / amount, per-part shares, stones, the item total and the
//! order list. Heavy work (weld, volumes, price fetch) runs off the UI thread.
use super::{MatrixApp, theme};
use crate::session::{
    measure::Measurement,
    metal::MetalReportKind,
    metal_price::{ImageInput, OrderItem, PriceOrigin},
};
use eframe::egui::{self, Color32, RichText};
use om9_core::metal_price::PriceSource;
use om9_core::metal_table::{DEFAULT_PINNED, DensitySet, METAL_TABLE, MetalGroup, spec};
use om9_core::metal_weight::{GRAMS_PER_CHI, MassBreakdown, grams_to_chi};

/// Bold yellow for prices older than one hour.
const STALE: Color32 = Color32::from_rgb(255, 214, 10);
const BAR: Color32 = Color32::from_rgb(74, 144, 217);
const SECTION: Color32 = Color32::from_rgb(253, 196, 64);

/// Rows listed before "show all": the karats the shop works with, plus anything pinned.
const MAIN_ROWS: &[&str] = &[
    "gold_8k_yellow", "gold_10k_yellow", "gold_14k_yellow", "gold_18k_yellow",
    "gold_8k_white", "gold_10k_white", "gold_14k_white", "gold_18k_white",
    "gold_8k_rose", "gold_10k_rose", "gold_14k_rose", "gold_18k_rose",
    "sterling_silver", "platinum_950", "platinum_950_ru",
];

fn chi(grams: f64) -> f64 {
    grams_to_chi(grams).unwrap_or(grams / GRAMS_PER_CHI)
}

fn format_chi(grams: f64) -> String {
    format!("{:.3}", chi(grams))
}

/// 9146000 → "9.146.000" (đồng).
fn money(value: f64) -> String {
    let digits = format!("{:.0}", value.max(0.0));
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 { out.push('.'); }
        out.push(c);
    }
    out
}

fn parse_money(text: &str) -> Option<f64> {
    let clean: String = text.chars().filter(char::is_ascii_digit).collect();
    clean.parse::<f64>().ok().filter(|v| *v > 0.0)
}

/// "Vàng vàng 18K (18KY)", "Vàng vàng 8K (tính thêm)", or the user material's own name.
fn row_name(id: &str, fallback: &str, vi: bool) -> String {
    let Some(spec) = spec(id) else { return fallback.to_owned() };
    let code = spec.mt9_name.rsplit(':').next().unwrap_or("").trim();
    if !code.is_empty() && !spec.name(vi).contains(&format!("({code})")) && code != spec.name_en {
        format!("{} ({code})", spec.name(vi))
    } else if spec.mt9.is_none() {
        format!("{} ({})", spec.name(vi), if vi { "tính thêm" } else { "computed" })
    } else {
        spec.name(vi).to_owned()
    }
}

use crate::quote_sheet::{stone_material as material_name, stone_shape as shape_name};

fn group_key(group: MetalGroup) -> &'static str {
    match group {
        MetalGroup::Yellow => "y", MetalGroup::White => "w", MetalGroup::Rose => "r", MetalGroup::Green => "g",
        MetalGroup::Silver => "s", MetalGroup::Platinum => "p", MetalGroup::Palladium => "d", MetalGroup::Other => "o",
    }
}

/// Quiet colours that look like the metal, readable on the dark panel.
fn group_tint(key: &str) -> Color32 {
    match key {
        "y" => Color32::from_rgb(222, 184, 74),
        "w" => Color32::from_rgb(214, 220, 228),
        "r" => Color32::from_rgb(232, 158, 140),
        "g" => Color32::from_rgb(184, 196, 110),
        "s" => Color32::from_rgb(178, 192, 204),
        "p" | "d" => Color32::from_rgb(156, 184, 214),
        _ => theme::MUTED,
    }
}

fn karat_text(fineness: u16) -> String { karat_text_of(om9_core::price_reader::QuoteMetal::Gold, fineness) }

/// "750 (18K)" for gold; silver and platinum keep the bare fineness ("925").
fn karat_text_of(metal: om9_core::price_reader::QuoteMetal, fineness: u16) -> String {
    if metal != om9_core::price_reader::QuoteMetal::Gold { return format!("{fineness}"); }
    let karat = match fineness { 990..=1000 => "24K", 900..=929 => "22K", 740..=760 => "18K", 575..=590 => "14K", 405..=420 => "10K", 370..=380 => "9K", 330..=336 => "8K", _ => "" };
    if karat.is_empty() { format!("{fineness}") } else { format!("{fineness} ({karat})") }
}

fn section(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.);
    ui.label(RichText::new(text).strong().color(SECTION));
}

fn part_label(key: &str) -> &str {
    key.rsplit_once(" [").map_or(key, |(label, _)| label)
}

fn format_catalog_csv(catalog: &crate::session::metal::MetalCatalogReport, prices: &crate::session::metal_price::MetalPricing) -> String {
    let mut lines = vec![String::from("Metal;Density(g/cm3);Volume(mm3);Grams(g);Chi;DWT;Price/chi(VND);Amount(VND)")];
    for (name, breakdown) in &catalog.estimates {
        let id = breakdown.entries.first().map(|e| e.material_id.as_str()).unwrap_or("");
        let density = breakdown.entries.first().map(|e| e.density_g_cm3).unwrap_or(0.0);
        let price = prices.price(id).map(|p| p.per_chi);
        lines.push(format!("{name};{density:.3};{:.3};{:.3};{:.3};{:.3};{};{}",
            breakdown.total_volume_mm3, breakdown.total_grams, chi(breakdown.total_grams), breakdown.total_dwt,
            price.map(|p| format!("{p:.0}")).unwrap_or_default(),
            price.map(|p| format!("{:.0}", p * chi(breakdown.total_grams))).unwrap_or_default()));
    }
    lines.join("\n")
}

fn format_report_tsv(report: &crate::session::metal::MetalWeightReport) -> String {
    let mut lines = vec![format!(
        "Total\t{}\t{:.3} mm3\t{:.3} g\t{:.3} dwt\t{:.3} chi\t±{:.3} g",
        report.material_id, report.volume_mm3, report.grams, report.dwt, chi(report.grams), report.uncertainty_grams
    )];
    if !report.parts.is_empty() {
        lines.push(String::from("Object\tMaterial\tVolume(mm3)\tGrams(g)\tDWT\tChi(VN)"));
        for part in &report.parts {
            lines.push(format!("{}\t{}\t{:.3}\t{:.3}\t{:.3}\t{:.3}",
                part.label, part.material_id, part.volume_mm3, part.grams, part.dwt, chi(part.grams)));
        }
    }
    lines.join("\n")
}

impl MatrixApp {
    pub(super) fn metal_weights_panel_ui(&mut self, ui: &mut egui::Ui) {
        let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
        if self.builder_ui.metal_pins.is_none() {
            self.builder_ui.metal_pins = Some(DEFAULT_PINNED.iter().map(|s| (*s).to_owned()).collect());
        }
        // Prices: collect a finished fetch, start one when the table is missing or over an hour old.
        {
            let pricing = self.controller.metal_pricing_mut();
            pricing.poll();
            if pricing.auto_fetch() && pricing.needs_refresh() && !pricing.fetching() && pricing.error.is_none() { pricing.refresh(); }
            if pricing.fetching() { ui.ctx().request_repaint_after(std::time::Duration::from_millis(300)); }
        }
        let summary = self.controller.metal_selection_summary();

        // ── Command bar ────────────────────────────────────────────────────────────────────
        let mut calculate = false;
        let mut close = false;
        let mut export_mesh = false;
        let mut add_order = false;
        #[cfg(feature = "occt-brep")]
        let mut cancel_calculation = false;
        #[cfg(feature = "occt-brep")]
        let busy = self.controller.metal_worker_pending() || self.controller.metal_worker_active();
        #[cfg(not(feature = "occt-brep"))]
        let busy = false;
        let show_catalog = match self.controller.last_metal_kind() {
            Some(MetalReportKind::Catalog) => self.controller.metal_catalog_report().is_some(),
            Some(MetalReportKind::Single) => false,
            None => self.controller.metal_catalog_report().is_some(),
        };
        ui.horizontal_wrapped(|ui| {
            let calc_label = if vi { "▶ Đo" } else { "Calculate" };
            calculate = ui.add_enabled(!busy, theme::apply_button(calc_label)).clicked();
            #[cfg(feature = "occt-brep")]
            if self.controller.metal_worker_pending() {
                cancel_calculation = ui.button(if vi { "Huỷ tính" } else { "Cancel calculation" }).clicked();
            }
            let orders = self.controller.metal_pricing().order.len();
            add_order = ui.add_enabled(show_catalog, egui::Button::new(if vi { format!("+ Thêm vào đơn ({orders})") } else { format!("+ Add to order ({orders})") })).clicked();
            close = ui.button(if vi { "Đóng" } else { "Close" }).clicked();
            #[cfg(feature = "occt-brep")]
            if self.controller.metal_worker_pending() {
                ui.spinner();
                ui.label(if vi { "Đang tính…" } else { "Calculating…" });
            } else if self.controller.metal_worker_active() {
                ui.label(if vi { "Đang huỷ…" } else { "Canceling…" });
            }
        });

        if let Some(err) = self.controller.last_metal_error() {
            ui.add_space(3.);
            ui.colored_label(theme::ERROR, err);
        }

        // ── The item: metal, weight, price and total, big and first ──────────────────────
        self.metal_result_card(ui, vi, show_catalog, add_order);

        // ── Metals ─────────────────────────────────────────────────────────────────────────
        let mut copy_payload = None;
        if show_catalog {
            if let Some(catalog) = self.controller.metal_catalog_report().cloned() {
                copy_payload = Some(format_catalog_csv(&catalog, self.controller.metal_pricing()));
                self.metal_catalog_tables_ui(ui, &catalog, vi, add_order);
            }
        } else if let Some(report) = self.controller.metal_report().cloned() {
            copy_payload = Some(format_report_tsv(&report));
            self.metal_single_report_ui(ui, &report, vi);
        } else {
            ui.label(RichText::new(if vi {
                "Chọn khối B-Rep, 3DM hoặc Mesh kín (và đá nếu muốn cân đá) rồi bấm Đo. Các khối chồng nhau được hàn thành 1 khối, phần trùng chỉ tính 1 lần."
            } else {
                "Select closed B-Rep, 3DM or Mesh solids (and stones to weigh them) and click Calculate. Overlapping bodies are welded; shared metal counts once."
            })
            .color(theme::MUTED));
        }
        if !show_catalog { self.metal_stones_ui(ui, vi); }

        ui.horizontal_wrapped(|ui| {
            if let Some(text) = &copy_payload
                && ui.button(if vi { "Sao chép CSV" } else { "Copy CSV" }).clicked()
            {
                ui.ctx().copy_text(text.clone());
                self.status.info(if vi { "Đã sao chép bảng cân nặng" } else { "Copied metal weights table" });
            }
            let orders = self.controller.metal_pricing().order.len();
            if ui.selectable_label(self.builder_ui.metal_order_open, if vi { format!("Xem đơn ({orders} món)") } else { format!("Order ({orders} items)") }).clicked() {
                self.builder_ui.metal_order_open = !self.builder_ui.metal_order_open;
            }
        });
        if self.builder_ui.metal_order_open { self.metal_order_ui(ui, vi); }

        // ── Price source (apart from the results) ────────────────────────────────────────
        let price_open = self.controller.metal_pricing().review.is_some() || self.controller.metal_pricing().error.is_some();
        egui::CollapsingHeader::new(RichText::new(if vi { "Nguồn giá" } else { "Price source" }).strong().color(SECTION))
            .id_salt("metal-price-section").default_open(true).open(price_open.then_some(true))
            .show(ui, |ui| {
                // The price source gets its own row so a narrow panel never pushes it off the edge.
                ui.horizontal_wrapped(|ui| {
                    ui.label(if vi { "Giá:" } else { "Price:" });
                    let mut source = self.controller.metal_pricing().source;
                    egui::ComboBox::from_id_salt("metal-price-source")
                        .selected_text(source.label(vi))
                        .width((ui.available_width() - 40.).clamp(90., 170.))
                        .show_ui(ui, |ui| {
                            for candidate in PriceSource::ALL { ui.selectable_value(&mut source, candidate, candidate.label(vi)); }
                        });
                    if source != self.controller.metal_pricing().source {
                        let result = self.controller.metal_pricing_mut().set_source(source);
                        self.feedback(result);
                    }
                    if !matches!(source, PriceSource::Manual | PriceSource::Image)
                        && ui.add_enabled(!self.controller.metal_pricing().fetching(), egui::Button::new("⟳").small())
                            .on_hover_text(if vi { "Tải lại giá" } else { "Reload prices" }).clicked()
                    {
                        let pricing = self.controller.metal_pricing_mut();
                        pricing.error = None;
                        pricing.refresh();
                    }
                });
                self.metal_price_input_ui(ui, vi);
                self.metal_review_ui(ui, vi);
            });

        // ── Weighing settings ─────────────────────────────────────────────────────────────
        let has_result = self.controller.metal_catalog_report().is_some() || self.controller.metal_report().is_some();
        // Open while there is nothing to show; folded away once a result arrives (the user can
        // open it again), so the numbers stay in view.
        let folded_id = egui::Id::new("metal-settings-folded");
        let folded = ui.ctx().data_mut(|d| d.get_temp::<bool>(folded_id).unwrap_or(false));
        let settings_toggle = (has_result && !folded).then_some(false);
        if has_result && !folded { ui.ctx().data_mut(|d| d.insert_temp(folded_id, true)); }
        egui::CollapsingHeader::new(RichText::new(if vi { "Cài đặt cân" } else { "Weighing settings" }).strong().color(SECTION))
            .id_salt("metal-settings-section").default_open(!has_result).open(settings_toggle)
            .show(ui, |ui| {
        // ── Selection, density set, price source, weld ──────────────────────────────────────
        egui::Frame::new()
            .fill(theme::TOOL_FIELD)
            .stroke(egui::Stroke::new(1., theme::EDGE))
            .corner_radius(4)
            .inner_margin(6)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let sel_text = if summary.total == 0 {
                        if vi { "Chưa chọn vật thể — bấm \"Chỉ lấy kim loại\" hoặc chọn khối kín trong khung nhìn.".to_owned() }
                        else { "No selection — click \"Metal Only\" or pick closed solids in the viewport.".to_owned() }
                    } else if vi {
                        format!("Đang chọn: {} ({} B-Rep · {} 3DM · {} Mesh · {} Instance · {} Đá quý · {} Cutter · {} Khác)",
                            summary.total, summary.breps, summary.native_breps, summary.meshes, summary.instances, summary.gems, summary.cutters, summary.other)
                    } else {
                        format!("Selected: {} ({} B-Rep · {} 3DM · {} Mesh · {} Instance · {} Gems · {} Cutters · {} Other)",
                            summary.total, summary.breps, summary.native_breps, summary.meshes, summary.instances, summary.gems, summary.cutters, summary.other)
                    };
                    ui.label(RichText::new(sel_text).color(theme::MUTED));
                    let filter_hover = if vi {
                        "Lọc giữ lại các khối kim loại (bỏ qua đá quý & đường cong), hoặc chọn toàn bộ kim loại đang hiển thị nếu chưa chọn gì"
                    } else {
                        "Keep only metal solids (exclude gems & curves), or select all visible metal bodies when nothing is selected"
                    };
                    if ui.button(if vi { "Chỉ lấy kim loại" } else { "Metal Only" }).on_hover_text(filter_hover).clicked() {
                        match self.controller.select_metal_candidates() {
                            Ok(count) => {
                                self.controller.set_last_metal_error(None);
                                self.status.info(&if vi { format!("Đã chọn {count} khối kim loại") } else { format!("Selected {count} metal object(s)") });
                            }
                            Err(error) => self.feedback(Err(error)),
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(if vi { "Bộ số:" } else { "Densities:" });
                    let mut set = self.controller.metal_density_set();
                    ui.radio_value(&mut set, DensitySet::Matrix9, if vi { "Giống MT9" } else { "Matrix 9" })
                        .on_hover_text(if vi { "Tỷ trọng đọc từ Matrix 9 (khối 20 mm), cân ra giống MT9" } else { "Matrix 9 densities (20 mm cube)" });
                    ui.radio_value(&mut set, DensitySet::RealAlloy, if vi { "Hợp kim thật" } else { "Real alloy" })
                        .on_hover_text(if vi { "Tỷ trọng tính từ thành phần hợp kim" } else { "Density from the alloy composition" });
                    if set != self.controller.metal_density_set() {
                        let result = self.controller.set_metal_density_set(set);
                        self.feedback(result);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    let mut weld = self.controller.metal_weld();
                    if ui.checkbox(&mut weld, if vi { "Tự hàn khối" } else { "Weld bodies" })
                        .on_hover_text(if vi { "Gộp các khối chồng nhau thành 1 khối kín trước khi cân (phần trùng chỉ tính 1 lần)" }
                            else { "Weld overlapping bodies into one closed body before weighing (shared metal counts once)" })
                        .changed()
                    {
                        self.controller.set_metal_weld(weld);
                    }
                    let mut seats = self.controller.metal_subtract_seats();
                    if ui.add_enabled(weld, egui::Checkbox::new(&mut seats, if vi { "Trừ lỗ ngồi đá" } else { "Subtract stone seats" }))
                        .on_hover_text(if vi { "Khối cắt lỗ ngồi đá (Cutter) đang chọn được trừ khỏi kim loại, không tính là vàng" }
                            else { "Selected stone-seat cutters are taken out of the metal, never weighed" })
                        .changed()
                    {
                        self.controller.set_metal_subtract_seats(seats);
                    }
                });
            });

                #[cfg(feature = "occt-brep")]
                    {
                    let has_weld = self.controller.metal_weld_report().is_some_and(|w| !w.meshes.is_empty());
                    export_mesh = ui.add_enabled(has_weld, egui::Button::new(if vi { "Xuất mesh kiểm tra" } else { "Export check mesh" }))
                        .on_hover_text(if vi { "Ghi khối đã hàn (lưới kiểm tra) ra file STL để mở xem ở phần mềm khác" }
                            else { "Write the welded body (check mesh) as STL to inspect in any viewer" })
                        .clicked();
                }
        // ── Materials (object materials, filters, single material) ──────────────────────────
        egui::CollapsingHeader::new(if vi { "Vật liệu & bộ lọc" } else { "Materials & filters" })
            .id_salt("metal-material-options")
            .default_open(true)
            .show(ui, |ui| {
                // Material mode & density filters.
                // Pinned metals first, then the panel's table order, then user materials.
                let pins = self.builder_ui.metal_pins.clone().unwrap_or_default();
                let rank = |id: &str| {
                    let table = METAL_TABLE.iter().position(|row| row.id.eq_ignore_ascii_case(id)).unwrap_or(usize::MAX);
                    (!pins.contains(id), table)
                };
                let mut materials: Vec<_> = self
                    .controller
                    .metal_registry()
                    .iter()
                    .map(|material| (material.id.clone(), material.name.clone()))
                    .collect();
                materials.sort_by_key(|(id, _)| rank(id));
                let mut use_object_materials = self.controller.metal_panel_object_materials();
                if ui
                    .checkbox(
                        &mut use_object_materials,
                        if vi { "Dùng vật liệu đối tượng" } else { "Use Object Materials" },
                    )
                    .changed()
                {
                    self.controller
                        .set_metal_panel_object_materials(use_object_materials);
                }

                if use_object_materials {
                    ui.label(
                        RichText::new(if self.metal_catalog_path.is_some() {
                            if vi {
                                "Gán khối lượng riêng cho từng vật liệu kết xuất (lưu cho tài liệu này)."
                            } else {
                                "Assign a density to each render material (saved for this document)."
                            }
                        } else if vi {
                            "Gán khối lượng riêng cho từng vật liệu kết xuất (trong phiên này)."
                        } else {
                            "Assign a density to each render material (this session)."
                        })
                        .color(theme::MUTED),
                    );
                    let render_materials: Vec<_> = self
                        .controller
                        .document()
                        .exchange
                        .materials
                        .values()
                        .map(|material| (material.id, material.name.clone()))
                        .collect();
                    if render_materials.is_empty() {
                        ui.label(if vi {
                            "Chưa có vật liệu kết xuất trong tài liệu."
                        } else {
                            "No render materials in this document."
                        });
                    }
                    for (id, name) in render_materials {
                        self.metal_binding_ui(ui, id, &name, &materials);
                    }
                } else {
                    let (mut reference, mut user) = self.controller.metal_panel_filters();
                    ui.horizontal_wrapped(|ui| {
                        let mut gv = false;
                        ui.add_enabled(false, egui::Checkbox::new(&mut gv, "GV"))
                            .on_disabled_hover_text(if vi {
                                "Danh mục vật liệu Gemvision không khả dụng"
                            } else {
                                "Gemvision material catalog is not available"
                            });
                        ui.checkbox(&mut reference, if vi { "Tham chiếu OM9" } else { "OM9 reference" });
                        ui.checkbox(&mut user, if vi { "Người dùng" } else { "User" });
                        ui.add_space(6.);
                        self.controller.set_metal_panel_filters(reference, user);
                        let visible: Vec<_> = materials
                            .iter()
                            .filter(|(id, _)| {
                                if self.controller.metal_registry().is_reference(id) {
                                    reference
                                } else {
                                    user
                                }
                            })
                            .collect();
                        let mut material = self.controller.metal_panel_material().map(str::to_owned);
                        if material.as_ref().is_some_and(|id| {
                            !visible
                                .iter()
                                .any(|(candidate, _)| candidate.eq_ignore_ascii_case(id))
                        }) {
                            material = None;
                            let _ = self.controller.set_metal_panel_material(None);
                        }
                        let all_materials = if vi {
                            "Tất cả vật liệu hiển thị"
                        } else {
                            "All visible materials"
                        };
                        let selected = material
                            .as_ref()
                            .and_then(|id| {
                                visible
                                    .iter()
                                    .find(|(candidate, _)| candidate.eq_ignore_ascii_case(id))
                            })
                            .map(|(_, name)| name.as_str())
                            .unwrap_or(all_materials);
                        egui::ComboBox::from_id_salt("metal-weight-material")
                            .selected_text(selected)
                            .width(210.)
                            .height(360.)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut material, None, all_materials);
                                for (id, name) in visible {
                                    ui.selectable_value(&mut material, Some(id.clone()), name);
                                }
                            });
                        if material.as_deref() != self.controller.metal_panel_material() {
                            let result = self.controller.set_metal_panel_material(material.as_deref());
                            self.feedback(result);
                        }
                    });
                }

            });

        // ── Welded body ────────────────────────────────────────────────────────────────────
        #[cfg(feature = "occt-brep")]
        if let Some(weld) = self.controller.metal_weld_report().cloned() {
            use crate::session::metal_weld::{WeldMethod, WeldStatus};
            ui.label(RichText::new(if vi { "Khối đã hàn" } else { "Welded body" }).strong().color(SECTION));
            ui.horizontal_wrapped(|ui| {
                let ok = weld.status == WeldStatus::Verified;
                ui.label(RichText::new(if ok { "✔" } else { "!" }).color(if ok { theme::ACCENT } else { STALE }));
                ui.label(if vi { format!("{} khối → 1 khối kín", weld.parts.len()) } else { format!("{} bodies → 1 closed body", weld.parts.len()) });
                ui.label(RichText::new("·").color(theme::MUTED));
                ui.label(if vi { "Thể tích" } else { "Volume" });
                ui.label(RichText::new(format!("{} mm³", Measurement::format_value(weld.union_mm3))).strong().color(theme::TITLE));
                if weld.overlap_mm3() > 0.0 {
                    ui.label(RichText::new("·").color(theme::MUTED));
                    ui.label(if vi { "Trùng đã loại" } else { "Overlap removed" });
                    ui.label(RichText::new(format!("{} mm³", Measurement::format_value(weld.overlap_mm3()))).strong());
                }
            });
            if weld.cutters > 0 {
                ui.label(if vi { format!("Lỗ ngồi đá đã trừ: {} khối cắt, {} mm³", weld.cutters, Measurement::format_value(weld.removed_mm3)) }
                    else { format!("Stone seats subtracted: {} cutter(s), {} mm³", weld.cutters, Measurement::format_value(weld.removed_mm3)) });
            }
            let method = match weld.method {
                WeldMethod::Single => if vi { "1 khối, không cần hàn".to_owned() } else { "single body".to_owned() },
                WeldMethod::Disjoint => if vi { "các khối rời nhau, cộng thẳng".to_owned() } else { "separate bodies, summed".to_owned() },
                WeldMethod::Occt { fuzzy_mm } => if vi { format!("NURBS (OCCT), dung sai hàn {fuzzy_mm} mm") } else { format!("NURBS (OCCT), weld tolerance {fuzzy_mm} mm") },
                WeldMethod::RayCast => if vi { "lưới (đo tia), không dùng Boolean".to_owned() } else { "mesh ray cast, no Boolean".to_owned() },
            };
            let check = weld.check_relative().map(|r| if vi { format!(" · kiểm chéo lệch {:.3}%", r * 100.0) } else { format!(" · cross-check {:.3}%", r * 100.0) }).unwrap_or_default();
            let status = if weld.status == WeldStatus::Verified { "" } else if vi { " · CHƯA KHỚP, xem lại khối" } else { " · NOT VERIFIED, check the bodies" };
            ui.label(RichText::new(format!("{}{method}{check}{status} · {} ms", if vi { "Cách: " } else { "Method: " }, weld.elapsed_ms))
                .small().color(theme::MUTED));
        }


            });

        #[cfg(feature = "occt-brep")]
        if cancel_calculation {
            self.controller.cancel_metal_worker();
        }
        if calculate {
            let result = self.controller.calculate_metal_panel();
            self.feedback(result);
            ui.ctx().request_repaint();
        }
        if close {
            self.controller.close_metal_panel();
            return;
        }
        #[cfg(feature = "occt-brep")]
        if export_mesh && let Some(weld) = self.controller.metal_weld_report().cloned() {
            let path = self.controller.active_file_path()
                .map(|p| p.with_extension("metal-check.stl"))
                .unwrap_or_else(|| std::env::temp_dir().join("om9-metal-check.stl"));
            match weld.write_check_stl(&path) {
                Ok(triangles) => { self.status.info(&if vi { format!("Đã ghi mesh kiểm tra ({triangles} tam giác): {}", path.display()) }
                    else { format!("Wrote check mesh ({triangles} triangles): {}", path.display()) }); }
                Err(error) => self.feedback(Err(error)),
            }
        }

        ui.separator();

        // Compact user material catalog editor (keeps all test memory IDs and exact labels).
        let mut add_user = false;
        let mut cancel_edit = false;
        let mut edit_user = None;
        let mut delete_user = None;
        let entries = self.user_metal_catalog.materials.clone();
        egui::CollapsingHeader::new(if vi {
            "Thêm vật liệu riêng"
        } else {
            "Add user material"
        })
        .show(ui, |ui| {
            for entry in &entries {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{} ({} · {:.2} g/cm³)", entry.name, entry.id, entry.density_g_cm3));
                    let edit = ui.small_button(if vi { "Sửa" } else { "Edit" });
                    let delete = ui.small_button(if vi { "Xoá" } else { "Delete" });
                    ui.ctx().memory_mut(|memory| {
                        memory
                            .data
                            .insert_temp(egui::Id::new(("metal-user-edit", &entry.id)), edit.rect);
                        memory
                            .data
                            .insert_temp(egui::Id::new(("metal-user-delete", &entry.id)), delete.rect);
                    });
                    if edit.clicked() {
                        edit_user = Some(entry.clone());
                    }
                    if delete.clicked() {
                        delete_user = Some(entry.id.clone());
                    }
                });
            }
            let mut id_rect = egui::Rect::NOTHING;
            let mut name_rect = egui::Rect::NOTHING;
            let mut density_rect = egui::Rect::NOTHING;
            let mut provenance_rect = egui::Rect::NOTHING;
            egui::Grid::new("metal-user-form")
                .num_columns(4)
                .spacing([6., 4.])
                .show(ui, |ui| {
                    ui.label("ID");
                    id_rect = ui
                        .add_enabled(
                            self.builder_ui.metal_editing.is_none(),
                            egui::TextEdit::singleline(&mut self.builder_ui.metal_user_id)
                                .desired_width(130.),
                        )
                        .rect;
                    ui.label(if vi { "Tên" } else { "Name" });
                    name_rect = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.builder_ui.metal_user_name)
                                .desired_width(150.),
                        )
                        .rect;
                    ui.end_row();

                    ui.label(if vi { "Tỉ trọng (g/cm³)" } else { "Density (g/cm³)" });
                    density_rect = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.builder_ui.metal_user_density)
                                .desired_width(130.),
                        )
                        .rect;
                    ui.label(if vi { "Sai số (%)" } else { "Uncertainty (%)" });
                    ui.add(
                        egui::TextEdit::singleline(&mut self.builder_ui.metal_user_uncertainty)
                            .desired_width(150.),
                    );
                    ui.end_row();

                    ui.label(if vi { "Nguồn" } else { "Density source" });
                    provenance_rect = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.builder_ui.metal_user_provenance)
                                .desired_width(130.),
                        )
                        .rect;
                    if self.metal_catalog_path.is_none() {
                        ui.label(
                            RichText::new(if vi { "Chỉ lưu phiên này" } else { "Session only" })
                                .color(theme::MUTED),
                        );
                    } else {
                        ui.label("");
                    }
                    ui.label("");
                    ui.end_row();
                });
            for (key, rect) in [
                ("id", id_rect),
                ("name", name_rect),
                ("density", density_rect),
                ("provenance", provenance_rect),
            ] {
                ui.ctx().memory_mut(|memory| {
                    memory
                        .data
                        .insert_temp(egui::Id::new(("metal-user-field", key)), rect);
                });
            }
            ui.horizontal_wrapped(|ui| {
                add_user = ui
                    .button(if self.builder_ui.metal_editing.is_some() {
                        if vi { "Lưu thay đổi" } else { "Save changes" }
                    } else if vi {
                        "Lưu vật liệu"
                    } else {
                        "Save material"
                    })
                    .clicked();
                if self.builder_ui.metal_editing.is_some() {
                    cancel_edit = ui
                        .button(if vi { "Huỷ sửa" } else { "Cancel edit" })
                        .clicked();
                }
            });
        });

        if let Some(entry) = edit_user {
            self.builder_ui.metal_user_id = entry.id.clone();
            self.builder_ui.metal_user_name = entry.name;
            self.builder_ui.metal_user_density = entry.density_g_cm3.to_string();
            self.builder_ui.metal_user_provenance = entry.provenance;
            self.builder_ui.metal_user_uncertainty = entry.uncertainty_percent.to_string();
            self.builder_ui.metal_editing = Some(entry.id);
        }
        if let Some(id) = delete_user {
            let result = self.delete_user_metal(&id);
            if result.is_ok()
                && self.builder_ui.metal_editing.as_deref() == Some(id.as_str())
            {
                cancel_edit = true;
            }
            self.feedback(result);
        }
        if cancel_edit {
            self.builder_ui.metal_user_id.clear();
            self.builder_ui.metal_user_name.clear();
            self.builder_ui.metal_user_density.clear();
            self.builder_ui.metal_user_provenance.clear();
            self.builder_ui.metal_user_uncertainty.clear();
            self.builder_ui.metal_editing = None;
        }
        if add_user {
            let editing = self.builder_ui.metal_editing.is_some();
            let result = self
                .builder_ui
                .metal_user_density
                .parse::<f64>()
                .map_err(|_| om9_core::Error::Invalid("metal material density"))
                .and_then(|density| {
                    om9_core::metal_weight::MetalMaterial::new(
                        &self.builder_ui.metal_user_id,
                        &self.builder_ui.metal_user_name,
                        density,
                        om9_core::metal_weight::DensityUnit::GramsPerCubicCentimeter,
                        &self.builder_ui.metal_user_provenance,
                    )
                })
                .and_then(|material| {
                    let text = self.builder_ui.metal_user_uncertainty.trim();
                    let uncertainty = if text.is_empty() {
                        Ok(0.)
                    } else {
                        text.parse::<f64>()
                            .map_err(|_| om9_core::Error::Invalid("metal material uncertainty"))
                    }?;
                    material.with_uncertainty_percent(uncertainty)
                })
                .and_then(|material| {
                    if editing {
                        self.update_user_metal(material)
                    } else {
                        self.add_user_metal(material)
                    }
                });
            if result.is_ok() {
                self.builder_ui.metal_user_id.clear();
                self.builder_ui.metal_user_name.clear();
                self.builder_ui.metal_user_density.clear();
                self.builder_ui.metal_user_provenance.clear();
                self.builder_ui.metal_user_uncertainty.clear();
                self.builder_ui.metal_editing = None;
            }
            self.feedback(result);
        }
    }
}

impl MatrixApp {
    /// The metal table (grouped, pinned rows first), per-part shares, stones and the item total.
    fn metal_catalog_tables_ui(&mut self, ui: &mut egui::Ui, catalog: &crate::session::metal::MetalCatalogReport, vi: bool, _add_order: bool) {
        let by_id: Vec<(String, String, &MassBreakdown)> = catalog.estimates.iter()
            .filter_map(|(name, b)| b.entries.first().map(|e| (e.material_id.clone(), name.clone(), b)))
            .collect();
        let find = |id: &str| by_id.iter().find(|(m, _, _)| m.eq_ignore_ascii_case(id));
        let pins = self.builder_ui.metal_pins.clone().unwrap_or_default();
        self.metal_default_row(catalog);
        let volume = by_id.first().map(|(_, _, b)| b.total_volume_mm3).unwrap_or(0.0);
        let bodies = by_id.first().map(|(_, _, b)| b.entries.len()).unwrap_or(0);

        section(ui, if vi { "SO SÁNH CÁC KIM LOẠI" } else { "ALL METALS COMPARED" });
        ui.label(RichText::new(if vi { format!("Tổng thể tích ({bodies} khối): {} mm³  ({} cm³)", Measurement::format_value(volume), Measurement::format_value(volume / 1000.0)) }
            else { format!("Total Volume ({bodies} object(s)): {} mm³  ({} cm³)", Measurement::format_value(volume), Measurement::format_value(volume / 1000.0)) })
            .color(theme::MUTED));

        // Rows: pinned first, then each colour group in table order, then user materials.
        let mut groups: Vec<(String, Vec<&(String, String, &MassBreakdown)>)> = Vec::new();
        let pinned: Vec<_> = by_id.iter().filter(|(id, _, _)| pins.contains(id)).collect();
        if !pinned.is_empty() { groups.push((if vi { "★ Đang ghim" } else { "★ Pinned" }.to_owned(), pinned)); }
        let mut hidden = 0usize;
        let mut last_group: Option<MetalGroup> = None;
        for row in METAL_TABLE {
            let Some(entry) = find(row.id) else { continue };
            if pins.contains(&entry.0) { continue; }
            if !self.builder_ui.metal_show_all && !MAIN_ROWS.contains(&row.id) { hidden += 1; continue; }
            let label = match row.group {
                MetalGroup::Silver | MetalGroup::Platinum => if vi { "Bạc / Platin" } else { "Silver / Platinum" },
                group => group.label(vi),
            };
            let label = format!("{label}\u{1}{}", group_key(row.group));
            let merge = matches!((last_group, row.group), (Some(MetalGroup::Silver), MetalGroup::Platinum));
            if last_group != Some(row.group) && !merge { groups.push((label.to_owned(), Vec::new())); }
            last_group = Some(row.group);
            if let Some(group) = groups.last_mut() { group.1.push(entry); }
        }
        let user: Vec<_> = by_id.iter().filter(|(id, _, _)| spec(id).is_none() && !pins.contains(id)).collect();
        if !user.is_empty() { groups.push((if vi { "Vật liệu riêng" } else { "User materials" }.to_owned(), user)); }

        let mut toggle_pin = None;
        let mut select = None;
        let mut begin_edit = None;
        let mut commit_edit = None;
        // Narrow panel: drop the DWT column (shown on hover) and shorten long names, so columns
        // never overlap. Narrower still (the default dock width), chỉ goes under the gram and
        // the amount under the price, so all three stay in view without scrolling sideways.
        let width = ui.available_width();
        let compact = width < 600.;
        let narrow = width < 460.;
        let name_width = if narrow { (width * 0.40).clamp(96., 200.) } else if compact { (width * 0.36).clamp(110., 200.) } else { 230. };
        let mut cancel_edit = false;
        egui::ScrollArea::both().id_salt("metal-catalog-results").max_height(300.)
            // Never squeezed to a row or two by a short panel: the panel itself scrolls instead.
            .min_scrolled_height(220.).auto_shrink([false, true]).show(ui, |ui| {
            let columns = if narrow { 3 } else if compact { 5 } else { 6 };
            egui::Grid::new("metal-catalog-table").striped(true).num_columns(columns).spacing([8., 3.]).show(ui, |ui| {
                let headers: Vec<&str> = if narrow {
                    vec![if vi { "Kim loại" } else { "Metal" }, if vi { "Gram · chỉ" } else { "Gram · chỉ" }, if vi { "Giá/chỉ · tiền" } else { "Price · amount" }]
                } else if compact {
                    vec![if vi { "Kim loại" } else { "Metal" }, "Gram", "Chỉ", if vi { "Giá/chỉ" } else { "Price/chỉ" }, if vi { "Thành tiền" } else { "Amount" }]
                } else {
                    vec![if vi { "Kim loại" } else { "Metal" }, "Gram", if vi { "Chỉ" } else { "Chỉ (3.75g)" }, "DWT",
                        if vi { "Giá/chỉ (đ)" } else { "Price/chỉ (VND)" }, if vi { "Thành tiền (đ)" } else { "Amount (VND)" }]
                };
                for header in headers { ui.label(RichText::new(header).strong().color(theme::TITLE)); }
                ui.end_row();
                for (label, rows) in &groups {
                    // Group title: a swatch of the metal's colour and its name (colour is never the only sign).
                    let (text, key) = label.split_once('\u{1}').map_or((label.as_str(), ""), |(t, k)| (t, k));
                    let tint = group_tint(key);
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(10., 10.), egui::Sense::hover());
                        ui.painter().rect_filled(rect, 2., tint);
                        ui.label(RichText::new(text).strong().color(tint));
                    });
                    ui.end_row();
                    for (id, name, breakdown) in rows {
                        let pinned = pins.contains(id);
                        let selected = self.builder_ui.metal_row.as_deref() == Some(id.as_str());
                        let full_name = row_name(id, name, vi);
                        ui.horizontal(|ui| {
                            ui.set_max_width(name_width);
                            let (bar, _) = ui.allocate_exact_size(egui::vec2(3., 14.), egui::Sense::hover());
                            ui.painter().rect_filled(bar, 1., spec(id).map_or(theme::MUTED, |s| group_tint(group_key(s.group))));
                            if ui.add(egui::Button::new(RichText::new(if pinned { "★" } else { "☆" }).color(if pinned { theme::TITLE } else { theme::MUTED })).frame(false))
                                .on_hover_text(if vi { "Ghim lên đầu" } else { "Pin to top" }).clicked() { toggle_pin = Some(id.clone()); }
                            let text = RichText::new(full_name.clone()).color(if pinned || selected { theme::INK } else { theme::MUTED });
                            let response = ui.add(egui::Button::selectable(selected, text).truncate())
                                .on_hover_text(format!("{full_name}\n{}", if vi { "Bấm để đưa xuống Tổng món" } else { "Use this metal for the item total" }));
                            if response.clicked() { select = Some(id.clone()); }
                        });
                        let density = breakdown.entries.first().map(|e| e.density_g_cm3).unwrap_or(0.0);
                        let weight = |ui: &mut egui::Ui| {
                            ui.add(egui::Label::new(RichText::new(format!("{:.3} g", breakdown.total_grams)).strong().color(if pinned { theme::ACCENT } else { theme::INK })).extend())
                                .on_hover_text(format!("±{:.3} g · {density:.3} g/cm³ · {:.2} DWT", breakdown.total_uncertainty_grams, breakdown.total_dwt));
                            let chi_text = if narrow { RichText::new(format!("{} chỉ", format_chi(breakdown.total_grams))).small().color(theme::MUTED) }
                                else { RichText::new(format_chi(breakdown.total_grams)) };
                            ui.label(chi_text).on_hover_text(format!("{:.2} phân (1 chỉ = 3.75 g)", chi(breakdown.total_grams) * 10.0));
                        };
                        if narrow { ui.vertical(weight); } else { weight(ui); }
                        if !compact { ui.label(format!("{:.2}", breakdown.total_dwt)); }
                        let editing = self.builder_ui.metal_price_edit.as_ref().filter(|(e, _)| e == id).map(|(_, t)| t.clone());
                        let price = self.controller.metal_pricing().price(id);
                        let amount = price.map(|p| money(p.per_chi * chi(breakdown.total_grams))).unwrap_or_default();
                        ui.vertical(|ui| {
                        if let Some(mut text) = editing {
                            let response = ui.add(egui::TextEdit::singleline(&mut text).desired_width(if narrow { 72. } else if compact { 80. } else { 96. })
                                .hint_text(if vi { "đ/chỉ" } else { "VND/chỉ" }));
                            // Focus once when the box opens; afterwards Esc cancels and Enter or a
                            // click elsewhere saves, so the box never keeps blinking.
                            if self.builder_ui.metal_price_focus { response.request_focus(); self.builder_ui.metal_price_focus = false; }
                            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                cancel_edit = true;
                            } else if response.lost_focus() {
                                commit_edit = Some((id.clone(), text.clone()));
                            }
                            self.builder_ui.metal_price_edit = Some((id.clone(), text));
                        } else {
                            let (text, color, strong) = match price {
                                Some(p) if p.origin == PriceOrigin::Typed => (money(p.per_chi), theme::TITLE, false),
                                Some(p) if p.stale => (format!("{}{}({})", money(p.per_chi), if narrow { "\n" } else { " " }, if vi { "giá giờ cũ" } else { "old price" }), STALE, true),
                                Some(p) => (money(p.per_chi), theme::INK, false),
                                None => ("—".to_owned(), theme::MUTED, false),
                            };
                            let mut rich = RichText::new(text).color(color);
                            if strong { rich = rich.strong(); }
                            let hover = match price {
                                Some(p) if p.origin == PriceOrigin::Typed => if vi { "Giá tiệm tự nhập. Bấm để sửa, xoá trắng rồi Enter để dùng lại giá online" } else { "Shop price you typed. Click to edit; clear it and press Enter to use the online price" },
                                _ => if vi { "Bấm để nhập giá 1 chỉ của tiệm (Enter lưu, Esc huỷ)" } else { "Click to type the shop price per chỉ (Enter saves, Esc cancels)" },
                            };
                            // A price never breaks inside the number.
                            if ui.add(egui::Button::new(rich).frame(false).wrap_mode(egui::TextWrapMode::Extend)).on_hover_text(hover).clicked() {
                                begin_edit = Some((id.clone(), price.filter(|p| p.origin == PriceOrigin::Typed).map(|p| money(p.per_chi)).unwrap_or_default()));
                            }
                        }
                        if narrow && !amount.is_empty() { ui.add(egui::Label::new(RichText::new(format!("= {amount} đ")).small().color(theme::MUTED)).extend()); }
                        });
                        if !narrow { ui.add(egui::Label::new(amount).extend()); }
                        ui.end_row();
                    }
                }
            });
        });
        if hidden > 0 || self.builder_ui.metal_show_all {
            let text = if self.builder_ui.metal_show_all { if vi { "− Thu gọn".to_owned() } else { "− Fewer rows".to_owned() } }
                else if vi { format!("+ Thêm {hidden} dòng (9K, 22K, PdW, xanh, palladium…)") } else { format!("+ {hidden} more rows (9K, 22K, PdW, green, palladium…)") };
            if ui.add(egui::Button::new(RichText::new(text).small()).frame(false).wrap()).clicked() { self.builder_ui.metal_show_all = !self.builder_ui.metal_show_all; }
        }
        ui.add(egui::Label::new(RichText::new(if vi { "★ = ghim lên đầu. Giá màu vàng nhạt = giá tiệm tự nhập. Bạc/platin: tự nhập giá." }
            else { "★ = pin to top. Light-gold price = typed shop price. Silver/platinum: typed price." }).small().color(theme::MUTED)).wrap());
        if cancel_edit { self.builder_ui.metal_price_edit = None; }
        if let Some(id) = toggle_pin && let Some(pins) = self.builder_ui.metal_pins.as_mut() && !pins.remove(&id) { pins.insert(id); }
        if let Some(id) = select { self.builder_ui.metal_row = Some(id); }
        if let Some(edit) = begin_edit { self.builder_ui.metal_price_edit = Some(edit); self.builder_ui.metal_price_focus = true; }
        if let Some((id, text)) = commit_edit {
            self.builder_ui.metal_price_edit = None;
            let value = if text.trim().is_empty() { None } else { parse_money(&text) };
            let result = if value.is_none() && !text.trim().is_empty() { Err(om9_core::Error::Invalid("metal price per chi")) }
                else { self.controller.metal_pricing_mut().set_typed(&id, value) };
            self.feedback(result);
        }

        // ── Per part ──────────────────────────────────────────────────────────────────────
        let row = self.builder_ui.metal_row.clone().and_then(|id| find(&id).map(|(id, name, b)| (id.clone(), name.clone(), (*b).clone())));
        if let Some((_, _, breakdown)) = &row && breakdown.entries.len() > 1 && breakdown.total_grams > 0.0 {
            section(ui, if vi { "TỪNG BỘ PHẬN" } else { "PER PART" });
            let mut parts: Vec<_> = breakdown.entries.iter().collect();
            parts.sort_by(|a, b| b.grams.total_cmp(&a.grams));
            egui::Grid::new("metal-parts-share").num_columns(3).spacing([10., 3.]).show(ui, |ui| {
                for (i, part) in parts.iter().enumerate() {
                    let share = part.grams / breakdown.total_grams;
                    let label = RichText::new(part_label(&part.key));
                    ui.label(if i == 0 { label.strong() } else { label });
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(160., 12.), egui::Sense::hover());
                        ui.painter().rect_filled(rect, 2., theme::TOOL_FIELD);
                        let mut bar = rect;
                        bar.set_width((rect.width() * share as f32).max(1.));
                        ui.painter().rect_filled(bar, 2., BAR);
                        let pct = RichText::new(format!("{:.0}%", share * 100.0));
                        ui.label(if i == 0 { pct.strong() } else { pct });
                    });
                    ui.label(format!("{:.3} g", part.grams));
                    ui.end_row();
                }
            });
        }

        // ── Stones ────────────────────────────────────────────────────────────────────────
        self.metal_stones_ui(ui, vi);

    }

    /// "Gắn link" (URL box) and "Gắn hình" (choose / paste a picture), with the rows read from
    /// them so the user can check the figures before using them.
    fn metal_price_input_ui(&mut self, ui: &mut egui::Ui, vi: bool) {
        let source = self.controller.metal_pricing().source;
        let busy = self.controller.metal_pricing().fetching();
        // Text copied from a price page (pages that load prices by script) or a note, pasted
        // with Ctrl+V while no text box has the keyboard.
        if matches!(source, PriceSource::Link | PriceSource::Image) && !ui.ctx().egui_wants_keyboard_input() {
            let pasted = ui.input(|i| i.events.iter().find_map(|e| match e { egui::Event::Paste(t) if !t.trim().is_empty() => Some(t.clone()), _ => None }));
            if let Some(text) = pasted {
                self.builder_ui.metal_paste_image = false;
                self.controller.metal_pricing_mut().read_text(&text);
            }
        }
        match source {
            PriceSource::Link => {
                let edit = self.builder_ui.metal_link_edit.get_or_insert_with(|| self.controller.metal_pricing().link.clone());
                let mut read = false;
                ui.horizontal(|ui| {
                    ui.label("URL:");
                    let width = (ui.available_width() - 60.).max(80.);
                    let response = ui.add(egui::TextEdit::singleline(edit).desired_width(width)
                        .hint_text(if vi { "dán link trang bảng giá vàng" } else { "paste a gold price page link" }));
                    read = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    read |= ui.add_enabled(!busy && !edit.trim().is_empty(), egui::Button::new(if vi { "Đọc" } else { "Read" }))
                        .on_hover_text(if vi { "Tải trang, tìm các dòng 18K/14K/10K… và giá" } else { "Load the page and find 18K/14K/10K… rows and prices" })
                        .clicked();
                });
                if read {
                    let link = edit.clone();
                    match self.controller.metal_pricing_mut().set_link(&link) {
                        Ok(Some(builtin)) => { self.status.info(&if vi {
                            format!("Trang {0} tải giá bằng script nên không đọc trực tiếp được: đã chuyển sang nguồn {0} có sẵn", builtin.label(vi))
                        } else { format!("{0} pages load prices by script: switched to the built-in {0} source", builtin.label(vi)) }); }
                        Ok(None) => {}
                        Err(error) => self.feedback(Err(error)),
                    }
                }
            }
            PriceSource::Image => {
                let mut input = None;
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled(!busy, egui::Button::new(if vi { "Chọn file…" } else { "Choose file…" }))
                        .on_hover_text(if vi { "Ảnh hoặc PDF bảng giá (Windows đọc chữ bằng OCR), ghi chú .txt, bảng .csv / .xlsx / .ods" }
                            else { "A picture or PDF of a price board (read with Windows OCR), a .txt note, a .csv / .xlsx / .ods sheet" })
                        .clicked() { input = Some(ImageInput::Pick); }
                    // On Windows Ctrl+V comes from the native shortcut hook (egui sends no key for
                    // a picture); the key check covers other platforms.
                    let paste = std::mem::take(&mut self.builder_ui.metal_paste_image)
                        || (ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::V)) && ui.ui_contains_pointer());
                    if ui.add_enabled(!busy, egui::Button::new(if vi { "Dán (Ctrl+V)" } else { "Paste (Ctrl+V)" }))
                        .on_hover_text(if vi { "Dán ảnh chụp màn hình (Win+Shift+S), file đã Copy, hoặc chữ bôi đen từ trang giá" }
                            else { "Paste a screenshot (Win+Shift+S), a copied file, or text copied from a price page" })
                        .clicked() || (paste && !busy) { input = Some(ImageInput::Paste); }
                });
                ui.label(RichText::new(if vi { "…hoặc kéo thả file vào cửa sổ OM9" } else { "…or drop a file on the OM9 window" }).small().color(theme::MUTED));
                if let Some(input) = input { self.controller.metal_pricing_mut().read_image(input); }
            }
            _ => return,
        }
        let pricing = self.controller.metal_pricing();
        let Some((from, table, _)) = pricing.table.as_ref().filter(|(s, _, _)| *s == source) else {
            if let Some(error) = &pricing.error {
                ui.label(RichText::new(if vi { format!("Không đọc được giá: {error}") } else { format!("No prices read: {error}") }).small().color(theme::ERROR));
            }
            return;
        };
        let _ = from;
        egui::CollapsingHeader::new(RichText::new(if vi { format!("Giá đang dùng ({} dòng)", table.quotes.len()) }
            else { format!("Prices in use ({} rows)", table.quotes.len()) }).small())
            .id_salt("metal-price-read-rows").default_open(false).show(ui, |ui| {
                egui::Grid::new("metal-price-read-grid").striped(true).num_columns(4).show(ui, |ui| {
                    for head in if vi { ["Tuổi", "Mua/chỉ", "Bán/chỉ", "Dòng gốc"] } else { ["Fineness", "Buy/chỉ", "Sell/chỉ", "Source line"] } {
                        ui.label(RichText::new(head).small().strong());
                    }
                    ui.end_row();
                    for q in &table.quotes {
                        ui.label(format!("{} {}", q.metal.label(vi), karat_text_of(q.metal, q.fineness_permille)));
                        if q.doubtful {
                            // Out of line with the other rows or the live price: shown, never used.
                            let hover = if vi { "Số này lệch so với các tuổi khác hoặc giá online nên không dùng. Kiểm lại trang/ảnh hoặc nhập tay." }
                                else { "Out of line with the other rows or the live price, so not used. Check the source or type it." };
                            ui.label(RichText::new(money(q.buy_per_chi)).strikethrough().color(theme::MUTED)).on_hover_text(hover);
                            ui.label(RichText::new(if vi { "chưa đọc chắc" } else { "not sure" }).color(theme::ERROR)).on_hover_text(hover);
                        } else {
                            ui.label(money(q.buy_per_chi));
                            ui.label(RichText::new(money(q.sell_per_chi)).strong());
                        }
                        ui.add(egui::Label::new(RichText::new(&q.label).small().color(theme::MUTED)).truncate());
                        ui.end_row();
                    }
                });
            });
    }

    /// Stones: grouped by material, shape and size; each stone weighed on its own, then summed.
    fn metal_stones_ui(&mut self, ui: &mut egui::Ui, vi: bool) {
        let Some(report) = self.controller.stone_report().cloned() else { return };
        section(ui, if vi { "ĐÁ (tính từng viên, không hàn)" } else { "STONES (each stone, never welded)" });
        egui::Grid::new("metal-stones").striped(true).num_columns(6).spacing([10., 3.]).show(ui, |ui| {
            for header in [if vi { "Loại" } else { "Material" }, if vi { "Dáng" } else { "Shape" }, if vi { "Cỡ mm" } else { "Size mm" },
                if vi { "Viên" } else { "Count" }, if vi { "ct/viên" } else { "ct/stone" }, if vi { "Tổng ct" } else { "Total ct" }] {
                ui.label(RichText::new(header).strong().color(theme::TITLE));
            }
            ui.end_row();
            for row in &report.rows {
                ui.label(material_name(&row.material, vi));
                ui.label(shape_name(row.shape.tag(), vi));
                ui.label(if (row.length_mm - row.width_mm).abs() < 1e-6 { format!("{:.2}", row.length_mm) } else { format!("{:.2}×{:.2}", row.length_mm, row.width_mm) });
                ui.label(row.count.to_string());
                ui.label(format!("{:.3}", row.carat / row.count.max(1) as f64));
                ui.label(RichText::new(format!("{:.2}", row.carat)).strong());
                ui.end_row();
            }
        });
        ui.label(RichText::new(if vi { format!("Tổng đá: {} viên · {:.2} ct = {:.3} g", report.total_count, report.total_carat, report.total_grams) }
            else { format!("Stones: {} · {:.2} ct = {:.3} g", report.total_count, report.total_carat, report.total_grams) }).strong());
        let mut note = if vi { "Tính theo thể tích thật của viên đá".to_owned() } else { "From each stone's true volume".to_owned() };
        if let Some(formula) = report.total_carat_formula {
            note += &if vi { format!(" · công thức thợ: {formula:.2} ct") } else { format!(" · trade formula: {formula:.2} ct") };
        }
        if report.assumed_density > 0 {
            note += &if vi { format!(" · {} viên chưa rõ loại, tính như kim cương", report.assumed_density) } else { format!(" · {} unknown material, diamond basis", report.assumed_density) };
        }
        ui.label(RichText::new(note).small().color(theme::MUTED));
    }

    /// One-material report (material picked in the dropdown or object materials).
    fn metal_single_report_ui(&mut self, ui: &mut egui::Ui, report: &crate::session::metal::MetalWeightReport, vi: bool) {
        section(ui, if vi { "KIM LOẠI" } else { "METAL" });
        let name = self.controller.metal_registry().get(&report.material_id).map(|m| row_name(&m.id, &m.name, vi)).unwrap_or_else(|_| report.material_id.clone());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{name} ({} g/cm³)", Measurement::format_value(report.density_g_cm3))).strong().color(theme::TITLE));
            ui.label(RichText::new(format!("• {} mm³ ({} cm³)", Measurement::format_value(report.volume_mm3), Measurement::format_value(report.volume_mm3 / 1000.0))).color(theme::MUTED));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{} g", Measurement::format_value(report.grams))).strong().size(15.).color(theme::ACCENT));
            ui.label(RichText::new(format!("• {} dwt", Measurement::format_value(report.dwt))).strong());
            ui.label(RichText::new(format!("• {} chỉ ({:.2} phân)", format_chi(report.grams), chi(report.grams) * 10.0)).strong().color(theme::TITLE));
            if report.uncertainty_grams > 0.0 { ui.label(RichText::new(format!("• ±{} g", Measurement::format_value(report.uncertainty_grams))).color(theme::MUTED)); }
            if let Some(price) = self.controller.metal_pricing().price(&report.material_id) {
                ui.label(RichText::new(format!("• {} đ", money(price.per_chi * chi(report.grams)))).strong());
            }
        });
        if report.parts.len() > 1 && report.grams > 0.0 {
            section(ui, if vi { "TỪNG BỘ PHẬN" } else { "PER PART" });
            egui::Grid::new("metal-parts-table").striped(true).num_columns(5).spacing([8., 3.]).show(ui, |ui| {
                for header in [if vi { "Đối tượng" } else { "Object" }, if vi { "Vật liệu" } else { "Material" }, "g", "%", if vi { "Chỉ" } else { "Chỉ" }] {
                    ui.label(RichText::new(header).strong().color(theme::TITLE));
                }
                ui.end_row();
                for part in &report.parts {
                    ui.label(&part.label);
                    ui.label(&part.material_id);
                    ui.label(RichText::new(format!("{:.3}", part.grams)).strong().color(theme::ACCENT));
                    ui.label(format!("{:.0}%", part.grams / report.grams * 100.0));
                    ui.label(format_chi(part.grams));
                    ui.end_row();
                }
            });
        }
    }

    /// The order list ("Thêm vào đơn"): every item, then gram / chỉ / amount totals.
    fn metal_order_ui(&mut self, ui: &mut egui::Ui, vi: bool) {
        let order = self.controller.metal_pricing().order.clone();
        if order.is_empty() {
            ui.label(RichText::new(if vi { "Đơn trống — bấm \"+ Thêm vào đơn\" sau khi Đo." } else { "Empty — click \"+ Add to order\" after Calculate." }).color(theme::MUTED));
            return;
        }
        let mut remove = None;
        egui::Grid::new("metal-order").striped(true).num_columns(6).spacing([10., 3.]).show(ui, |ui| {
            for header in [if vi { "Món" } else { "Item" }, "Gram", if vi { "Chỉ" } else { "Chỉ" }, if vi { "Đá ct" } else { "Stone ct" }, if vi { "Tiền (đ)" } else { "Amount" }, ""] {
                ui.label(RichText::new(header).strong().color(theme::TITLE));
            }
            ui.end_row();
            for (i, item) in order.iter().enumerate() {
                ui.label(&item.label);
                ui.label(format!("{:.3} g", item.metal_grams));
                ui.label(format_chi(item.metal_grams));
                ui.label(if item.stone_carat > 0.0 { format!("{:.2}", item.stone_carat) } else { String::new() });
                ui.label(item.amount().map(money).unwrap_or_else(|| if vi { "chưa có giá".into() } else { "no price".into() }));
                if ui.small_button(if vi { "Xoá" } else { "Remove" }).clicked() { remove = Some(i); }
                ui.end_row();
            }
        });
        let grams: f64 = order.iter().map(|i| i.metal_grams).sum();
        let stones: f64 = order.iter().map(|i| i.stone_grams).sum();
        let amount: f64 = order.iter().filter_map(OrderItem::amount).sum();
        let unpriced = order.iter().filter(|i| i.amount().is_none()).count();
        let mut total = if vi { format!("Tổng đơn: {} món · {grams:.3} g ({} chỉ)", order.len(), format_chi(grams)) }
            else { format!("Order total: {} items · {grams:.3} g ({} chỉ)", order.len(), format_chi(grams)) };
        if stones > 0.0 { total += &if vi { format!(" + đá {stones:.3} g") } else { format!(" + stones {stones:.3} g") }; }
        total += &if vi { format!(" · Tiền {} đ", money(amount)) } else { format!(" · {} VND", money(amount)) };
        ui.label(RichText::new(total).strong().color(theme::INK));
        if unpriced > 0 {
            ui.label(RichText::new(if vi { format!("{unpriced} món chưa có giá, chưa cộng tiền") } else { format!("{unpriced} item(s) without a price are not in the amount") }).small().color(STALE));
        }
        ui.horizontal(|ui| {
            if ui.small_button(if vi { "Xoá đơn" } else { "Clear order" }).clicked() { self.controller.metal_pricing_mut().order.clear(); }
        });
        if let Some(i) = remove { self.controller.metal_pricing_mut().order.remove(i); }
    }
}

impl MatrixApp {
    /// The metal row the item total uses: the user's pick, else the first pinned or default row.
    fn metal_default_row(&mut self, catalog: &crate::session::metal::MetalCatalogReport) {
        let ids: Vec<String> = catalog.estimates.iter().filter_map(|(_, b)| b.entries.first().map(|e| e.material_id.clone())).collect();
        let has = |id: &str| ids.iter().any(|m| m.eq_ignore_ascii_case(id));
        if self.builder_ui.metal_row.as_deref().is_none_or(|id| !has(id)) {
            let pins = self.builder_ui.metal_pins.clone().unwrap_or_default();
            self.builder_ui.metal_row = DEFAULT_PINNED.iter().map(|s| (*s).to_owned()).chain(pins)
                .find(|id| has(id)).or_else(|| ids.first().cloned());
        }
    }

    /// The numbers a jeweller looks for first, big and at the top: the metal, its weight in
    /// gram and chỉ, the price per chỉ and the amount; stones and the casting reference below.
    fn metal_result_card(&mut self, ui: &mut egui::Ui, vi: bool, show_catalog: bool, add_order: bool) {
        // (id, display name, metal grams, density) of the item.
        let item: Option<(String, String, f64)> = if show_catalog {
            let Some(catalog) = self.controller.metal_catalog_report().cloned() else { return self.metal_empty_hint(ui, vi) };
            self.metal_default_row(&catalog);
            let id = self.builder_ui.metal_row.clone();
            catalog.estimates.iter().find_map(|(name, b)| {
                let entry = b.entries.first()?;
                (Some(&entry.material_id) == id.as_ref()).then(|| (entry.material_id.clone(), row_name(&entry.material_id, name, vi), b.total_grams))
            })
        } else {
            self.controller.metal_report().map(|r| {
                let name = self.controller.metal_registry().get(&r.material_id).map(|m| row_name(&m.id, &m.name, vi)).unwrap_or_else(|_| r.material_id.clone());
                (r.material_id.clone(), name, r.grams)
            })
        };
        let Some((id, name, grams)) = item else { return self.metal_empty_hint(ui, vi) };
        let stones = self.controller.stone_report().map(|s| (s.total_grams, s.total_carat)).unwrap_or((0.0, 0.0));
        let price = self.controller.metal_pricing().price(&id);
        let amount = price.map(|p| p.per_chi * chi(grams));
        let tint = spec(&id).map_or(theme::ACCENT, |s| group_tint(group_key(s.group)));
        let mut export_quote = false;
        egui::Frame::new().fill(theme::TOOL_FIELD).stroke(egui::Stroke::new(1.5, tint)).corner_radius(6).inner_margin(8).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(14., 14.), egui::Sense::hover());
                ui.painter().rect_filled(rect, 3., tint);
                ui.label(RichText::new(&name).strong().size(15.).color(tint));
                if show_catalog {
                    ui.label(RichText::new(if vi { "(bấm dòng khác ở bảng dưới để đổi)" } else { "(click another row below to change)" }).small().color(theme::MUTED));
                }
            });
            ui.add_space(4.);
            // Tiles wrap onto two lines in a narrow panel, so nothing is cut off.
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(14., 6.);
                let tile = |ui: &mut egui::Ui, caption: &str, value: String, color: Color32, hover: String| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(caption).small().color(theme::MUTED));
                        ui.label(RichText::new(value).strong().size(20.).color(color)).on_hover_text(hover);
                    });
                };
                tile(ui, if vi { "Trọng lượng" } else { "Weight" }, format!("{grams:.3} g"), theme::INK,
                    format!("{:.2} DWT", grams / om9_core::metal_weight::GRAMS_PER_DWT));
                tile(ui, if vi { "Chỉ (3,75 g)" } else { "Chỉ (3.75 g)" }, format_chi(grams), theme::INK,
                    format!("{:.2} phân", chi(grams) * 10.0));
                let (price_text, price_color) = match price {
                    Some(p) if p.stale => (format!("{} đ", money(p.per_chi)), STALE),
                    Some(p) => (format!("{} đ", money(p.per_chi)), theme::TITLE),
                    None => (if vi { "chưa có giá".to_owned() } else { "no price".to_owned() }, theme::MUTED),
                };
                tile(ui, if vi { "Giá / chỉ" } else { "Price / chỉ" }, price_text, price_color,
                    if vi { "Bấm ô giá ở bảng dưới để nhập giá tiệm".to_owned() } else { "Click a price in the table below to type the shop price".to_owned() });
                tile(ui, if vi { "Thành tiền" } else { "Amount" }, amount.map_or("—".to_owned(), |a| format!("{} đ", money(a))), theme::ACCENT,
                    if vi { "Tiền kim loại = chỉ × giá/chỉ (chưa gồm đá, công)".to_owned() } else { "Metal value = chỉ × price per chỉ (no stones or labour)".to_owned() });
            });
            if price.is_some_and(|p| p.stale) {
                ui.label(RichText::new(if vi { "(giá giờ cũ — bấm ⟳ ở Nguồn giá để tải lại)" } else { "(old price — reload it under Price source)" }).strong().color(STALE));
            }
            if stones.0 > 0.0 {
                ui.label(RichText::new(if vi { format!("+ đá {:.2} ct = {:.3} g  →  cả món {:.3} g", stones.1, stones.0, grams + stones.0) }
                    else { format!("+ stones {:.2} ct = {:.3} g  →  whole item {:.3} g", stones.1, stones.0, grams + stones.0) }).strong());
            }
            let (casting, polish) = *self.builder_ui.metal_loss.get_or_insert((8.0, 3.0));
            ui.horizontal_wrapped(|ui| {
                let blank = grams * (1.0 + (casting + polish) / 100.0);
                ui.label(RichText::new(if vi { format!("Tham khảo: phôi cần ~{blank:.2} g (hao hụt đúc {casting}% + đánh bóng {polish}%)") }
                    else { format!("Reference: casting needs ~{blank:.2} g ({casting}% casting + {polish}% polishing loss)") }).small().color(theme::MUTED));
                ui.menu_button(RichText::new(if vi { "sửa %" } else { "edit %" }).small(), |ui| {
                    let (mut c, mut p) = (casting, polish);
                    ui.add(egui::DragValue::new(&mut c).range(0.0..=30.0).speed(0.1).suffix(if vi { "% đúc" } else { "% casting" }));
                    ui.add(egui::DragValue::new(&mut p).range(0.0..=30.0).speed(0.1).suffix(if vi { "% bóng" } else { "% polish" }));
                    self.builder_ui.metal_loss = Some((c, p));
                });
            });
            let status = self.controller.metal_pricing().status_line(vi);
            if !status.is_empty() { ui.label(RichText::new(status).small().color(theme::MUTED)); }
            ui.add_space(2.);
            let waiting = self.builder_ui.metal_quote.is_some();
            if ui.add_enabled(!waiting, egui::Button::new(if vi { "Xuất phiếu báo giá (hình)" } else { "Export price quote (picture)" }))
                .on_hover_text(if vi { "Hình món + kim loại, trọng lượng, đá, giá/chỉ và tiền vàng — gửi khách qua Zalo hoặc in ra" }
                    else { "Item picture + metal, weight, stones, price per chỉ and metal amount, to send or print" })
                .clicked()
            {
                export_quote = true;
            }
        });
        if export_quote {
            let sheet = self.controller.metal_quote_sheet_of(&id, name.clone(), grams, vi);
            self.start_quote_sheet(sheet);
        }
        if add_order {
            let label = format!("{} · {}", self.controller.document().name, name);
            let item = OrderItem { label, material_id: id.clone(), metal_grams: grams, stone_grams: stones.0,
                stone_carat: stones.1, price_per_chi: price.map(|p| p.per_chi) };
            let result = self.controller.metal_pricing_mut().add_to_order(item);
            if result.is_ok() { self.status.info(if vi { "Đã thêm vào đơn" } else { "Added to order" }); }
            self.feedback(result);
        }
    }

    /// Where a quote sheet goes: next to the saved model, else in the user's Pictures folder.
    fn quote_sheet_path(&self, sheet: &crate::quote_sheet::QuoteSheet) -> std::path::PathBuf {
        let stamp: String = crate::quote_sheet::vn_date(sheet.at).chars().filter(char::is_ascii_digit).collect();
        // ddmmyyyyHHMM → yyyymmdd-HHMM, so the files sort by date.
        let stamp = format!("{}{}{}-{}", &stamp[4..8], &stamp[2..4], &stamp[0..2], &stamp[8..12]);
        let (folder, stem) = match self.controller.active_file_path() {
            Some(file) => (file.parent().map(std::path::Path::to_path_buf).unwrap_or_default(),
                file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()),
            None => {
                let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(std::path::PathBuf::from);
                let pictures = home.map(|h| h.join("Pictures")).filter(|p| p.is_dir()).unwrap_or_else(std::env::temp_dir);
                (pictures, sheet.item.chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')).collect())
            }
        };
        let stem = if stem.trim().is_empty() { "OM9".to_owned() } else { stem.trim().to_owned() };
        folder.join(format!("{stem} - {} {stamp}.png", if sheet.vi { "bao gia" } else { "quote" }))
    }

    /// Start the quote sheet: capture the item's picture, then `quote_sheet_finished` draws the
    /// sheet. Without a picture (no view, nothing to frame) the sheet is drawn at once.
    pub(super) fn start_quote_sheet(&mut self, sheet: crate::quote_sheet::QuoteSheet) {
        let out = self.quote_sheet_path(&sheet);
        self.start_quote_sheet_to(sheet, out);
    }

    /// The same, into a chosen file (sample pictures in tests).
    #[doc(hidden)]
    pub fn start_quote_sheet_to(&mut self, sheet: crate::quote_sheet::QuoteSheet, out: std::path::PathBuf) {
        let picture = std::env::temp_dir().join(format!("om9-quote-picture-{}.png", uuid::Uuid::new_v4()));
        match self.controller.start_quote_picture(picture.clone()) {
            Ok(()) => self.builder_ui.metal_quote = Some((sheet, picture, out)),
            Err(error) => {
                self.status.warning(&error.to_string());
                self.quote_sheet_finished(&sheet, None, &out);
            }
        }
    }

    pub(super) fn quote_sheet_finished(&mut self, sheet: &crate::quote_sheet::QuoteSheet, picture: Option<&[u8]>, out: &std::path::Path) {
        let vi = sheet.vi;
        match crate::quote_sheet::write_png(sheet, picture, out) {
            Ok(()) => {
                let message = if vi { format!("Đã lưu phiếu báo giá: {}", out.display()) } else { format!("Price quote saved: {}", out.display()) };
                self.transcript.append_history(&message);
                self.status.info(&message);
                if let Err(error) = super::autosave::show_in_folder(out) { self.status.warning(&error.to_string()); }
            }
            Err(error) => { self.status.error(&error.to_string()); }
        }
    }

    fn metal_empty_hint(&mut self, ui: &mut egui::Ui, vi: bool) {
        egui::Frame::new().fill(theme::TOOL_FIELD).stroke(egui::Stroke::new(1., theme::EDGE)).corner_radius(6).inner_margin(8).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(if vi {
                "Chọn khối kim loại (và đá nếu muốn cân đá) rồi bấm ▶ Đo. Kết quả hiện ở đây: trọng lượng, chỉ, giá và thành tiền."
            } else {
                "Select the metal bodies (and stones to weigh them), then click Calculate. The weight, chỉ, price and amount show here."
            }).color(theme::MUTED));
        });
    }

    /// Rows read from a page, picture or file: the user checks them, picks the unit if needed,
    /// and only then they price the table.
    fn metal_review_ui(&mut self, ui: &mut egui::Ui, vi: bool) {
        let Some(review) = self.controller.metal_pricing().review.clone() else { return };
        let mut layout = review.layout;
        let mut keep = review.keep.clone();
        let mut accept = false;
        let mut discard = false;
        egui::Frame::new().stroke(egui::Stroke::new(1., SECTION)).corner_radius(4).inner_margin(6).show(ui, |ui| {
            ui.label(RichText::new(if vi { format!("Đọc được {} dòng từ {} — kiểm lại trước khi dùng", review.reading.rows.len(), review.origin) }
                else { format!("{} rows read from {} — check them before use", review.reading.rows.len(), review.origin) }).strong());
            ui.horizontal_wrapped(|ui| {
                ui.label(if vi { "Đơn vị giá:" } else { "Price unit:" });
                egui::ComboBox::from_id_salt("metal-review-unit").selected_text(layout.label(vi)).show_ui(ui, |ui| {
                    for (choice, ..) in om9_core::price_reader::PriceLayout::CHOICES { ui.selectable_value(&mut layout, choice, choice.label(vi)); }
                });
                if layout.is_detect() && !review.reading.layout.is_detect() {
                    ui.label(RichText::new(if vi { "(nguồn có ghi đơn vị)" } else { "(the source names its unit)" }).small().color(theme::MUTED));
                }
            });
            egui::ScrollArea::vertical().id_salt("metal-review-rows").max_height(220.).auto_shrink([false, true]).show(ui, |ui| {
                egui::Grid::new("metal-review-grid").striped(true).num_columns(5).spacing([8., 3.]).show(ui, |ui| {
                    for head in if vi { ["Dùng", "Loại", "Mua/chỉ", "Bán/chỉ", "Dòng gốc"] } else { ["Use", "Metal", "Buy/chỉ", "Sell/chỉ", "Source line"] } {
                        ui.label(RichText::new(head).small().strong().color(theme::TITLE));
                    }
                    ui.end_row();
                    for (i, row) in review.reading.rows.iter().enumerate() {
                        let mut on = keep.get(i).copied().unwrap_or(false);
                        let note = if row.doubtful { if vi { "lệch so với giá khác" } else { "out of line" } }
                            else if row.duplicate { if vi { "trùng tuổi (thương hiệu khác)" } else { "same grade, another brand" } }
                            else if row.guessed { if vi { "đơn vị đoán" } else { "unit guessed" } } else { "" };
                        ui.checkbox(&mut on, "").on_hover_text(note);
                        if let Some(k) = keep.get_mut(i) { *k = on; }
                        let key = match row.metal {
                            om9_core::price_reader::QuoteMetal::Gold => "y", om9_core::price_reader::QuoteMetal::Silver => "s", _ => "p",
                        };
                        ui.label(RichText::new(format!("{} {}", row.metal.label(vi), karat_text_of(row.metal, row.fineness_permille))).color(group_tint(key)));
                        let dim = |text: String| if on { RichText::new(text) } else { RichText::new(text).color(theme::MUTED) };
                        ui.label(dim(money(row.buy_per_chi)));
                        ui.label(dim(money(row.sell_per_chi)).strong());
                        let mut line = RichText::new(&row.label).small().color(theme::MUTED);
                        if !note.is_empty() { line = RichText::new(format!("{} · {note}", row.label)).small().color(if row.doubtful { theme::ERROR } else { theme::MUTED }); }
                        ui.add(egui::Label::new(line).truncate()).on_hover_text(format!("{}\n{}", row.label, row.unit_label));
                        ui.end_row();
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                let count = keep.iter().filter(|k| **k).count();
                accept = ui.add_enabled(count > 0, theme::apply_button(&if vi { format!("✔ Dùng {count} giá này") } else { format!("✔ Use these {count} prices") })).clicked();
                discard = ui.button(if vi { "Bỏ" } else { "Discard" }).clicked();
            });
        });
        let pricing = self.controller.metal_pricing_mut();
        if layout != review.layout { pricing.review_layout(layout); }
        else if let Some(r) = pricing.review.as_mut() { r.keep = keep; }
        if discard { pricing.discard_review(); }
        if accept {
            let result = self.controller.metal_pricing_mut().accept_review();
            if let Ok(count) = &result { self.status.info(&if vi { format!("Đã dùng {count} giá đọc được") } else { format!("Using {count} prices read") }); }
            self.feedback(result.map(|_| ()));
        }
    }
}

#[cfg(feature = "occt-brep")]
impl MatrixApp {
    /// While Metal Weights is open after a measurement, the part under the pointer shows its
    /// share of the weight, the metal and the wall thickness there, so heavy zones can be thinned.
    pub(super) fn metal_hover_ui(&mut self, ui: &mut egui::Ui, response: &egui::Response, camera: &om9_scene::camera::Camera,
        viewport: om9_scene::camera::Viewport) {
        if !self.controller.metal_panel_open() { return; }
        let Some(weld) = self.controller.metal_weld_report().cloned() else { return };
        let Some(pointer) = response.hover_pos() else { return };
        let Ok(ray) = camera.eye_visible_ray([pointer.x as f64, pointer.y as f64], viewport) else { return };
        let Some(hit) = weld.index.raycast(ray.origin, ray.direction) else { return };
        let Some(part) = weld.parts.get(hit.part) else { return };
        let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
        let row = self.builder_ui.metal_row.clone().unwrap_or_else(|| "gold_18k_yellow".to_owned());
        let Ok(material) = self.controller.metal_registry().get(&row).cloned() else { return };
        let grams = part.share_mm3 * material.density_g_cm3 / 1000.0;
        let share = if weld.union_mm3 > 0.0 { part.share_mm3 / weld.union_mm3 } else { 0.0 };
        let thickness = weld.index.thickness(hit.point, hit.normal);
        let mut lines = vec![
            (part.label.clone(), theme::TITLE, true),
            (row_name(&material.id, &material.name, vi), theme::INK, false),
            (format!("{grams:.3} g · {} {} · {:.1}%", format_chi(grams), if vi { "chỉ" } else { "chỉ" }, share * 100.0), theme::ACCENT, true),
        ];
        if part.own_mm3 > part.share_mm3 + 1e-6 {
            lines.push((if vi { format!("Phần trùng đã chia: {:.3} mm³", part.own_mm3 - part.share_mm3) }
                else { format!("Shared overlap split: {:.3} mm³", part.own_mm3 - part.share_mm3) }, theme::MUTED, false));
        }
        if let Some(t) = thickness {
            lines.push((if vi { format!("Độ dày tại đây: {t:.2} mm") } else { format!("Wall thickness here: {t:.2} mm") }, theme::INK, false));
        }
        let painter = ui.painter().clone();
        let galleys: Vec<_> = lines.into_iter().map(|(text, color, strong)| {
            let font = if strong { egui::FontId::proportional(13.5) } else { egui::FontId::proportional(12.5) };
            painter.layout_no_wrap(text, font, color)
        }).collect();
        let width = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max) + 14.;
        let height = galleys.iter().map(|g| g.size().y + 2.).sum::<f32>() + 10.;
        let mut origin = pointer + egui::vec2(18., 14.);
        let clip = response.rect;
        if origin.x + width > clip.right() { origin.x = pointer.x - width - 12.; }
        if origin.y + height > clip.bottom() { origin.y = pointer.y - height - 12.; }
        let rect = egui::Rect::from_min_size(origin, egui::vec2(width, height));
        painter.circle_stroke(pointer, 5., egui::Stroke::new(1.5, theme::TITLE));
        painter.rect_filled(rect, 4., Color32::from_rgba_unmultiplied(10, 24, 18, 235));
        painter.rect_stroke(rect, 4., egui::Stroke::new(1., theme::EDGE), egui::StrokeKind::Inside);
        let mut y = rect.top() + 5.;
        for galley in galleys {
            let h = galley.size().y;
            painter.galley(egui::pos2(rect.left() + 7., y), galley, theme::INK);
            y += h + 2.;
        }
    }
}
