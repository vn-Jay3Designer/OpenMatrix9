// SPDX-License-Identifier: LGPL-2.1-or-later
//! Options > Keyboard: the user's own keys, each running a Rhino-style command
//! macro. A key without a macro keeps the action built into OM9. The map is
//! one small file per computer; it can be exported and given to someone else.
use super::*;
use std::{collections::{BTreeMap, VecDeque}, path::PathBuf};

const FILE_BYTES: u64 = 256 * 1024;
const MAX_KEYS: usize = 1024;
pub(super) const MACRO_BYTES: usize = 2048;
const MAX_STEPS: usize = 256;

/// Keys that cannot carry a macro: Windows or text editing owns them.
const RESERVED: &[&str] = &["Ctrl+C", "Ctrl+X", "Ctrl+V", "Alt+F4", "Esc", "Enter", "Tab", "Backspace", "Up", "Down", "Left", "Right"];

/// Built-in actions, shown while the row is empty.
const BUILT_IN: &[(&str, &str)] = &[
    ("F2", "CommandHistory"), ("F4", "0,0,0"), ("F6", "gvObjectActionsView"), ("F7", "Grid"),
    ("F8", "Ortho"), ("F10", "PointsOn"), ("Ctrl+N", "New"), ("Ctrl+O", "Open"), ("Ctrl+S", "Save"),
    ("Ctrl+Shift+S", "SaveAs"), ("Ctrl+Y", "Redo"), ("Ctrl+Z", "Undo"), ("Ctrl+A", "SelAll"), ("Ctrl+Shift+Z", "Redo"),
];

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub(super) struct Keymap(BTreeMap<String, String>);

impl Keymap {
    fn key(text: &str) -> std::result::Result<String, String> {
        let key = om9_addons::keymap::normalize(text)?;
        if RESERVED.contains(&key.as_str()) { return Err(format!("{key} is used by Windows or text editing")); }
        Ok(key)
    }
    fn set(&mut self, key: &str, command: &str) -> std::result::Result<(), String> {
        let key = Self::key(key)?;
        let command = command.split_whitespace().collect::<Vec<_>>().join(" ");
        if command.len() > MACRO_BYTES { return Err(format!("{key}: macro is too long")); }
        if command.is_empty() { self.0.remove(&key); return Ok(()); }
        if self.0.len() >= MAX_KEYS && !self.0.contains_key(&key) { return Err("too many keys".into()); }
        self.0.insert(key, command);
        Ok(())
    }
    /// One key per line: `F1<tab>top`. Spaces work as well as a tab. Lines
    /// that cannot be used are returned, never dropped silently.
    fn read(text: &str) -> (Self, Vec<String>) {
        let (mut map, mut refused) = (Self::default(), Vec::new());
        for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
            if line.is_empty() || line.starts_with("//") || line.starts_with('#') { continue; }
            let (key, command) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            if let Err(reason) = map.set(key, command) { refused.push(format!("{key}: {reason}")); }
        }
        (map, refused)
    }
    fn write(&self) -> String {
        self.0.iter().map(|(key, command)| format!("{key}\t{command}\r\n")).collect()
    }
}

pub(super) fn read_text(path: &std::path::Path) -> Result<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path).and_then(|file| file.take(FILE_BYTES + 1).read_to_end(&mut bytes)).map_err(|error| Error::Io(error.to_string()))?;
    if bytes.len() as u64 > FILE_BYTES { return Err(Error::Budget("shortcut file")); }
    // Notepad on older Windows writes UTF-16.
    if let Some(wide) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let units: Vec<u16> = wide.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
        return String::from_utf16(&units).map_err(|_| Error::Invalid("shortcut file text"));
    }
    String::from_utf8(bytes).map_err(|_| Error::Invalid("shortcut file text"))
}
pub(super) fn write_text(path: &std::path::Path, text: &str) -> Result<()> {
    let parent = path.parent().ok_or(Error::Invalid("shortcut file path"))?;
    std::fs::create_dir_all(parent).map_err(|error| Error::Io(error.to_string()))?;
    let staging = parent.join(format!(".keyboard-{}.tmp", uuid::Uuid::new_v4()));
    std::fs::write(&staging, text).and_then(|()| std::fs::rename(&staging, path)).map_err(|error| {
        let _ = std::fs::remove_file(&staging);
        Error::Io(error.to_string())
    })
}

