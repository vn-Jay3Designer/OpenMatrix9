// SPDX-License-Identifier: LGPL-2.1-or-later
//! Options > Aliases: short names typed in the command line, each running a
//! Rhino-style command macro. One small file per computer in the format Rhino
//! exports: an alias, a space, its macro. Names are case-insensitive.
use super::keyboard::{MACRO_BYTES, Picker, Step, parse_macro, read_text, write_text};
use super::*;
use std::{collections::{BTreeMap, BTreeSet}, path::PathBuf};

const MAX_ALIASES: usize = 4096;
const ALIAS_BYTES: usize = 64;

/// Commands the window runs before any catalog is asked.
const WINDOW_NAMES: &[&str] = &[
    "zoomselectedall", "optionspage", "options", "undosettings", "documentproperties", "top", "front", "right", "perspective",
    "grid", "ortho", "planar", "project", "projectosnap", "snap", "gridsnap", "osnap", "smarttrack", "snapsize",
    "apparentintersections", "commandhistory", "f6", "gvobjectactionsview", "gvobjectactions", "between", "history", "historypurge",
    "viewcapturetofile", "pointson", "pointsoff", "editpton", "copy", "mirror", "move", "rotate", "join", "split", "trim",
    "explode", "group", "ungroup", "delete",
];

/// Words people write between the steps of a macro. No command reads them, so
/// the macro would stop there.
const FILLERS: &[&str] = &["and", "object", "objects", "other"];

/// Lower-case alias → (alias as written, macro).
type Map = BTreeMap<String, (String, String)>;

fn check_name(alias: &str) -> std::result::Result<(), String> {
    if alias.is_empty() { return Err("the alias is empty".into()); }
    if alias.len() > ALIAS_BYTES { return Err(format!("{alias}: the alias is too long")); }
    if alias.contains(|c: char| c.is_whitespace() || c.is_control() || c == '"') || alias.starts_with(['!', '\'', '_', '-', '*']) {
        return Err(format!("{alias}: an alias is one word that starts with a letter or a digit"));
    }
    Ok(())
}

/// Every usable line, and the lines that cannot be kept with the reason.
fn read(text: &str) -> (Map, Vec<String>) {
    let (mut map, mut refused) = (Map::new(), Vec::new());
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.is_empty() || line.starts_with("//") || line.starts_with('#') { continue; }
        let (alias, command) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let command = command.trim();
        let result = check_name(alias).and_then(|()| {
            if command.is_empty() { return Err(format!("{alias}: no macro")); }
            if command.len() > MACRO_BYTES { return Err(format!("{alias}: the macro is too long")); }
            if map.len() >= MAX_ALIASES { return Err(format!("{alias}: too many aliases")); }
            Ok(())
        });
        match result {
            Ok(()) => if let Some((name, old)) = map.insert(alias.to_lowercase(), (alias.to_owned(), command.to_owned())) && old != command {
                refused.push(format!("{name} {old}: replaced by a later line"));
            },
            Err(reason) => refused.push(reason),
        }
    }
    (map, refused)
}
fn write(map: &Map) -> String {
    map.values().map(|(alias, command)| format!("{alias} {command}\r\n")).collect()
}

/// A key list starts its lines with keys (`F1`, `Ctrl+G`), an alias list with words.
pub(super) fn is_alias_file(text: &str) -> bool {
    let (mut aliases, mut keys) = (0, 0);
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        let mut words = line.split_whitespace();
        let Some(first) = words.next().filter(|first| !first.starts_with("//") && !first.starts_with('#')) else { continue };
        if om9_addons::keymap::normalize(first).is_ok() { keys += 1; } else if words.next().is_some() { aliases += 1; }
    }
    aliases > keys
}

