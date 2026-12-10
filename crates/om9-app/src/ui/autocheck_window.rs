// SPDX-License-Identifier: LGPL-2.1-or-later
//! The AutoCheckMenu window: runs the check when the command is given, then shows the table
//! (one row per command: result, times, note) and where the full report was written.
use super::MatrixApp;
use crate::autocheck::{CheckRow, Outcome};
use eframe::egui::{self, Color32, RichText};

pub struct AutoCheckView {
    pub rows: Vec<CheckRow>,
    pub report: Option<std::path::PathBuf>,
    pub open: bool,
}

impl MatrixApp {
    /// The check's result, for tests.
    pub fn autocheck_rows(&self) -> Option<&[CheckRow]> {
        self.autocheck.as_ref().map(|v| v.rows.as_slice())
    }

    /// Runs every Builder and TSClay command in scratch documents and keeps the result.
    pub fn run_autocheck(&mut self) {
        let Some(host) = self.controller.addon_host().cloned() else {
            self.transcript.append_history("AutoCheckMenu: chưa có add-on nào được nạp");
            return;
        };
        let features = self.features.clone();
        let names: Vec<crate::addons::FeatureName<'_>> = features
            .iter()
            .map(|f| crate::addons::FeatureName { id: &f.id, command: f.command.as_deref() })
            .collect();
        let rows = crate::autocheck::run(&host, &names, |_, _, _| {});
        let text = crate::autocheck::report_markdown(&rows);
        let report = crate::dock_layout::DockLayout::default_store_path()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .map(|d| d.join(format!("autocheck-{}.md", chrono_stamp())))
            .filter(|p| p.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && std::fs::write(p, &text).is_ok());
        if let Some(first) = text.lines().nth(2) {
            self.transcript.append_history(&format!("AutoCheckMenu: {first}"));
        }
        for r in rows.iter().filter(|r| r.outcome != Outcome::Pass || r.slow()) {
            self.transcript.append_history(&format!("  {} – {:?}: {}", r.code, r.outcome, r.detail));
        }
        if let Some(p) = &report {
            self.transcript.append_history(&format!("AutoCheckMenu: báo cáo ở {}", p.display()));
        }
        self.autocheck = Some(AutoCheckView { rows, report, open: true });
    }

    pub(super) fn autocheck_ui(&mut self, ctx: &egui::Context) {
        if self.controller.take_autocheck_request() {
            self.run_autocheck();
        }
        let Some(view) = self.autocheck.as_mut() else { return };
        if !view.open {
            return;
        }
        let mut open = true;
        egui::Window::new("AutoCheckMenu – Builder + TSClay")
            .open(&mut open)
            .default_size([760.0, 480.0])
            .show(ctx, |ui| {
                let pass = view.rows.iter().filter(|r| r.outcome == Outcome::Pass).count();
                ui.label(format!("{} lệnh, {pass} đạt", view.rows.len()));
                if let Some(p) = &view.report {
                    ui.label(format!("Báo cáo: {}", p.display()));
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    egui::Grid::new("autocheck-grid").striped(true).show(ui, |ui| {
                        for h in ["Lệnh", "Kết quả", "Khởi động ms", "Preview ms", "Enter ms", "Ghi chú"] {
                            ui.strong(h);
                        }
                        ui.end_row();
                        for r in &view.rows {
                            ui.label(&r.code);
                            let (text, colour) = match (&r.outcome, r.slow()) {
                                (Outcome::Pass, false) => ("Đạt", Color32::from_rgb(90, 200, 110)),
                                (Outcome::Pass, true) => ("Đạt (chậm)", Color32::from_rgb(230, 190, 60)),
                                (Outcome::NeedsInput, _) => ("Cần thao tác", Color32::from_rgb(230, 190, 60)),
                                (Outcome::Fail, _) => ("LỖI", Color32::from_rgb(235, 80, 70)),
                            };
                            ui.label(RichText::new(text).color(colour));
                            ui.label(format!("{:.0}", r.start_ms));
                            ui.label(format!("{:.0}", r.preview_ms));
                            ui.label(format!("{:.0}", r.finish_ms));
                            ui.label(&r.detail);
                            ui.end_row();
                        }
                    });
                });
            });
        view.open = open;
    }
}

fn chrono_stamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("{secs}")
}