/// What the Keyboard page edits. OK applies it, Cancel drops it.
#[derive(Clone, Default)]
pub(super) struct Page {
    map: Keymap,
    new_key: String,
    new_macro: String,
    pub(super) capture: bool,
    selected: Option<String>,
    /// The row to bring into view once.
    reveal: bool,
    notice: Option<(bool, String)>,
}
impl Page {
    pub(super) fn of(map: &Keymap) -> Self { Self { map: map.clone(), ..Self::default() } }
    /// The table has the last word on a key that also stands in the fields below it.
    fn forget(&mut self, key: &str) {
        if self.new_key == key { self.new_key.clear(); self.new_macro.clear(); }
    }
    pub(super) fn merge(&mut self, map: Keymap) { self.map.0.extend(map.0); }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Picker { Import, Export }

#[derive(Default)]
pub(super) struct Keyboard {
    pub(super) map: Keymap,
    path: Option<PathBuf>,
    steps: VecDeque<Step>,
    pause: Option<String>,
    pub(super) picker: Option<Picker>,
}
impl Keyboard {
    pub(super) fn load(&mut self, path: PathBuf) -> Result<Vec<String>> {
        let exists = path.exists();
        self.path = Some(path);
        if !exists { return Ok(Vec::new()); }
        let (map, refused) = Keymap::read(&read_text(self.path.as_deref().expect("set above"))?);
        self.map = map;
        Ok(refused)
    }
    pub(super) fn apply(&mut self, map: Keymap) -> Result<()> {
        if map == self.map { return Ok(()); }
        if let Some(path) = &self.path { write_text(path, &map.write())?; }
        self.map = map;
        Ok(())
    }
    pub(super) fn running(&self) -> bool { !self.steps.is_empty() }
}

/// One step of a macro, in the order it is sent to the command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Step { Cancel, Enter, Pause, Text(String) }

/// Split a Rhino macro. `!` cancels, `'` marks a command that may run inside
/// another one, `_` and `-` are Rhino's language and script marks, `noecho` is
/// only about the printed text. A space is Enter between two inputs.
pub(super) fn parse_macro(text: &str) -> std::result::Result<Vec<Step>, String> {
    let mut words = Vec::new();
    let (mut word, mut quoted, mut started) = (String::new(), false, false);
    for c in text.chars() {
        match c {
            '"' => { quoted = !quoted; started = true; }
            c if c.is_whitespace() && !quoted => if std::mem::take(&mut started) { words.push(std::mem::take(&mut word)); },
            c => { word.push(c); started = true; }
        }
    }
    if quoted { return Err("the closing quote is missing".into()); }
    if started { words.push(word); }
    let mut steps = Vec::new();
    let mut words = words.into_iter().peekable();
    while let Some(word) = words.next() {
        let mut word = word.as_str();
        while let Some(rest) = word.strip_prefix(['!', '*']) { steps.push(Step::Cancel); word = rest; }
        let word = word.trim_start_matches('\'');
        let plain = word.trim_start_matches(['-', '_']);
        match plain.to_ascii_lowercase().as_str() {
            "" | "noecho" | "echo" => continue,
            "enter" | "return" => { steps.push(Step::Enter); continue; }
            "pause" => { steps.push(Step::Pause); continue; }
            "zoom" => {
                let (mut all, mut target) = (false, None);
                while let Some(option) = words.peek() {
                    match option.trim_start_matches(['-', '_']).to_ascii_lowercase().as_str() {
                        "all" | "a" => all = true,
                        "extents" | "e" => target = Some("ZoomExtents"),
                        "selected" | "s" => target = Some("ZoomSelected"),
                        _ => break,
                    }
                    words.next();
                }
                steps.push(Step::Text(match target {
                    Some(name) if all => format!("{name}All"),
                    Some(name) => name.to_owned(),
                    None => "Zoom".to_owned(),
                }));
                continue;
            }
            // The page name belongs to the command: `_OptionsPage _PlugIns`.
            "optionspage" => {
                let page = words.next().unwrap_or_default();
                steps.push(Step::Text(format!("OptionsPage {}", page.trim_start_matches(['-', '_'])).trim_end().to_owned()));
                continue;
            }
            // Rhino's grid switches live in document properties; OM9 shows the
            // grid lines and axes of a viewport together.
            "documentproperties" | "grid" if word.contains('-') => {
                let mut grid = false;
                while let Some(option) = words.peek() {
                    let option = option.trim_start_matches(['-', '_']).to_ascii_lowercase();
                    if !(["grid", "enter", "yes", "no", "toggle"].contains(&option.as_str()) || option.starts_with("show")) { break; }
                    grid |= option.starts_with("showgrid");
                    words.next();
                }
                if !grid { return Err(format!("{word}: only the grid switches can run from a key")); }
                steps.push(Step::Text("Grid".into()));
                continue;
            }
            // These read the rest of the line themselves.
            "viewcapturetofile" => {
                let rest: Vec<String> = std::iter::once(word.to_owned()).chain(words.by_ref()).collect();
                steps.push(Step::Text(rest.join(" ")));
                continue;
            }
            "ortho" | "planar" | "project" | "projectosnap" | "snap" | "gridsnap" | "osnap" | "smarttrack" | "snapsize" | "tsselection" => {
                let argument = words.peek().map(|next| next.trim_start_matches(['-', '_']).to_owned()).filter(|next| {
                    matches!(next.to_ascii_lowercase().as_str(), "on" | "off" | "yes" | "no" | "toggle" | "nextu" | "nextv" | "prevu" | "prevv")
                        || next.parse::<f64>().is_ok()
                });
                let name = if plain.eq_ignore_ascii_case("tsselection") { word } else { plain };
                match argument {
                    Some(argument) => { words.next(); steps.push(Step::Text(format!("{name} {argument}"))); }
                    None => steps.push(Step::Text(name.to_owned())),
                }
                continue;
            }
            _ => {}
        }
        // `-5` and `-1,2,0` are values, `-_Loft` is a command.
        let value = word.starts_with('-') && plain.starts_with(|c: char| c.is_ascii_digit() || c == '.');
        steps.push(Step::Text(if value { word } else { plain }.to_owned()));
    }
    if steps.len() > MAX_STEPS { return Err("the macro has too many steps".into()); }
    Ok(steps)
}

/// The pressed key as the map spells it.
fn pressed(key: Key, physical: Option<Key>, modifiers: Modifiers) -> Option<String> {
    let name = |key: Key| {
        let mut text = String::new();
        if modifiers.ctrl || modifiers.command { text.push_str("Ctrl+"); }
        if modifiers.alt { text.push_str("Alt+"); }
        if modifiers.shift { text.push_str("Shift+"); }
        text.push_str(if key == Key::Escape { "Esc" } else { key.name() });
        om9_addons::keymap::normalize(&text).ok()
    };
    // Shift+digit reports the printed sign; the physical key is the digit.
    name(key).or_else(|| physical.and_then(name))
}

/// Rows in Rhino's order; every other combination the user made follows.
fn standard_keys() -> impl Iterator<Item = String> {
    let functions = |prefix: &'static str| (1..=12).map(move |n| format!("{prefix}F{n}"));
    let letters = |prefix: &'static str| ('A'..='Z').map(move |c| format!("{prefix}{c}"));
    functions("").chain(functions("Ctrl+")).chain(functions("Ctrl+Shift+")).chain(functions("Alt+")).chain(functions("Shift+"))
        .chain(letters("Ctrl+")).chain(letters("Ctrl+Shift+")).chain(letters("Ctrl+Alt+"))
        .chain(('0'..='9').map(|c| format!("Ctrl+{c}")))
        .chain(["Home", "End", "PageUp", "PageDown", "Insert"].map(String::from))
        .filter(|key| Keymap::key(key).is_ok())
}

impl MatrixApp {
    /// Runs before every built-in key, so the user's macro wins.
    pub(super) fn keyboard_frame(&mut self, ctx: &egui::Context) {
        if !self.keyboard.map.0.is_empty()
            && ctx.input(|input| input.focused && input.events.iter().any(|event| matches!(event, egui::Event::Key { pressed: true, .. })))
            && self.keyboard_accepts(ctx)
        {
            let map = &self.keyboard.map.0;
            let mut found = None;
            ctx.input_mut(|input| {
                let mut typed = false;
                input.events.retain(|event| {
                    let egui::Event::Key { key, physical_key, pressed: true, repeat, modifiers, .. } = event else { return true; };
                    let Some((name, command)) = pressed(*key, *physical_key, *modifiers).and_then(|name| map.get_key_value(&name)) else { return true; };
                    typed |= modifiers.alt;
                    if !*repeat && found.is_none() { found = Some((name.clone(), command.clone())); }
                    false
                });
                // Ctrl+Alt+letter also types a letter on some keyboards.
                if typed { input.events.retain(|event| !matches!(event, egui::Event::Text(_))); }
            });
            if let Some((key, command)) = found { self.run_macro(&key, &command); }
        }
        self.select_all_key(ctx);
        self.run_macro_steps(ctx);
    }

