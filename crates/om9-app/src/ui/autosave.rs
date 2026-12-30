// SPDX-License-Identifier: LGPL-2.1-or-later
//! Options > Files: automatic recovery copies, and opening the ones a closed
//! or crashed session left behind.
//!
//! Every running OM9 owns one folder below `autosave` and holds a lock on it.
//! The folder goes away when the drawing is saved or closed normally, so a
//! folder without a live lock is always a drawing that was not saved.
use super::*;
use crate::file_lifecycle::FileKind;
use crate::session::AutosaveJob;
use std::{fs::File, time::{Duration, Instant, SystemTime}};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct AutosavePreferences {
    pub(super) enabled: bool,
    pub(super) minutes: u32,
}
impl Default for AutosavePreferences {
    fn default() -> Self { Self { enabled: true, minutes: 10 } }
}
impl AutosavePreferences {
    pub(super) fn valid(self) -> bool { (1..=120).contains(&self.minutes) }
}

struct Recovered {
    copy: PathBuf,
    original: Option<String>,
    written: Option<SystemTime>,
}

#[derive(Default)]
pub(super) struct Autosave {
    root: Option<PathBuf>,
    /// This session's folder; the lock is held as long as OM9 runs.
    folder: Option<(PathBuf, File)>,
    copy: Option<PathBuf>,
    document: Option<om9_core::identity::DocumentId>,
    job: Option<(AutosaveJob, PathBuf)>,
    /// The state in `copy`.
    stored: Option<u64>,
    changed_since: Option<Instant>,
    /// Why the last copy could not be written; shown until one succeeds.
    failed: Option<String>,
    failure_hidden: bool,
    recovered: Vec<Recovered>,
    offer: bool,
    opening: Option<Recovered>,
    /// The window closed with the user's consent, so no copy is needed.
    pub(super) closed: bool,
    #[cfg(feature = "test-fixtures")]
    pub(super) interval: Option<Duration>,
}

const LOCK: &str = "lock";
const ORIGINAL: &str = "original.txt";

/// Remove only the files OM9 writes here, then the folder if it is empty.
fn remove_folder(folder: &std::path::Path) {
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            let ours = path.extension().is_some_and(|e| e == "om9")
                || entry.file_name() == LOCK || entry.file_name() == ORIGINAL;
            if ours { let _ = std::fs::remove_file(path); }
        }
    }
    let _ = std::fs::remove_dir(folder);
}

/// The drawing's name as a file name every system accepts.
fn file_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).take(80).collect();
    let clean = clean.trim().trim_end_matches('.').trim();
    format!("{}.om9", if clean.is_empty() { "drawing" } else { clean })
}

/// Open the system's file window: at a file with the file selected, or in a
/// folder, which is made first if nothing was written there yet.
pub(super) fn show_in_folder(place: &std::path::Path) -> Result<()> {
    let io = |error: std::io::Error| Error::Io(format!("open folder: {error}"));
    let file = place.is_file();
    if !file { std::fs::create_dir_all(place).map_err(io)?; }
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let mut command = std::process::Command::new("explorer.exe");
        // Explorer wants the quotes around the path only, after "/select,".
        command.raw_arg(format!("{}\"{}\"", if file { "/select," } else { "" }, place.display()));
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = std::process::Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" });
        command.arg(if file { place.parent().unwrap_or(place) } else { place });
        command
    };
    command.spawn().map(drop).map_err(io)
}

impl Autosave {
    pub(super) fn load(&mut self, root: PathBuf) {
        self.recovered = Self::scan(&root);
        self.offer = !self.recovered.is_empty();
        self.root = Some(root);
    }

    fn scan(root: &std::path::Path) -> Vec<Recovered> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
            let folder = entry.path();
            // A folder another OM9 still works in keeps its lock.
            let Ok(lock) = File::options().write(true).open(folder.join(LOCK)) else { continue };
            if lock.try_lock().is_err() { continue; }
            let copies: Vec<_> = std::fs::read_dir(&folder).into_iter().flatten().flatten()
                .map(|file| file.path()).filter(|path| path.extension().is_some_and(|e| e == "om9")).collect();
            drop(lock);
            if copies.is_empty() { remove_folder(&folder); continue; }
            let original = std::fs::read_to_string(folder.join(ORIGINAL)).ok().filter(|text| !text.is_empty());
            for copy in copies {
                let written = copy.metadata().and_then(|m| m.modified()).ok();
                found.push(Recovered { copy, original: original.clone(), written });
            }
        }
        found.sort_by_key(|entry| std::cmp::Reverse(entry.written));
        found
    }

    fn folder(&mut self) -> Result<PathBuf> {
        if let Some((folder, _)) = &self.folder { return Ok(folder.clone()); }
        let root = self.root.as_ref().ok_or(Error::Missing("autosave folder"))?;
        let folder = root.join(uuid::Uuid::new_v4().to_string());
        let io = |error: std::io::Error| Error::Io(format!("autosave folder: {error}"));
        std::fs::create_dir_all(&folder).map_err(io)?;
        let lock = File::create(folder.join(LOCK)).map_err(io)?;
        lock.lock().map_err(io)?;
        self.folder = Some((folder.clone(), lock));
        Ok(folder)
    }

    /// Whether a crash now would leave a copy to open.
    pub(super) fn has_copy(&self) -> bool { self.copy.is_some() }

    /// The drawing no longer needs its copy.
    fn forget(&mut self) {
        self.job = None;
        self.stored = None;
        self.changed_since = None;
        self.failed = None;
        self.failure_hidden = false;
        if let Some(copy) = self.copy.take() { let _ = std::fs::remove_file(copy); }
    }
}