#[derive(Default)]
pub(super) struct Aliases {
    map: Map,
    pub(super) path: Option<PathBuf>,
}
impl Aliases {
    pub(super) fn get(&self, typed: &str) -> Option<(&str, &str)> {
        if self.map.is_empty() { return None; }
        self.map.get(&typed.trim().to_lowercase()).map(|(alias, command)| (alias.as_str(), command.as_str()))
    }
    pub(super) fn apply(&mut self, map: Map) -> Result<()> {
        if map == self.map { return Ok(()); }
        if let Some(path) = &self.path { write_text(path, &write(&map))?; }
        self.map = map;
        Ok(())
    }
}

/// Why a macro cannot run as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Problem {
    /// The quote or the length is wrong.
    Broken(String),
    /// OM9 has no command of this name.
    Missing(String),
    /// A word no command reads; the macro without it is offered, never applied silently.
    Filler { word: String, fix: String },
}
impl Problem {
    pub(super) fn text(&self, vi: bool) -> String {
        match (self, vi) {
            (Self::Broken(reason), _) => reason.clone(),
            (Self::Missing(name), true) => format!("OM9 chưa có lệnh {name}."),
            (Self::Missing(name), false) => format!("OM9 has no command {name}."),
            (Self::Filler { word, fix }, true) => format!("Chữ “{word}” không phải lệnh hay tuỳ chọn. Gợi ý: {fix}"),
            (Self::Filler { word, fix }, false) => format!("“{word}” is not a command or an option. Suggestion: {fix}"),
        }
    }
}

#[derive(Clone, Default)]
struct Row {
    id: u64,
    alias: String,
    command: String,
    problem: Option<Problem>,
}

/// What the Aliases page edits. OK applies it, Cancel drops it.
#[derive(Clone, Default)]
pub(super) struct Page {
    rows: Vec<Row>,
    next: u64,
    selected: Option<u64>,
    /// The new row whose alias cell takes the keyboard.
    focus: Option<u64>,
    only_problems: bool,
    pub(super) notice: Option<(bool, String)>,
    /// What the last import says on the page.
    pub(super) loaded: Option<String>,
}
impl Page {
    fn push(&mut self, alias: String, command: String, problem: Option<Problem>) -> u64 {
        self.next += 1;
        self.rows.push(Row { id: self.next, alias, command, problem });
        self.next
    }
    fn sort(&mut self) { self.rows.sort_by_cached_key(|row| row.alias.to_lowercase()); }

    /// The table as it would be saved, or the first row that cannot be kept.
    pub(super) fn checked(&self) -> std::result::Result<Map, (u64, String)> {
        let mut map = Map::new();
        for row in &self.rows {
            let (alias, command) = (row.alias.trim(), row.command.trim());
            if alias.is_empty() && command.is_empty() { continue; }
            let refuse = |reason: String| (row.id, reason);
            check_name(alias).map_err(refuse)?;
            if command.is_empty() { return Err(refuse(format!("{alias}: the macro is empty"))); }
            if command.len() > MACRO_BYTES { return Err(refuse(format!("{alias}: the macro is too long"))); }
            parse_macro(command).map_err(|reason| refuse(format!("{alias}: {reason}")))?;
            if map.insert(alias.to_lowercase(), (alias.to_owned(), command.to_owned())).is_some() {
                return Err(refuse(format!("{alias}: this alias is already in the table")));
            }
        }
        Ok(map)
    }
    pub(super) fn show_refused(&mut self) -> bool {
        let Err((id, reason)) = self.checked() else { return false };
        self.selected = Some(id);
        self.focus = Some(id);
        self.only_problems = false;
        self.notice = Some((false, reason));
        true
    }
    /// Counted from the rows, so it follows every edit.
    fn summary(&self, vi: bool) -> String {
        let count = |missing: bool| self.rows.iter().filter(|row| row.problem.as_ref().is_some_and(|problem| matches!(problem, Problem::Missing(_)) == missing)).count();
        let (missing, attention) = (count(true), count(false));
        let blank = self.rows.iter().filter(|row| row.command.trim().is_empty()).count();
        summary(self.rows.len() - blank, self.rows.len() - blank - missing - attention, attention, missing, vi)
    }
    fn fixable(&self) -> usize { self.rows.iter().filter(|row| matches!(row.problem, Some(Problem::Filler { .. }))).count() }
}