    /// Ctrl+A selects every object, before a command or while it asks for objects. With text in
    /// the command line it still marks that text.
    fn select_all_key(&mut self, ctx: &egui::Context) {
        // An add-on command that asks for objects takes them from the selection itself.
        let collecting = self.controller.addon_session().is_some_and(|s| s.wants() == om9_addon_abi::session::Want::Objects);
        let idle = !self.controller.is_running() && self.controller.addon_session().is_none();
        if self.transcript.draft().is_empty() && (idle || collecting || self.controller.waits_for_objects())
            && self.keyboard_accepts(ctx)
            && ctx.input_mut(|input| input.focused && input.consume_key(egui::Modifiers::CTRL, Key::A))
        {
            if collecting {
                let result = self.controller.select_all().map(|_| ());
                self.feedback(result);
            } else {
                self.run_macro("Ctrl+A", "SelAll");
            }
        }
    }

    /// Text boxes, dialogs and menus keep their own keys.
    fn keyboard_accepts(&self, ctx: &egui::Context) -> bool {
        !self.viewport_menu_owns_frame
            && self.undo_settings_draft.is_none()
            && self.controller.layer_dialog().is_none()
            && self.controller.file_operation().is_none()
            && self.stl_profile_draft.is_none()
            && !self.memory_recovery_open
            && !self.cmd_ime_composing
            && !egui::Popup::is_any_open(ctx)
            && (!ctx.egui_wants_keyboard_input()
                || ctx.memory(|memory| memory.focused()) == Some(egui::Id::new("matrix-command-transcript")))
    }

    pub(super) fn run_macro(&mut self, key: &str, command: &str) {
        match parse_macro(command) {
            Ok(steps) => {
                self.transcript.append_history(&format!("{key}: {command}"));
                self.keyboard.steps = steps.into();
                self.keyboard.pause = None;
                self.transcript.set_draft("");
            }
            Err(reason) => { self.status.error(&format!("{key}: {reason}")); }
        }
    }

    fn stop_macro(&mut self) {
        self.keyboard.steps.clear();
        self.keyboard.pause = None;
    }