impl Drop for Autosave {
    fn drop(&mut self) {
        self.job = None;
        if (self.closed || self.copy.is_none()) && let Some((folder, lock)) = self.folder.take() {
            drop(lock);
            remove_folder(&folder);
        }
    }
}

impl MatrixApp {
    /// Once a frame. Costs nothing until a changed drawing has waited for the
    /// chosen time; the copy itself is written by a worker.
    pub(super) fn service_autosave(&mut self, ctx: &egui::Context) {
        if self.autosave.root.is_none() { return; }
        if let Some((job, path)) = &self.autosave.job {
            if self.controller.file_save_worker_pending() { job.cancel(); }
            match job.poll() {
                None => { ctx.request_repaint_after(Duration::from_millis(100)); return; }
                Some(result) => {
                    let (epoch, path) = (job.epoch, path.clone());
                    self.autosave.job = None;
                    self.autosave.changed_since = None;
                    match result {
                        Ok(()) => {
                            if let Some(old) = self.autosave.copy.replace(path.clone()) && old != path {
                                let _ = std::fs::remove_file(old);
                            }
                            self.autosave.stored = Some(epoch);
                            self.autosave.failed = None;
                            self.autosave.failure_hidden = false;
                        }
                        Err(Error::Canceled) => {}
                        Err(error) => self.autosave_error(&error),
                    }
                }
            }
        }
        self.finish_recovery();
        let document = self.controller.document().id;
        if self.autosave.document != Some(document) {
            // New and Open asked about unsaved changes before replacing it.
            if self.autosave.document.is_some() { self.autosave.forget(); }
            self.autosave.document = Some(document);
        }
        if !self.controller.is_dirty().unwrap_or(true) {
            if self.autosave.copy.is_some() || self.autosave.failed.is_some() { self.autosave.forget(); }
            self.autosave.changed_since = None;
            return;
        }
        let preferences = self.options.preferences.autosave;
        if !preferences.enabled || self.autosave.stored == Some(self.controller.coordinator().epoch()) {
            self.autosave.changed_since = None;
            return;
        }
        let interval = Duration::from_secs(u64::from(preferences.minutes) * 60);
        #[cfg(feature = "test-fixtures")]
        let interval = self.autosave.interval.unwrap_or(interval);
        let waited = self.autosave.changed_since.get_or_insert_with(Instant::now).elapsed();
        if waited < interval {
            ctx.request_repaint_after(interval - waited);
            return;
        }
        // Wait for a quiet moment: no running command, no drag.
        if !self.controller.can_autosave() || ctx.input(|input| input.pointer.any_down()) || self.grip_drag.is_some() {
            ctx.request_repaint_after(Duration::from_secs(1));
            return;
        }
        let started = self.autosave.folder().and_then(|folder| {
            let original = self.controller.active_file_path().map(|path| path.display().to_string()).unwrap_or_default();
            std::fs::write(folder.join(ORIGINAL), original).map_err(|error| Error::Io(format!("autosave: {error}")))?;
            let path = folder.join(file_name(&self.controller.document().name));
            Ok((self.controller.start_autosave(path.clone())?, path))
        });
        match started {
            Ok(job) => {
                self.autosave.job = Some(job);
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            Err(error) => {
                self.autosave.changed_since = None;
                self.autosave_error(&error);
            }
        }
    }

    fn autosave_error(&mut self, error: &Error) {
        let text = error.to_string();
        if self.autosave.failed.as_ref() != Some(&text) {
            let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
            self.transcript.append_history(&if vi { format!("Tự lưu không ghi được: {text}") } else { format!("Auto save failed: {text}") });
            self.autosave.failure_hidden = false;
        }
        self.autosave.failed = Some(text);
    }

    /// A drawing without its safety copy must not look protected.
    pub(super) fn autosave_warning(&mut self, ctx: &egui::Context) {
        if self.autosave.failure_hidden || !self.options.preferences.autosave.enabled || self.undo_settings_draft.is_some() { return; }
        let Some(reason) = self.autosave.failed.clone() else { return };
        let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
        let (mut save, mut hide) = (false, false);
        let area = egui::Area::new(egui::Id::new("autosave-warning")).order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_TOP, [0., 90.]).show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(460.);
                    ui.colored_label(Color32::from_rgb(255, 110, 90), egui::RichText::new(
                        if vi { "Tự lưu không ghi được bản vẽ này" } else { "Auto save could not write this drawing" }).strong());
                    ui.label(reason);
                    ui.label(if vi { "Bạn hãy lưu file ngay. OM9 sẽ thử tự lưu lại sau." } else { "Save the file now. OM9 will try the copy again later." });
                    ui.horizontal(|ui| {
                        save = ui.button(if vi { "Lưu" } else { "Save" }).clicked();
                        hide = ui.button(if vi { "Ẩn" } else { "Hide" }).clicked();
                    });
                });
            });
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("autosave-warning-rect"), area.response.rect));
        self.autosave.failure_hidden = save || hide;
        if save { self.invoke(FileKind::Save.feature_id(), InvocationOrigin::Menu); }
    }

    /// Open a copy left by an earlier session as an unsaved drawing.
    pub(super) fn open_recovered(&mut self, ctx: &egui::Context, index: usize) -> Result<()> {
        if self.controller.is_dirty()? { return Err(Error::Invalid("save the current drawing before opening a recovered one")); }
        if self.autosave.opening.is_some() || !self.controller.can_autosave() { return Err(Error::Busy); }
        self.controller.begin_file_operation(FileKind::Open)?;
        let token = self.controller.file_operation().ok_or(Error::Missing("open operation"))?.token();
        self.autosave.opening = Some(self.autosave.recovered.remove(index));
        let path = self.autosave.opening.as_ref().map(|entry| entry.copy.clone());
        self.autosave.offer = false;
        let result = self.accept_file_picker_reply(ctx, token, path);
        if result.is_err() {
            let _ = self.controller.file_operation().map(|operation| operation.token()).map(|token| self.controller.cancel_file_operation(token));
        }
        result
    }

    fn finish_recovery(&mut self) {
        if self.autosave.opening.is_none() || self.controller.file_open_worker_pending() || self.controller.file_operation().is_some() { return; }
        let Some(entry) = self.autosave.opening.take() else { return };
        if self.controller.active_file_path() != Some(entry.copy.as_path()) {
            // Canceled or refused: keep offering it.
            self.autosave.recovered.insert(0, entry);
            return;
        }
        self.controller.detach_recovered_file();
        self.autosave.forget();
        self.autosave.document = Some(self.controller.document().id);
        // The copy moves to this session, which now protects the drawing.
        let kept = self.autosave.folder().and_then(|folder| {
            let target = folder.join(entry.copy.file_name().ok_or(Error::Invalid("recovered file name"))?);
            std::fs::rename(&entry.copy, &target).map_err(|error| Error::Io(error.to_string()))?;
            let _ = std::fs::write(folder.join(ORIGINAL), entry.original.as_deref().unwrap_or_default());
            Ok(target)
        });
        match kept {
            Ok(target) => {
                self.autosave.copy = Some(target);
                self.autosave.stored = Some(self.controller.coordinator().epoch());
                if let Some(folder) = entry.copy.parent() { remove_folder(folder); }
            }
            Err(error) => self.autosave_error(&error),
        }
        self.transcript.append_history("Recovered drawing opened. Use Save to keep it.");
    }

    fn recovered_list(&mut self, ui: &mut egui::Ui) {
        let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
        let mut open = None;
        let mut delete = None;
        egui::Grid::new("recovered-drawings").num_columns(4).spacing(egui::vec2(16., 6.)).show(ui, |ui| {
            for (index, entry) in self.autosave.recovered.iter().enumerate() {
                let name = entry.copy.file_stem().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                let label = ui.label(name);
                if let Some(original) = &entry.original { label.on_hover_text(original); }
                let minutes = entry.written.and_then(|time| time.elapsed().ok()).map_or(0, |age| age.as_secs() / 60);
                ui.label(match (vi, minutes) {
                    (true, 0..60) => format!("{minutes} phút trước"),
                    (true, 60..2880) => format!("{} giờ trước", minutes / 60),
                    (true, _) => format!("{} ngày trước", minutes / 1440),
                    (false, 0..60) => format!("{minutes} min ago"),
                    (false, 60..2880) => format!("{} h ago", minutes / 60),
                    (false, _) => format!("{} days ago", minutes / 1440),
                });
                let button = ui.button(if vi { "Mở" } else { "Open" });
                if index == 0 { ui.data_mut(|data| data.insert_temp(egui::Id::new("recovered-open"), button.rect)); }
                if button.clicked() { open = Some(index); }
                if ui.button(if vi { "Xoá" } else { "Delete" }).clicked() { delete = Some(index); }
                ui.end_row();
            }
        });
        if let Some(index) = delete {
            let entry = self.autosave.recovered.remove(index);
            let _ = std::fs::remove_file(&entry.copy);
            if let Some(folder) = entry.copy.parent()
                && !self.autosave.recovered.iter().any(|other| other.copy.parent() == Some(folder)) { remove_folder(folder); }
        }
        if let Some(index) = open {
            let result = self.open_recovered(ui.ctx(), index);
            if result.is_ok() {
                self.undo_settings_draft = None;
                self.options.draft = None;
            } else { self.feedback(result); }
        }
    }

    /// Offered once at startup; the list stays in Options > Files.
    pub(super) fn recovery_window(&mut self, ctx: &egui::Context) {
        if !self.autosave.offer || self.autosave.recovered.is_empty() || self.undo_settings_draft.is_some() { return; }
        let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
        let mut later = false;
        super::theme::editor_window(ctx, "om9-recovered-drawings", if vi { "Bản vẽ chưa lưu" } else { "Unsaved drawings" })
            .collapsible(false).resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                options::style_dialog(ui);
                ui.label(if vi { "Lần trước OM9 đóng khi chưa lưu. Đây là bản tự lưu:" } else { "OM9 closed before these drawings were saved. Auto-saved copies:" });
                ui.add_space(4.);
                self.recovered_list(ui);
                ui.add_space(4.);
                later = ui.button(if vi { "Để sau" } else { "Later" }).clicked();
            });
        if later { self.autosave.offer = false; }
    }

    pub(super) fn files_page(&mut self, ui: &mut egui::Ui, draft: &mut AutosavePreferences) {
        let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
        ui.heading("Files");
        ui.checkbox(&mut draft.enabled, if vi { "Tự lưu bản vẽ đang làm" } else { "Auto save the drawing" });
        ui.add_enabled_ui(draft.enabled, |ui| ui.horizontal(|ui| {
            ui.label(if vi { "Sau mỗi (phút)" } else { "Every (minutes)" });
            ui.add(egui::DragValue::new(&mut draft.minutes).range(1..=120));
        }));
        ui.label(if vi { "OM9 ghi một bản riêng ở nền, không ghi đè file của bạn. Bản này tự xoá khi bạn lưu hoặc đóng bình thường." }
            else { "OM9 writes a separate copy in the background and never touches your file. The copy goes away when you save or close normally." });
        if let Some(root) = self.autosave.root.clone() {
            // The copy of this drawing if there is one, else where it will be.
            let place = self.autosave.copy.clone().unwrap_or(root);
            ui.add_space(4.);
            ui.label(if self.autosave.copy.is_some() {
                if vi { "Bản tự lưu của bản vẽ này:" } else { "Copy of this drawing:" }
            } else if vi { "Nơi lưu:" } else { "Location:" });
            let link = ui.link(place.display().to_string());
            let button = ui.button(if vi { "Mở thư mục" } else { "Open folder" });
            ui.data_mut(|data| data.insert_temp(egui::Id::new("options-autosave-folder-rect"), button.rect));
            if link.clicked() || button.clicked() {
                let result = show_in_folder(&place);
                self.feedback(result);
            }
        }
        ui.separator();
        ui.strong(if vi { "Bản tự lưu chưa mở lại" } else { "Copies from earlier sessions" });
        if self.autosave.recovered.is_empty() { ui.weak(if vi { "Không có." } else { "None." }); }
        self.recovered_list(ui);
    }
}

#[cfg(feature = "test-fixtures")]
impl MatrixApp {
    pub fn test_autosave_interval(&mut self, interval: Duration) { self.autosave.interval = Some(interval); }
    pub fn test_autosave_copy(&self) -> Option<&std::path::Path> { self.autosave.copy.as_deref() }
    pub fn test_autosave_failure(&self) -> Option<&str> { self.autosave.failed.as_deref() }
    pub fn test_recovered_count(&self) -> usize { self.autosave.recovered.len() }
    pub fn test_open_recovered(&mut self, ctx: &egui::Context) -> Result<()> { self.open_recovered(ctx, 0) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn copy_names_are_safe_on_every_system() {
        assert_eq!(super::file_name("Nhẫn cưới 01"), "Nhẫn cưới 01.om9");
        assert_eq!(super::file_name("a/b\\c:d*?"), "a_b_c_d__.om9");
        assert_eq!(super::file_name(" .. "), "drawing.om9");
    }
}