fn summary(count: usize, works: usize, attention: usize, missing: usize, vi: bool) -> String {
    let mut text = if vi { format!("{count} alias: {works} chạy được") } else { format!("{count} aliases: {works} work") };
    if attention > 0 { text.push_str(&if vi { format!(", {attention} cần sửa câu lệnh") } else { format!(", {attention} need a small edit") }); }
    if missing > 0 { text.push_str(&if vi { format!(", {missing} gọi lệnh OM9 chưa có") } else { format!(", {missing} name a command OM9 does not have") }); }
    text.push('.');
    text
}

impl MatrixApp {
    #[cfg(feature = "test-fixtures")]
    pub fn test_import_aliases(&mut self, text: &str) -> std::result::Result<String, String> { self.import_aliases(text) }
    #[cfg(feature = "test-fixtures")]
    pub fn test_alias_problem(&self, command: &str) -> Option<String> {
        self.macro_problem(&self.lower_command_names(), command).map(|problem| problem.text(false))
    }

    pub(super) fn load_aliases(&mut self, path: PathBuf) {
        let exists = path.exists();
        self.aliases.path = Some(path.clone());
        if !exists { return; }
        match read_text(&path) {
            Ok(text) => {
                let (map, refused) = read(&text);
                self.aliases.map = map;
                for line in refused { self.transcript.append_history(&format!("Aliases: {line}")); }
            }
            Err(error) => self.transcript.append_history(&format!("Aliases: {error}")),
        }
    }

    pub(super) fn aliases_draft(&self) -> Page {
        let mut page = Page::default();
        if self.aliases.map.is_empty() { return page; }
        let names = self.lower_command_names();
        for (alias, command) in self.aliases.map.values() {
            page.push(alias.clone(), command.clone(), self.macro_problem(&names, command));
        }
        page
    }

    fn lower_command_names(&self) -> BTreeSet<String> {
        self.command_names().into_iter().map(|name| name.to_ascii_lowercase()).collect()
    }

    fn command_known(&self, names: &BTreeSet<String>, word: &str) -> bool {
        let lower = word.to_ascii_lowercase();
        WINDOW_NAMES.contains(&lower.as_str())
            || names.contains(&lower)
            || self.controller.addon_code(word).is_some()
            || lower.strip_prefix("clay").is_some_and(|rest| self.controller.addon_code(&format!("TSClay{rest}")).is_some())
            || Controller::is_selection_command(word)
            || crate::session::solid::feature_for_command(word).is_some()
            || crate::session::context_presets::ContextPreset::parse(word).is_some()
            || crate::file_lifecycle::FileKind::from_command(word).is_some()
            || Controller::availability(word).is_ok()
            || self.controller.resolve_typed_command(word).is_some_and(|id| Controller::view_command(word).is_some() || Controller::availability(id).is_ok())
            || super::sculpt::is_command(word)
    }

    fn macro_problem(&self, names: &BTreeSet<String>, command: &str) -> Option<Problem> {
        let steps = match parse_macro(command) { Ok(steps) => steps, Err(reason) => return Some(Problem::Broken(reason)) };
        let first = steps.iter().find_map(|step| match step { Step::Text(text) => text.split_whitespace().next(), _ => None })?;
        if !self.command_known(names, first) { return Some(Problem::Missing(first.to_owned())); }
        let filler = |word: &&str| FILLERS.contains(&word.to_ascii_lowercase().as_str());
        let words: Vec<&str> = command.split_whitespace().collect();
        let word = words.iter().skip(1).copied().find(|word| filler(&word))?;
        Some(Problem::Filler { word: word.to_owned(), fix: words.into_iter().filter(|word| !filler(word)).collect::<Vec<_>>().join(" ") })
    }