    /// Send steps until the command needs the user or a worker is busy.
    pub(super) fn run_macro_steps(&mut self, ctx: &egui::Context) {
        if !self.keyboard.running() { return; }
        self.current_ui_context = Some(ctx.clone());
        if ctx.input(|input| input.key_pressed(Key::Escape)) { self.stop_macro(); return; }
        while let Some(step) = self.keyboard.steps.front() {
            if *step != Step::Cancel && self.controller.background_step_pending() {
                ctx.request_repaint_after(std::time::Duration::from_millis(8));
                return;
            }
            // A command that asks for objects first gets them from the user.
            if let Step::Text(text) = step
                && self.controller.waits_for_objects() && !text.to_ascii_lowercase().starts_with("sel") {
                if self.keyboard.pause.is_none() { self.keyboard.pause = Some(String::new()); }
                return;
            }
            if self.keyboard.pause.as_deref() == Some("") {
                self.keyboard.pause = None;
                // Cancelled at the object prompt.
                if !self.controller.is_running() { self.stop_macro(); return; }
            }
            match self.keyboard.steps.pop_front().expect("checked above") {
                Step::Cancel => {
                    self.controller.cancel();
                    self.between = None;
                    self.elevator = None;
                    self.hover = None;
                    self.hover_view = None;
                    self.transcript.set_draft("");
                    self.transcript.set_prompt(&self.controller.prompt_with_options());
                }
                Step::Pause => {
                    let now = format!("{:?} {} {:?}", self.controller.command_run(), self.controller.prompt(), self.controller.point_constraint_base());
                    if !self.controller.is_running() { continue; }
                    if self.keyboard.pause.get_or_insert_with(|| now.clone()) == &now {
                        self.keyboard.steps.push_front(Step::Pause);
                        return;
                    }
                    self.keyboard.pause = None;
                }
                // Rhino ignores a spare Enter at the end of a macro; it must
                // not repeat the last command.
                Step::Enter => if self.macro_target_open() { self.send_macro_text("") },
                Step::Text(text) => {
                    let coordinates = text.contains(',') && text.split(',').all(|part| part.trim().parse::<f64>().is_ok());
                    if coordinates && !self.macro_target_open() {
                        self.status.info(&format!("{text}: start a command that asks for a point first"));
                        self.stop_macro();
                        return;
                    }
                    self.send_macro_text(&text);
                }
            }
        }
    }
    fn macro_target_open(&self) -> bool {
        self.controller.is_running() || self.controller.addon_session().is_some() || self.controller.addon_builder().is_some()
            || self.object_browser_open
    }

    pub(super) fn send_macro_text(&mut self, text: &str) {
        self.status.acknowledge();
        // An option such as `Diameter` leaves `Diameter=` waiting for its value.
        let waiting = self.transcript.draft().to_owned();
        self.transcript.set_draft(&if waiting.ends_with('=') { format!("{waiting}{text}") } else { text.to_owned() });
        self.submit_draft();
        if self.status.kind().is_failure() || !(self.transcript.draft().is_empty() || self.transcript.draft().ends_with('=')) {
            // The reason is already in the status line and the history.
            self.stop_macro();
            self.transcript.set_draft("");
        }
    }

    /// Matrix/Rhino view names. The matching viewport becomes active; when one
    /// viewport fills the screen, the named one takes its place.
    pub(super) fn named_view_command(&mut self, text: &str) -> bool {
        use om9_scene::workspace::ViewId;
        let view = match text.trim().trim_start_matches('\'').trim_start_matches(['-', '_']).to_ascii_lowercase().as_str() {
            "top" => ViewId::LookingDown,
            "front" => ViewId::ThroughFinger,
            "right" => ViewId::SideView,
            "perspective" => ViewId::Perspective,
            _ => return false,
        };
        let workspace = &mut self.controller.workspace;
        if workspace.maximized.is_some_and(|shown| shown != view) {
            if let Err(error) = workspace.toggle_maximize(view) { self.feedback(Err(error)); return true; }
        }
        self.controller.workspace.active = view;
        self.status.info(&format!("{} is the active viewport", view.title()));
        true
    }

    pub(super) fn load_keyboard(&mut self, path: PathBuf) {
        match self.keyboard.load(path) {
            Ok(refused) => for line in refused { self.transcript.append_history(&format!("Keyboard: {line}")); },
            Err(error) => self.transcript.append_history(&format!("Keyboard: {error}")),
        }
    }

    /// Load a shortcut file dropped on the window or chosen on either page. Key
    /// lists and alias lists look alike, so the content decides where it goes.
    fn import_shortcuts(&mut self, path: &std::path::Path) -> std::result::Result<String, String> {
        let text = read_text(path).map_err(|error| error.to_string())?;
        // Esc in a cell must not take the loaded lines away again.
        self.options.typing = None;
        if aliases::is_alias_file(&text) { return self.import_aliases(&text); }
        let (map, refused) = Keymap::read(&text);
        if map.0.is_empty() { return Err("no key or alias was found; each line is a key or an alias, a space, then its macro".into()); }
        let count = map.0.len();
        let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
        if let Some(draft) = self.options.draft.as_mut() {
            draft.keyboard.merge(map);
            self.options.page = Some(options::keyboard());
        } else {
            let mut merged = self.keyboard.map.clone();
            merged.0.extend(map.0);
            self.keyboard.apply(merged).map_err(|error| error.to_string())?;
        }
        let mut text = if vi { format!("Đã nạp {count} phím.") } else { format!("Loaded {count} keys.") };
        if !refused.is_empty() {
            text.push_str(if vi { " Không dùng được: " } else { " Not usable: " });
            text.push_str(&refused.join("; "));
        }
        Ok(text)
    }