    pub(super) fn shortcut_problem(&self, command: &str) -> Option<Problem> {
        self.macro_problem(&self.lower_command_names(), command)
    }

    /// Whether the typed text runs the user's alias. While a command runs, its
    /// own options and values win; only a macro marked `'` may run inside it.
    pub(super) fn alias_applies(&self, typed: &str) -> bool {
        use crate::command_options::CommandOptionInterface;
        let Some((_, command)) = self.aliases.get(typed) else { return false };
        if !self.command_busy() { return true; }
        command.starts_with('\'')
            && (self.has_nested_point_prompt() || self.controller.waits_for_objects())
            && !self.controller.command_options().iter()
                .any(|option| option.id.name().to_lowercase().starts_with(&typed.trim().to_lowercase()))
            && self.controller.resolve_command_option(typed).is_none()
    }

    pub(super) fn command_busy(&self) -> bool {
        self.controller.is_running() || self.controller.addon_session().is_some() || self.controller.addon_builder().is_some()
    }

    pub(super) fn run_alias(&mut self, typed: &str) {
        let Some((alias, command)) = self.aliases.get(typed).map(|(alias, command)| (alias.to_owned(), command.to_owned())) else { return };
        // A name the table does not know still goes to the command line, which has the last word.
        if let Some(problem) = self.macro_problem(&self.lower_command_names(), &command).filter(|problem| !matches!(problem, Problem::Missing(_))) {
            let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
            let text = format!("{alias}: {} {}", problem.text(vi), if vi { "(sửa ở Options > Aliases)" } else { "(edit it in Options > Aliases)" });
            self.transcript.append_history(&text);
            self.status.error(&text);
            self.transcript.set_draft("");
            self.focus_cmd = true;
            return;
        }
        if self.command_busy() {
            // A view or snap switch inside the running command, which stays as it is.
            for step in parse_macro(&command).unwrap_or_default() {
                if let Step::Text(text) = step {
                    self.transcript.set_draft("");
                    self.send_macro_text(&text);
                }
            }
            return;
        }
        self.run_macro(&alias, &command);
        if let Some(ctx) = self.current_ui_context.clone() { self.run_macro_steps(&ctx); }
    }

    /// Add the lines of an alias file to the table. A line that needs attention
    /// is kept and marked, so nothing the user wrote is lost.
    pub(super) fn import_aliases(&mut self, text: &str) -> std::result::Result<String, String> {
        let (map, refused) = read(text);
        let names = self.lower_command_names();
        let problems: Vec<_> = map.values().map(|(_, command)| self.macro_problem(&names, command)).collect();
        let missing = problems.iter().filter(|problem| matches!(problem, Some(Problem::Missing(_)))).count();
        let attention = problems.iter().flatten().count() - missing;
        let (count, works) = (map.len(), problems.iter().filter(|problem| problem.is_none()).count());
        if works == 0 { return Err("no alias in this file runs a command of OM9".into()); }
        if let Some(draft) = self.options.draft.as_mut() {
            let page = &mut draft.aliases;
            page.rows.retain(|row| !map.contains_key(&row.alias.trim().to_lowercase()));
            for ((alias, command), problem) in map.into_values().zip(problems) { page.push(alias, command, problem); }
            page.sort();
            self.options.page = Some(options::aliases());
        } else {
            let mut merged = self.aliases.map.clone();
            merged.extend(map);
            self.aliases.apply(merged).map_err(|error| error.to_string())?;
        }
        let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
        let left_out = if refused.is_empty() { String::new() } else {
            format!(" {} {}", if vi { "Bỏ qua:" } else { "Left out:" }, refused.join("; "))
        };
        if let Some(draft) = self.options.draft.as_mut() {
            draft.aliases.loaded = Some(if vi { format!("Đã nạp {count} alias.{left_out}") } else { format!("Loaded {count} aliases.{left_out}") });
        }
        let text = format!("{} {}{left_out}", if vi { "Đã nạp" } else { "Loaded" }, summary(count, works, attention, missing, vi));
        Ok(text)
    }