    pub(super) fn drop_shortcut_file(&mut self, path: &std::path::Path) {
        let result = self.import_shortcuts(path);
        self.shortcut_notice(result);
    }
    fn shortcut_notice(&mut self, result: std::result::Result<String, String>) {
        let (ok, text) = match result { Ok(text) => (true, text), Err(text) => (false, text) };
        self.transcript.append_history(&format!("Shortcuts: {text}"));
        if ok { self.status.info(&text); } else { self.status.error(&text); }
        let aliases = self.options.page.is_some_and(options::Selection::is_aliases);
        if let Some(draft) = self.options.draft.as_mut() {
            if aliases {
                // The page counts its rows itself, so the notice leaves the counts out.
                draft.aliases.notice = Some((ok, draft.aliases.loaded.take().unwrap_or(text)));
            } else { draft.keyboard.notice = Some((ok, text)); }
        }
    }

    /// The native file window needs the frame, so it opens after the page.
    pub(super) fn service_keyboard_picker(&mut self, frame: &eframe::Frame) {
        let Some(picker) = self.keyboard.picker.take() else { return; };
        let aliases = self.options.page.is_some_and(options::Selection::is_aliases);
        let result = match crate::native_picker::pick_keyboard(frame, picker == Picker::Export, aliases) {
            Ok(None) => return,
            Ok(Some(path)) if picker == Picker::Import => self.import_shortcuts(&path),
            Ok(Some(path)) if aliases => self.export_aliases(&path),
            Ok(Some(path)) => {
                let map = self.options.draft.as_ref().map_or(&self.keyboard.map, |draft| &draft.keyboard.map);
                write_text(&path, &map.write()).map(|()| format!("{} keys exported", map.0.len())).map_err(|error| error.to_string())
            }
            Err(error) => Err(error.to_string()),
        };
        self.shortcut_notice(result);
    }

    /// Opened from the add-on window, next to Install.
    pub(super) fn open_keyboard_options(&mut self) {
        self.open_undo_settings_command("Options");
        self.options.page = Some(options::keyboard());
    }

    pub(super) fn keyboard_page(&mut self, ui: &mut egui::Ui, page: &mut Page) {
        let vi = self.controller.tr().lang() == om9_addons::i18n::Lang::Vi;
        ui.heading(if vi { "Keyboard (phím tắt)" } else { "Keyboard" });
        self.keyboard_table(ui, page);
        ui.add_space(4.);
        ui.label(if vi { "Tạo tổ hợp phím riêng:" } else { "Make your own key:" });
        ui.horizontal(|ui| {
            let label = if page.capture { if vi { "Bấm tổ hợp phím…" } else { "Press the keys…" } }
                else if page.new_key.is_empty() { if vi { "Chọn phím" } else { "Choose key" } } else { &page.new_key };
            let button = ui.add_sized([130., 22.], egui::Button::new(label).selected(page.capture));
            ui.data_mut(|data| data.insert_temp(egui::Id::new("keyboard-capture"), button.rect));
            if button.clicked() { page.capture = !page.capture; ui.memory_mut(|memory| memory.stop_text_input()); }
            let add_width = 70.;
            let field = ui.add_sized([(ui.available_width() - add_width).max(80.), 22.],
                egui::TextEdit::singleline(&mut page.new_macro).hint_text("! _Mirror Y Enter"));
            ui.data_mut(|data| data.insert_temp(egui::Id::new("keyboard-macro-field"), field.rect));
            let ready = !page.new_key.is_empty() && !page.new_macro.trim().is_empty();
            if ui.add_enabled(ready, egui::Button::new(if vi { "Thêm" } else { "Add" })).clicked() {
                let result = parse_macro(&page.new_macro).and_then(|_| page.map.set(&page.new_key, &page.new_macro));
                page.notice = match result {
                    Ok(()) => { let key = std::mem::take(&mut page.new_key); page.new_macro.clear(); page.selected = Some(key.clone()); page.reveal = true; Some((true, format!("{key} ✓"))) }
                    Err(reason) => Some((false, reason)),
                };
            }
        });
        if page.capture {
            let press = ui.input_mut(|input| {
                let press = input.events.iter().find_map(|event| match event {
                    egui::Event::Key { key, physical_key, pressed: true, modifiers, .. } => Some((*key, *physical_key, *modifiers)),
                    _ => None,
                });
                input.events.retain(|event| !matches!(event, egui::Event::Key { .. } | egui::Event::Text(_)));
                press
            });
            if let Some((key, physical, modifiers)) = press {
                page.capture = false;
                if key != Key::Escape {
                    match pressed(key, physical, modifiers).ok_or_else(|| "this key needs Ctrl or Alt".to_owned()).and_then(|name| Keymap::key(&name)) {
                        Ok(name) => { page.new_macro = page.map.0.get(&name).cloned().unwrap_or_default(); page.new_key = name; page.notice = None; }
                        Err(reason) => page.notice = Some((false, reason)),
                    }
                }
            }
        }
        ui.label(if vi { "Ô trống giữ chức năng có sẵn (chữ mờ). Dấu ! huỷ lệnh đang chạy trước." }
            else { "An empty row keeps the built-in action (grey). ! cancels the running command first." });
        ui.separator();
        if ui.link(if vi { "Tên gõ tắt trong ô lệnh (như c = Copy) nằm ở trang Aliases" } else { "Short names typed in the command line (c = Copy) are on the Aliases page" }).clicked() {
            self.options.goto = Some(options::aliases());
        }
        ui.horizontal(|ui| {
            if ui.button(if vi { "Nạp file…" } else { "Import…" }).clicked() { self.keyboard.picker = Some(Picker::Import); }
            if ui.button(if vi { "Xuất file…" } else { "Export…" }).clicked() { self.keyboard.picker = Some(Picker::Export); }
            // The row's macro goes away; its built-in action, if any, is back.
            let chosen = page.selected.clone().filter(|key| page.map.0.contains_key(key));
            if ui.add_enabled(chosen.is_some(), egui::Button::new(if vi { "Xoá" } else { "Delete" })).clicked()
                && let Some(key) = chosen { page.map.0.remove(&key); page.forget(&key); page.notice = None; }
        });
        if let Some((ok, text)) = &page.notice {
            ui.colored_label(if *ok { ui.visuals().text_color() } else { ui.visuals().error_fg_color }, text);
        }
        // The command of the row being looked at, checked as on the Aliases page.
        if let Some((key, command)) = page.selected.as_ref().and_then(|key| page.map.0.get_key_value(key))
            && let Some(problem) = self.shortcut_problem(command)
        {
            ui.colored_label(ui.visuals().warn_fg_color, format!("{key}: {}", problem.text(vi)));
        }
    }