    pub(super) fn export_aliases(&self, path: &std::path::Path) -> std::result::Result<String, String> {
        let map = match &self.options.draft { Some(draft) => draft.aliases.checked().map_err(|(_, reason)| reason)?, None => self.aliases.map.clone() };
        write_text(path, &write(&map)).map_err(|error| error.to_string())?;
        Ok(format!("{} aliases exported", map.len()))
    }

    pub(super) fn aliases_page(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
        ui.heading(if vi { "Aliases (tên gõ tắt)" } else { "Aliases" });
        self.aliases_table(ui, page);
        ui.add_space(4.);
        ui.horizontal(|ui| {
            if ui.button("Import").clicked() { self.keyboard.picker = Some(Picker::Import); }
            if ui.button("Export").clicked() { self.keyboard.picker = Some(Picker::Export); }
            if ui.button("New").clicked() {
                let id = page.push(String::new(), String::new(), None);
                page.selected = Some(id);
                page.focus = Some(id);
                page.only_problems = false;
                page.notice = None;
            }
            let at = page.rows.iter().position(|row| Some(row.id) == page.selected);
            if ui.add_enabled(at.is_some(), egui::Button::new("Delete")).clicked() && let Some(at) = at {
                page.rows.remove(at);
                page.selected = page.rows.get(at.min(page.rows.len().saturating_sub(1))).map(|row| row.id);
                page.notice = None;
            }
        });
        if let Some(problem) = page.rows.iter().find(|row| Some(row.id) == page.selected).and_then(|row| row.problem.clone()) {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ui.visuals().warn_fg_color, problem.text(vi));
                if matches!(problem, Problem::Filler { .. }) && ui.button(if vi { "Sửa theo gợi ý" } else { "Use the suggestion" }).clicked() {
                    self.use_suggestions(page, false);
                }
            });
        }
        if !page.rows.is_empty() { ui.label(page.summary(vi)); }
        let problems = page.rows.iter().filter(|row| row.problem.is_some()).count();
        if problems == 0 { page.only_problems = false; } else {
            ui.horizontal(|ui| {
                ui.checkbox(&mut page.only_problems, if vi { format!("Chỉ hiện {problems} dòng cần xem lại") } else { format!("Show only the {problems} rows to look at") });
                let fixable = page.fixable();
                if fixable > 1 && ui.button(if vi { format!("Sửa cả {fixable} dòng theo gợi ý") } else { format!("Use all {fixable} suggestions") }).clicked() {
                    self.use_suggestions(page, true);
                }
            });
        }
        if let Some((ok, text)) = &page.notice {
            ui.colored_label(if *ok { ui.visuals().text_color() } else { ui.visuals().error_fg_color }, text);
        }
        ui.label(if vi { "Gõ alias vào ô lệnh rồi Enter hoặc phím cách. Không phân biệt chữ hoa, chữ thường." }
            else { "Type the alias in the command line, then Enter or Space. Upper and lower case are the same." });
        if ui.link(if vi { "Tổ hợp phím (F1, Ctrl+G…) nằm ở trang Keyboard" } else { "Key combinations (F1, Ctrl+G…) are on the Keyboard page" }).clicked() {
            self.options.goto = Some(options::keyboard());
        }
    }

    fn use_suggestions(&self, page: &mut Page, all: bool) {
        let names = self.lower_command_names();
        for row in &mut page.rows {
            if (all || Some(row.id) == page.selected) && let Some(Problem::Filler { fix, .. }) = &row.problem {
                row.command = fix.clone();
                row.problem = self.macro_problem(&names, &row.command);
            }
        }
    }

    /// Alias on the left, its macro on the right; both are edited in place.
    fn aliases_table(&self, ui: &mut egui::Ui, page: &mut Page) {
        const ROW: f32 = 21.;
        const ALIAS_WIDTH: f32 = 128.;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            let alias = ui.label("Alias:").rect;
            ui.add_space((ALIAS_WIDTH - alias.width()).max(0.));
            ui.label("Command macro:");
        });
        let line = egui::Stroke::new(1., ui.visuals().widgets.noninteractive.bg_stroke.color);
        let shown: Vec<usize> = page.rows.iter().enumerate()
            .filter(|(_, row)| !page.only_problems || row.problem.is_some() || Some(row.id) == page.selected).map(|(at, _)| at).collect();
        ui.spacing_mut().item_spacing.y = 0.;
        let height = (ui.ctx().content_rect().height() - 370.).clamp(ROW * 6., 330.);
        let mut edited = None;
        egui::Frame::new().stroke(line).show(ui, |ui| {
            let mut area = egui::ScrollArea::vertical().id_salt("alias-map").max_height(height).auto_shrink([false, false]);
            if let Some(at) = page.focus.and_then(|id| shown.iter().position(|&at| page.rows[at].id == id)) {
                area = area.vertical_scroll_offset(((at + 1) as f32 * ROW - height * 0.5).max(0.));
            }
            area.show_rows(ui, ROW, shown.len(), |ui, rows| for &at in &shown[rows] {
                let row = &mut page.rows[at];
                let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::hover());
                let id = egui::Id::new(("alias-row", row.id));
                let selected = page.selected == Some(row.id);
                let split = rect.left() + ALIAS_WIDTH;
                let visuals = ui.visuals().clone();
                if selected { ui.painter().rect_filled(rect, 0., visuals.selection.bg_fill); }
                let color = if selected { visuals.strong_text_color() } else { visuals.text_color() };
                let cell = |left: f32, right: f32| Rect::from_min_max(egui::pos2(left, rect.top() + 1.), egui::pos2(right, rect.bottom() - 1.));
                let mark = if row.problem.is_some() { 20. } else { 2. };
                let mut edit = |ui: &mut egui::Ui, area: Rect, id: egui::Id, text: &mut String, limit: usize| {
                    ui.data_mut(|data| data.insert_temp(id, area));
                    ui.put(area, egui::TextEdit::singleline(text).id(id).char_limit(limit)
                        .frame(egui::Frame::NONE).text_color(color).vertical_align(egui::Align::Center))
                };
                let alias = edit(ui, cell(rect.left() + 6., split - 2.), id.with("alias"), &mut row.alias, ALIAS_BYTES);
                let command = edit(ui, cell(split + 4., rect.right() - mark), id.with("macro"), &mut row.command, MACRO_BYTES);
                if page.focus == Some(row.id) { alias.request_focus(); page.focus = None; }
                if alias.has_focus() || command.has_focus() { page.selected = Some(row.id); }
                if command.changed() { edited = Some(at); }
                if let Some(problem) = &row.problem {
                    let centre = egui::pos2(rect.right() - 11., rect.center().y);
                    ui.painter().circle_filled(centre, 7., Color32::from_rgb(214, 137, 16));
                    ui.painter().text(centre, egui::Align2::CENTER_CENTER, "!", egui::TextStyle::Small.resolve(ui.style()), Color32::WHITE);
                    ui.interact(Rect::from_center_size(centre, Vec2::splat(16.)), id.with("mark"), egui::Sense::hover())
                        .on_hover_text(problem.text(self.controller.tr().lang() == om9_addons::i18n::Lang::Vi));
                }
                ui.painter().hline(rect.x_range(), rect.bottom(), line);
                ui.painter().vline(split, rect.y_range(), line);
            });
        });
        if let Some(at) = edited {
            page.rows[at].problem = if page.rows[at].command.trim().is_empty() { None }
                else { self.macro_problem(&self.lower_command_names(), &page.rows[at].command) };
        }
        ui.spacing_mut().item_spacing.y = 5.;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use om9_core::model::Document;

    /// A user's own Rhino 5 / Matrix 9 export.
    const FILE: &str = include_str!("../../tests/fixtures/command-aliases.txt");

    fn frame(app: &mut MatrixApp, ctx: &egui::Context, events: Vec<egui::Event>) {
        let mut output = ctx.run_ui(egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1280., 720.))), events, ..Default::default()
        }, |ui| app.show(ui));
        output.textures_delta.clear();
    }
    fn key(key: Key) -> egui::Event { egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: Modifiers::NONE } }
    fn typed(app: &mut MatrixApp, ctx: &egui::Context, text: &str, end: Vec<egui::Event>) {
        app.focus_command_editor();
        frame(app, ctx, vec![]);
        frame(app, ctx, vec![egui::Event::Text(text.into())]);
        assert_eq!(app.transcript.draft(), text);
        frame(app, ctx, end);
        for _ in 0..3 { frame(app, ctx, vec![]); }
    }
    fn app(aliases: &str) -> (MatrixApp, egui::Context) {
        let mut app = MatrixApp::new(Document::with_template_tolerance("aliases")).unwrap();
        app.aliases.apply(read(aliases).0).unwrap();
        let ctx = egui::Context::default();
        for _ in 0..3 { frame(&mut app, &ctx, vec![]); }
        (app, ctx)
    }

    #[test]
    fn a_users_file_reads_back_whole() {
        let (map, refused) = read(FILE);
        assert_eq!((map.len(), refused.len()), (104, 0), "{refused:?}");
        assert_eq!(map["ze"], ("ZE".to_owned(), "'_Zoom _Extents".to_owned()));
        assert_eq!(read(&write(&map)), (map, vec![]));
        assert!(is_alias_file(FILE));
        assert!(!is_alias_file("F1 top\r\nCtrl+F1 ! _Mirror Y Enter\r\nF9\r\n"));
        let (map, refused) = read("a Line\nA Circle\nb\n'x Line\n");
        assert_eq!(map["a"].1, "Circle");
        assert_eq!(refused.len(), 3, "{refused:?}");
    }

    #[test]
    fn an_alias_wins_over_a_suggestion_and_space_runs_it() {
        // Without the alias, Enter on `l` completes to the first name with an l.
        for end in [vec![key(Key::Enter)], vec![key(Key::Space), egui::Event::Text(" ".into())]] {
            let (mut app, ctx) = app("l ! _Line\nsave ! _Circle");
            typed(&mut app, &ctx, "L", end.clone());
            assert_eq!(app.controller.running_feature(), Some(crate::session::LINE), "{}", app.status_line());
            assert_eq!(app.transcript.draft(), "");
            app.controller.cancel();
            typed(&mut app, &ctx, "save", end);
            assert_eq!(app.controller.running_feature(), Some("OM9-CURVE-005"), "{}", app.status_line());
        }
    }

    #[test]
    fn only_a_nested_macro_runs_inside_a_command() {
        let (mut app, ctx) = app("ze '_Zoom _Extents\noo '_Ortho\nl _Circle");
        app.controller.submit("Line").unwrap();
        let ortho = app.controller.ortho();
        typed(&mut app, &ctx, "oo", vec![key(Key::Enter)]);
        assert_ne!(app.controller.ortho(), ortho);
        assert_eq!(app.controller.running_feature(), Some(crate::session::LINE));
        assert!(!app.alias_applies("l"));
    }

    #[test]
    fn a_macro_that_cannot_run_says_why_and_offers_a_fix() {
        let (mut app, ctx) = app("mi Mirror and 0,0,0\nzl ZoomLens\nro Rotate And 0,0,0 And Other");
        typed(&mut app, &ctx, "zl", vec![key(Key::Enter)]);
        assert!(app.status_line().contains("ZoomLens"), "{}", app.status_line());
        app.open_keyboard_options();
        let mut page = app.options.draft.clone().unwrap().aliases;
        assert_eq!(page.fixable(), 2);
        app.use_suggestions(&mut page, true);
        let map = page.checked().unwrap();
        assert_eq!((map["mi"].1.as_str(), map["ro"].1.as_str()), ("Mirror 0,0,0", "Rotate 0,0,0"));
        page.push("MI".into(), "Line".into(), None);
        assert!(page.show_refused());
        assert!(page.notice.unwrap().1.contains("already"));
    }

    #[test]
    fn escape_leaves_the_cell_and_keeps_the_loaded_file() {
        let (mut app, ctx) = app("");
        app.open_keyboard_options();
        app.import_aliases(FILE).unwrap();
        for _ in 0..3 { frame(&mut app, &ctx, vec![]); }
        let row = |app: &MatrixApp| app.options.draft.as_ref().unwrap().aliases.rows[0].clone();
        let before = row(&app);
        let cell = egui::Id::new(("alias-row", before.id)).with("macro");
        for _ in 0..2 {
            ctx.memory_mut(|memory| memory.request_focus(cell));
            frame(&mut app, &ctx, vec![]);
            frame(&mut app, &ctx, vec![egui::Event::Text("xyz".into())]);
            assert!(row(&app).command.contains("xyz"), "{}", row(&app).command);
            frame(&mut app, &ctx, vec![key(Key::Escape)]);
            assert_eq!((row(&app).command, row(&app).problem), (before.command.clone(), before.problem.clone()));
            assert_eq!(app.options.draft.as_ref().unwrap().aliases.rows.len(), 104);
            frame(&mut app, &ctx, vec![]);
        }
        app.options.draft.as_mut().unwrap().keyboard.capture = true;
        frame(&mut app, &ctx, vec![key(Key::Escape)]);
        assert!(!app.options.draft.as_ref().unwrap().keyboard.capture);
        frame(&mut app, &ctx, vec![key(Key::Escape)]);
        assert!(app.options.draft.is_none() && app.undo_settings_draft.is_none());
    }

    #[test]
    fn the_summary_follows_the_rows() {
        let (mut app, _) = app("");
        app.open_keyboard_options();
        let text = app.import_aliases(FILE).unwrap();
        let mut page = app.options.draft.clone().unwrap().aliases;
        // Without the add-on packages two more names are unknown than in the window.
        assert_eq!(page.summary(false), "104 aliases: 81 work, 6 need a small edit, 17 name a command OM9 does not have.");
        assert!(text.contains("81 work"), "{text}");
        app.use_suggestions(&mut page, true);
        assert_eq!(page.summary(false), "104 aliases: 87 work, 17 name a command OM9 does not have.");
    }

    #[test]
    fn typed_cancel_ends_a_pending_pick() {
        let (mut app, ctx) = app("");
        for command in ["Pipe", "Move", "Line"] {
            app.controller.submit(command).unwrap();
            assert!(app.command_busy(), "{command}");
            typed(&mut app, &ctx, "Cancel", vec![key(Key::Enter)]);
            assert!(!app.command_busy(), "{command}: {}", app.status_line());
            assert_eq!(app.transcript.draft(), "");
        }
    }

    #[test]
    fn a_file_goes_to_the_page_it_belongs_to() {
        let path = std::env::temp_dir().join(format!("om9-aliases-{}.txt", uuid::Uuid::new_v4()));
        std::fs::write(&path, FILE).unwrap();
        let (mut app, ctx) = app("");
        app.open_keyboard_options();
        frame(&mut app, &ctx, vec![]);
        app.drop_shortcut_file(&path);
        assert!(app.options.page.unwrap().is_aliases());
        assert_eq!(app.options.draft.as_ref().unwrap().aliases.rows.len(), 104);
        assert!(app.aliases.map.is_empty(), "OK keeps it");
        std::fs::write(&path, "F1 top\nCtrl+G _Group\n").unwrap();
        app.drop_shortcut_file(&path);
        assert!(app.options.page.unwrap().is_keyboard());
        let draft = app.options.draft.clone().unwrap();
        app.apply_options_draft(draft).unwrap();
        assert_eq!(app.aliases.map.len(), 104);
        std::fs::remove_file(path).unwrap();
    }
}