    /// Rhino's table: key on the left, its macro on the right, edited in place.
    fn keyboard_table(&self, ui: &mut egui::Ui, page: &mut Page) {
        const ROW: f32 = 21.;
        const KEY_WIDTH: f32 = 112.;
        let standard: Vec<String> = standard_keys().collect();
        let mut keys: Vec<String> = page.map.0.keys().filter(|key| !standard.contains(key)).cloned().collect();
        keys.extend(standard);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            let key = ui.label("Key:").rect;
            ui.add_space((KEY_WIDTH - key.width()).max(0.));
            ui.label("Command macro:");
        });
        let line = egui::Stroke::new(1., ui.visuals().widgets.noninteractive.bg_stroke.color);
        ui.spacing_mut().item_spacing.y = 0.;
        let height = (ui.ctx().content_rect().height() - 330.).clamp(ROW * 6., 330.);
        egui::Frame::new().stroke(line).show(ui, |ui| {
            let mut area = egui::ScrollArea::vertical().id_salt("keyboard-map").max_height(height).auto_shrink([false, false]);
            if std::mem::take(&mut page.reveal) && let Some(at) = keys.iter().position(|key| page.selected.as_ref() == Some(key)) {
                area = area.vertical_scroll_offset(((at + 1) as f32 * ROW - height * 0.5).max(0.));
            }
            area.show_rows(ui, ROW, keys.len(), |ui, rows| for key in &keys[rows] {
                    let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::hover());
                    let id = egui::Id::new(("keyboard-macro", key));
                    let selected = page.selected.as_deref() == Some(key);
                    let split = row.left() + KEY_WIDTH;
                    let visuals = ui.visuals().clone();
                    if selected { ui.painter().rect_filled(row, 0., visuals.selection.bg_fill); }
                    let color = if selected { visuals.strong_text_color() } else { visuals.text_color() };
                    ui.painter().text(egui::pos2(row.left() + 6., row.center().y), egui::Align2::LEFT_CENTER, key,
                        egui::TextStyle::Body.resolve(ui.style()), color);
                    let mut text = page.map.0.get(key).cloned().unwrap_or_default();
                    let hint = BUILT_IN.iter().find(|(name, _)| name == key).map_or("", |(_, action)| action);
                    let area = Rect::from_min_max(egui::pos2(split + 4., row.top() + 1.), egui::pos2(row.right() - 2., row.bottom() - 1.));
                    let edit = ui.put(area, egui::TextEdit::singleline(&mut text).id(id).hint_text(hint)
                        .frame(egui::Frame::NONE).text_color(color).vertical_align(egui::Align::Center));
                    ui.data_mut(|data| data.insert_temp(id, area));
                    if edit.has_focus() { page.selected = Some(key.clone()); }
                    let left = Rect::from_min_max(row.min, egui::pos2(split, row.bottom()));
                    if ui.interact(left, id.with("key"), egui::Sense::click()).clicked() { edit.request_focus(); }
                    if edit.changed() {
                        page.forget(key);
                        // Keep the spaces while typing; OK stores it tidy.
                        if text.is_empty() { page.map.0.remove(key); }
                        else { page.map.0.insert(key.clone(), text.chars().take(MACRO_BYTES / 4).collect()); }
                    }
                    ui.painter().hline(row.x_range(), row.bottom(), line);
                    ui.painter().vline(split, row.y_range(), line);
                });
        });
        ui.spacing_mut().item_spacing.y = 5.;
    }

    pub(super) fn checked_keymap(page: &Page) -> Result<Keymap> {
        let mut map = Keymap::default();
        for (key, command) in &page.map.0 {
            parse_macro(command).and_then(|_| map.set(key, command)).map_err(|reason| Error::Io(format!("{key}: {reason}")))?;
        }
        // A key and macro filled in below the table count without Add.
        if !page.new_key.is_empty() && !page.new_macro.trim().is_empty() {
            let (key, command) = (&page.new_key, &page.new_macro);
            parse_macro(command).and_then(|_| map.set(key, command)).map_err(|reason| Error::Io(format!("{key}: {reason}")))?;
        }
        Ok(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use om9_core::{geometry::{Geometry, Mesh}, model::{Document, Entity}};
    use om9_scene::workspace::ViewId;

    /// A user's Rhino 5 / Matrix 9 key list, as shown on their Keyboard page.
    const MATRIX_KEYS: &str = "\u{feff}F1 top\r\nF2\tfront\r\nF3 right\r\nF4 0,0,0\r\nF5 perspective\r\nF6 ! -_gvObjectActionsView\r\n\
        F7 noecho -_DocumentProperties _Grid _ShowGrid _ShowGridAxes _Enter _Enter\r\nF8 '_Ortho\r\nF9\r\nF10 ! _PointsOn\r\nF11 ! _PointsOff\r\n\
        F12 ! -_gvObjectActions\r\nCtrl+F1 ! _Mirror Y Enter\r\nCtrl+F2 ! _Mirror X Enter\r\nCtrl+F4 ! _History\r\nCtrl+F5 ! _HistoryPurge\r\n";

    fn frame(app: &mut MatrixApp, ctx: &egui::Context, events: Vec<egui::Event>) {
        let mut output = ctx.run_ui(egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1280., 720.))), events, ..Default::default()
        }, |ui| app.show(ui));
        output.textures_delta.clear();
    }
    fn press(app: &mut MatrixApp, ctx: &egui::Context, key: Key, modifiers: Modifiers) {
        let event = |pressed| egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers };
        frame(app, ctx, vec![event(true)]);
        frame(app, ctx, vec![event(false)]);
        for _ in 0..200 {
            if !app.controller.background_step_pending() { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
            frame(app, ctx, vec![]);
        }
        frame(app, ctx, vec![]);
    }
    fn app(document: Document) -> (MatrixApp, egui::Context) {
        let mut app = MatrixApp::new(document).unwrap();
        let (map, refused) = Keymap::read(MATRIX_KEYS);
        assert!(refused.is_empty(), "{refused:?}");
        app.keyboard.apply(map).unwrap();
        let ctx = egui::Context::default();
        for _ in 0..3 { frame(&mut app, &ctx, vec![]); }
        (app, ctx)
    }
    fn triangle() -> Entity {
        Entity::new("t", Geometry::Mesh(Mesh { vertices: vec![[1., 2., 0.], [3., 2., 0.], [1., 5., 0.]], faces: vec![vec![0, 1, 2]], normals: vec![], colors: vec![], corner_uvs: vec![] }), None)
    }
    const NONE: Modifiers = Modifiers::NONE;
    const CTRL: Modifiers = Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };

    #[test]
    fn a_rhino_macro_is_split_into_steps() {
        use Step::*;
        let text = |value: &str| Text(value.into());
        assert_eq!(parse_macro("! _Mirror Y Enter").unwrap(), [Cancel, text("Mirror"), text("Y"), Enter]);
        assert_eq!(parse_macro("'_Ortho").unwrap(), [text("Ortho")]);
        assert_eq!(parse_macro("'_Ortho _On").unwrap(), [text("Ortho On")]);
        assert_eq!(parse_macro("!_Line 0,0,0 -5,2,0").unwrap(), [Cancel, text("Line"), text("0,0,0"), text("-5,2,0")]);
        assert_eq!(parse_macro("_SelAll _Move Pause 1,0,0").unwrap(), [text("SelAll"), text("Move"), Pause, text("1,0,0")]);
        assert_eq!(parse_macro("noecho -_DocumentProperties _Grid _ShowGrid _ShowGridAxes _Enter _Enter _Loft").unwrap(), [text("Grid"), text("Loft")]);
        assert_eq!(parse_macro("_Text \"two words\"").unwrap(), [text("Text"), text("two words")]);
        assert!(parse_macro("_Text \"open").is_err());
    }

    #[test]
    fn a_key_file_reads_back_and_reports_lines_it_cannot_use() {
        let (map, refused) = Keymap::read("F1 top\nctrl+shift+g\t! _Gem\nA _Line\nCtrl+V _Paste\nF99 x\n// note\n");
        assert_eq!(map.0.len(), 2);
        assert_eq!(map.0["Ctrl+Shift+G"], "! _Gem");
        assert_eq!(refused.len(), 3, "{refused:?}");
        assert_eq!(Keymap::read(&map.write()), (map, vec![]));
    }

    #[test]
    fn view_grid_and_ortho_keys_work_from_the_command_line_and_inside_a_command() {
        let (mut app, ctx) = app(Document::with_template_tolerance("keys"));
        for (key, view) in [(Key::F1, ViewId::LookingDown), (Key::F2, ViewId::ThroughFinger), (Key::F3, ViewId::SideView), (Key::F5, ViewId::Perspective)] {
            press(&mut app, &ctx, key, NONE);
            assert_eq!(app.controller.workspace.active, view, "{key:?}");
        }
        assert!(!app.command_history_open, "F2 has a macro, so the built-in window stays closed");
        app.controller.workspace.toggle_maximize(ViewId::Perspective).unwrap();
        press(&mut app, &ctx, Key::F1, NONE);
        assert_eq!(app.controller.workspace.maximized, Some(ViewId::LookingDown));
        let hidden = |app: &MatrixApp| app.controller.workspace.views[&ViewId::LookingDown].grid_hidden;
        let before = hidden(&app);
        press(&mut app, &ctx, Key::F7, NONE);
        assert_ne!(hidden(&app), before);
        // F4 answers a point prompt; F8 and F5 do not disturb it.
        app.controller.submit("Line").unwrap();
        let ortho = app.controller.ortho();
        press(&mut app, &ctx, Key::F8, NONE);
        assert_ne!(app.controller.ortho(), ortho);
        press(&mut app, &ctx, Key::F4, NONE);
        assert_eq!(app.controller.phase(), crate::session::CmdPhase::AwaitEnd);
        press(&mut app, &ctx, Key::F3, NONE);
        assert_eq!(app.controller.phase(), crate::session::CmdPhase::AwaitEnd);
        app.controller.cancel();
        press(&mut app, &ctx, Key::F4, NONE);
        assert!(!app.status.kind().is_failure(), "{}", app.status_line());
    }

    #[test]
    fn mirror_macros_use_the_selection_or_wait_for_one() {
        for (key, sign) in [(Key::F1, [-1., 1.]), (Key::F2, [1., -1.])] {
            for selected in [true, false] {
                let source = triangle();
                let id = source.id;
                let mut doc = Document::with_template_tolerance("mirror");
                doc.entities.insert(id, source);
                let (mut app, ctx) = app(doc);
                app.controller.workspace.active = ViewId::LookingDown;
                if selected { app.controller.select_objects(&[id]).unwrap(); }
                press(&mut app, &ctx, key, CTRL);
                if !selected {
                    assert_eq!(app.controller.document().entities.len(), 1);
                    assert!(app.keyboard.running(), "waits for the user's selection");
                    app.controller.select_objects(&[id]).unwrap();
                    app.controller.submit("").unwrap();
                    for _ in 0..3 { frame(&mut app, &ctx, vec![]); }
                }
                let entities = &app.controller.document().entities;
                assert_eq!(entities.len(), 2, "{key:?} {selected} {}", app.status_line());
                assert!(!app.controller.is_running() && !app.keyboard.running());
                let copy = entities.values().find(|entity| entity.id != id).unwrap();
                let Geometry::Mesh(copy) = &copy.geometry else { panic!("mesh expected") };
                let expected: Vec<_> = [[1., 2.], [3., 2.], [1., 5.]].map(|[x, y]: [f64; 2]| [x * sign[0], y * sign[1], 0.]).into();
                for (point, expected) in copy.vertices.iter().zip(&expected) {
                    for axis in 0..3 { assert!((point[axis] - expected[axis]).abs() < 1e-9, "{key:?} {:?}", copy.vertices); }
                }
            }
        }
    }

    #[test]
    fn object_action_point_and_history_keys_reach_their_commands() {
        let source = Entity::new("line", Geometry::Curve(om9_core::geometry::Curve::Line { start: [0.; 3], end: [10., 0., 0.], domain: [0., 10.] }), None);
        let id = source.id;
        let mut doc = Document::with_template_tolerance("actions");
        doc.entities.insert(id, source);
        let (mut app, ctx) = app(doc);
        for key in [Key::F6, Key::F12] {
            app.f6_open = false;
            press(&mut app, &ctx, key, NONE);
            assert!(app.f6_open, "{key:?}");
        }
        app.controller.select_objects(&[id]).unwrap();
        press(&mut app, &ctx, Key::F10, NONE);
        assert!(app.controller.top11_grip_mode().is_some(), "{}", app.status_line());
        press(&mut app, &ctx, Key::F11, NONE);
        assert!(app.controller.top11_grip_mode().is_none(), "{}", app.status_line());
        // `!` cancels the running command before the macro starts.
        app.controller.submit("Line").unwrap();
        press(&mut app, &ctx, Key::F4, CTRL);
        assert!(!app.controller.is_running());
        assert!(!app.status.kind().is_failure(), "{}", app.status_line());
        press(&mut app, &ctx, Key::F5, CTRL);
        assert!(!app.status_line().contains("unknown"), "{}", app.status_line());
    }

    #[test]
    fn exact_keys_only_and_text_boxes_keep_their_input() {
        let (mut app, ctx) = app(Document::with_template_tolerance("exact"));
        press(&mut app, &ctx, Key::F1, Modifiers { shift: true, ..CTRL });
        assert_eq!(app.controller.workspace.active, ViewId::Perspective, "Ctrl+Shift+F1 is not F1");
        app.open_keyboard_options();
        for _ in 0..3 { frame(&mut app, &ctx, vec![]); }
        press(&mut app, &ctx, Key::F1, NONE);
        assert_eq!(app.controller.workspace.active, ViewId::Perspective, "an open Options window keeps keys");
        // Edit F9 on the page and accept it.
        app.options.draft.as_mut().unwrap().keyboard.map.0.insert("F9".into(), "! _Line ".into());
        let mut draft = app.options.draft.clone().unwrap();
        app.apply_options_draft(draft.clone()).unwrap();
        assert_eq!(app.keyboard.map.0["F9"], "! _Line");
        draft.keyboard.map.0.insert("F9".into(), "_Text \"open".into());
        assert!(app.apply_options_draft(draft).is_err());
        assert_eq!(app.keyboard.map.0["F9"], "! _Line");
    }
}
