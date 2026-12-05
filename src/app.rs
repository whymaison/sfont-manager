// src/app.rs — TUI state machine

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use crate::config::{self, ConfigStore, ParsedConfig};
use crate::library::{export_profile_numbered, human_bytes, SoundFont};
use crate::profile::{diff_profiles, Profile, ProfileDiff};

/// Which screen the TUI is showing.
#[derive(Debug, Clone, PartialEq)]
pub enum Screen {
    Browser,
    SaveDialog,
    LoadDialog,
    /// Full-screen profile editor: shows the ordered font list for the current
    /// working selection and lets the user reorder entries before saving.
    ProfileEditor,
    DiffPick,
    DiffView,
    /// Pick a saved profile to export to a folder
    ExportPick,
    /// Scrollable result log (export operations)
    ResultLog,
    Popup,
    /// Config / blade-preset mapping screen (which fonts have configs)
    ConfigMap,
    /// File picker for choosing a config file to import
    ConfigPick,
    /// Warns that an upload's top/bottom differs from the stored template
    ConfigConfirm,
}

pub struct PickerEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
}

pub struct PendingImport {
    pub parsed: ParsedConfig,
    pub file_name: String,
    pub top_changed: bool,
    pub bottom_changed: bool,
}

pub struct App {
    // ── library ──────────────────────────────────────────────────────────────
    pub library: Vec<SoundFont>,
    pub library_path: PathBuf,

    // ── browser state ────────────────────────────────────────────────────────
    pub cursor: usize,
    pub selected: HashSet<String>,

    // ── profile management ───────────────────────────────────────────────────
    /// Display name of the current working profile.
    pub profile_name: String,
    /// Ordered list for the current working profile (drives export slot numbers).
    pub profile_order: Vec<String>,
    pub profiles_dir: PathBuf,
    pub saved_profiles: Vec<PathBuf>,

    // ── screens ──────────────────────────────────────────────────────────────
    pub screen: Screen,

    // ── text input (save dialog) ──────────────────────────────────────────────
    pub input_buffer: String,

    // ── load / export / diff-pick dialog ─────────────────────────────────────
    pub load_cursor: usize,

    // ── profile editor ────────────────────────────────────────────────────────
    /// Cursor position inside the profile editor list.
    pub editor_cursor: usize,
    /// When Some(i), the item at index i is being dragged (move mode).
    pub editor_drag: Option<usize>,

    // ── diff ─────────────────────────────────────────────────────────────────
    pub diff_pick_step: u8,
    pub diff_profile_a: Option<PathBuf>,
    pub diff_result: Option<DiffDisplay>,

    // ── result log ───────────────────────────────────────────────────────────
    pub result_log: Vec<String>,
    pub log_scroll: usize,

    // ── popup ────────────────────────────────────────────────────────────────
    pub popup_message: String,

    // ── configs ──────────────────────────────────────────────────────────────
    pub configs_dir: PathBuf,
    /// One store per blade count (3, 5, ...)
    pub stores: BTreeMap<usize, ConfigStore>,
    /// Blade count used by the config map and by export (None = fonts only)
    pub active_blades: Option<usize>,
    pub config_cursor: usize,
    pub config_only_missing: bool,
    pub picker_dir: PathBuf,
    pub picker_entries: Vec<PickerEntry>,
    pub picker_cursor: usize,
    pub pending_import: Option<PendingImport>,
    /// Screen the result log returns to on Esc
    pub log_return: Screen,
}

pub struct DiffDisplay {
    pub name_a: String,
    pub name_b: String,
    pub diff: ProfileDiff,
    pub size_a: u64,
    pub size_b: u64,
    pub files_a: u64,
    pub files_b: u64,
}

impl App {
    pub fn new(library: Vec<SoundFont>, library_path: PathBuf, profiles_dir: PathBuf) -> Self {
        let saved_profiles = Self::scan_profiles(&profiles_dir);
        let configs_dir = config::configs_dir(&library_path);
        let stores = config::load_all_stores(&configs_dir);
        let active_blades = stores.keys().next().copied();
        let picker_dir = config::config_library_dir(&library_path);
        App {
            library,
            library_path,
            cursor: 0,
            selected: HashSet::new(),
            profile_name: "new_profile".into(),
            profile_order: Vec::new(),
            profiles_dir,
            saved_profiles,
            screen: Screen::Browser,
            input_buffer: String::new(),
            load_cursor: 0,
            editor_cursor: 0,
            editor_drag: None,
            diff_pick_step: 0,
            diff_profile_a: None,
            diff_result: None,
            result_log: Vec::new(),
            log_scroll: 0,
            popup_message: String::new(),
            configs_dir,
            stores,
            active_blades,
            config_cursor: 0,
            config_only_missing: false,
            picker_dir,
            picker_entries: Vec::new(),
            picker_cursor: 0,
            pending_import: None,
            log_return: Screen::Browser,
        }
    }

    // ── profile helpers ───────────────────────────────────────────────────────

    pub fn scan_profiles(dir: &PathBuf) -> Vec<PathBuf> {
        match std::fs::read_dir(dir) {
            Ok(rd) => {
                let mut paths: Vec<PathBuf> = rd
                    .filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| p.extension().map(|x| x == "toml").unwrap_or(false))
                    .collect();
                paths.sort();
                paths
            }
            Err(_) => vec![],
        }
    }

    pub fn reload_profiles(&mut self) {
        self.saved_profiles = Self::scan_profiles(&self.profiles_dir);
    }

    pub fn reload_library(&mut self) {
        if let Ok(lib) = crate::library::scan_library(&self.library_path) {
            self.library = lib;
            if self.cursor >= self.library.len() {
                self.cursor = self.library.len().saturating_sub(1);
            }
        }
    }

    /// Build a Profile from the current selection using `profile_order` for
    /// ordering.  Any selected font not yet in `profile_order` is appended
    /// alphabetically so nothing is silently dropped.
    pub fn working_profile(&self) -> Profile {
        // Start with the saved order, keeping only still-selected fonts
        let mut fonts: Vec<String> = self
            .profile_order
            .iter()
            .filter(|n| self.selected.contains(*n))
            .cloned()
            .collect();

        // Append any newly-selected fonts not already in the order list
        let in_order: HashSet<&String> = fonts.iter().collect();
        let mut extras: Vec<String> = self
            .selected
            .iter()
            .filter(|n| !in_order.contains(*n))
            .cloned()
            .collect();
        extras.sort();
        fonts.extend(extras);

        Profile {
            name: self.profile_name.clone(),
            description: None,
            fonts,
        }
    }

    /// Open the profile editor for the current working selection.
    /// Syncs `profile_order` to match the working profile and opens the editor.
    pub fn open_profile_editor(&mut self) {
        let profile = self.working_profile();
        self.profile_order = profile.fonts;
        self.editor_cursor = 0;
        self.editor_drag = None;
        self.screen = Screen::ProfileEditor;
    }

    pub fn save_profile(&mut self) -> Result<(), String> {
        let name = self.input_buffer.trim().to_string();
        if name.is_empty() {
            return Err("Profile name cannot be empty".into());
        }
        std::fs::create_dir_all(&self.profiles_dir)
            .map_err(|e| format!("Cannot create profiles dir: {e}"))?;

        // Build profile using the current editor order
        let fonts = self.profile_order
            .iter()
            .filter(|n| self.selected.contains(*n))
            .cloned()
            .collect::<Vec<_>>();

        let profile = Profile {
            name: name.clone(),
            description: None,
            fonts,
        };
        self.profile_name = name.clone();
        let path = self.profiles_dir.join(format!("{name}.toml"));
        profile.save(&path).map_err(|e| format!("{e}"))?;
        self.reload_profiles();
        Ok(())
    }

    pub fn load_selected_profile(&mut self) -> Result<(), String> {
        let path = self
            .saved_profiles
            .get(self.load_cursor)
            .cloned()
            .ok_or("No profile selected")?;
        let profile = Profile::load(&path).map_err(|e| format!("{e}"))?;
        self.profile_name = profile.name.clone();
        self.selected = profile.fonts.iter().cloned().collect();
        // Preserve the saved order exactly
        self.profile_order = profile.fonts;
        Ok(())
    }

    // ── profile editor actions ────────────────────────────────────────────────

    pub fn editor_cursor_up(&mut self) {
        if self.editor_cursor > 0 {
            self.editor_cursor -= 1;
            // If dragging, move the item too
            if let Some(drag) = self.editor_drag {
                self.profile_order.swap(drag, drag - 1);
                self.editor_drag = Some(drag - 1);
            }
        }
    }

    pub fn editor_cursor_down(&mut self) {
        let max = self.profile_order.len().saturating_sub(1);
        if self.editor_cursor < max {
            self.editor_cursor += 1;
            if let Some(drag) = self.editor_drag {
                self.profile_order.swap(drag, drag + 1);
                self.editor_drag = Some(drag + 1);
            }
        }
    }

    /// Toggle grab/release of the item under the cursor.
    pub fn editor_toggle_drag(&mut self) {
        if self.editor_drag.is_some() {
            self.editor_drag = None;
        } else if !self.profile_order.is_empty() {
            self.editor_drag = Some(self.editor_cursor);
        }
    }

    /// Remove the font under the cursor from the profile_order (and selection).
    pub fn editor_remove_item(&mut self) {
        if self.profile_order.is_empty() {
            return;
        }
        let name = self.profile_order.remove(self.editor_cursor);
        self.selected.remove(&name);
        if self.editor_cursor > 0 && self.editor_cursor >= self.profile_order.len() {
            self.editor_cursor -= 1;
        }
        self.editor_drag = None;
    }

    // ── cursor helpers ────────────────────────────────────────────────────────

    pub fn toggle_selected(&mut self) {
        if let Some(font) = self.library.get(self.cursor) {
            let name = font.name.clone();
            if self.selected.contains(&name) {
                self.selected.remove(&name);
                self.profile_order.retain(|n| n != &name);
            } else {
                self.selected.insert(name.clone());
                // Append to end of order if not already there
                if !self.profile_order.contains(&name) {
                    self.profile_order.push(name);
                }
            }
        }
    }

    pub fn cursor_up(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
        }
    }
    pub fn cursor_down(&mut self) {
        if self.cursor + 1 < self.library.len() {
            self.cursor += 1;
        }
    }
    pub fn load_cursor_up(&mut self) {
        if self.load_cursor > 0 {
            self.load_cursor -= 1;
        }
    }
    pub fn load_cursor_down(&mut self) {
        if self.load_cursor + 1 < self.saved_profiles.len() {
            self.load_cursor += 1;
        }
    }

    // ── summary helpers ───────────────────────────────────────────────────────

    pub fn total_selected_size(&self) -> u64 {
        self.library
            .iter()
            .filter(|f| self.selected.contains(&f.name))
            .map(|f| f.size_bytes)
            .sum()
    }
    pub fn total_selected_files(&self) -> u64 {
        self.library
            .iter()
            .filter(|f| self.selected.contains(&f.name))
            .map(|f| f.file_count)
            .sum()
    }
    pub fn selected_size_human(&self) -> String {
        human_bytes(self.total_selected_size())
    }

    // ── diff ─────────────────────────────────────────────────────────────────

    pub fn diff_select(&mut self) {
        if self.diff_pick_step == 0 {
            if let Some(path) = self.saved_profiles.get(self.load_cursor).cloned() {
                self.diff_profile_a = Some(path);
                self.diff_pick_step = 1;
            }
        } else {
            let path_b = match self.saved_profiles.get(self.load_cursor).cloned() {
                Some(p) => p,
                None => return,
            };
            let path_a = match &self.diff_profile_a {
                Some(p) => p.clone(),
                None => return,
            };
            let prof_a = match Profile::load(&path_a) {
                Ok(p) => p,
                Err(e) => {
                    self.popup_message = format!("Error loading A: {e}");
                    self.screen = Screen::Popup;
                    return;
                }
            };
            let prof_b = match Profile::load(&path_b) {
                Ok(p) => p,
                Err(e) => {
                    self.popup_message = format!("Error loading B: {e}");
                    self.screen = Screen::Popup;
                    return;
                }
            };
            let diff = diff_profiles(&prof_a, &prof_b);
            self.diff_result = Some(DiffDisplay {
                size_a: prof_a.total_size(&self.library),
                size_b: prof_b.total_size(&self.library),
                files_a: prof_a.total_files(&self.library),
                files_b: prof_b.total_files(&self.library),
                name_a: prof_a.name.clone(),
                name_b: prof_b.name.clone(),
                diff,
            });
            self.diff_pick_step = 0;
            self.diff_profile_a = None;
            self.screen = Screen::DiffView;
        }
    }

    // ── export ────────────────────────────────────────────────────────────────

    /// Export the profile at `saved_profiles[load_cursor]`.
    /// Folder names in the export are prefixed with their slot number: "1-NAME".
    pub fn confirm_export(&mut self) {
        let path = match self.saved_profiles.get(self.load_cursor).cloned() {
            Some(p) => p,
            None => {
                self.popup_message = "No profile selected.".into();
                self.screen = Screen::Popup;
                return;
            }
        };
        let profile = match Profile::load(&path) {
            Ok(p) => p,
            Err(e) => {
                self.popup_message = format!("Load failed: {e}");
                self.screen = Screen::Popup;
                return;
            }
        };
        let dest = self
            .library_path
            .parent()
            .unwrap_or(&self.library_path)
            .join("profiles");

        // ── config pre-check (reported at the top of the log) ────────────────
        let mut notices: Vec<String> = Vec::new();
        let mut config_text: Option<(usize, String)> = None;
        match self.active_blades {
            None => notices.push("Config: not requested — exporting soundfonts only".into()),
            Some(n) => match self.stores.get(&n) {
                None => notices.push(format!(
                    "⚠ No {n}-blade configs stored — exporting soundfonts only, NO config generated"
                )),
                Some(store) => {
                    let missing = config::missing_for_profile(store, &self.library, &profile.fonts);
                    if missing.is_empty() {
                        match config::generate_config(store, &self.library, &profile.fonts) {
                            Ok(text) => config_text = Some((n, text)),
                            Err(e) => notices.push(format!("⚠ Config generation failed: {e}")),
                        }
                    } else {
                        notices.push(format!(
                            "⚠ NO CONFIG GENERATED — {} of {} fonts have no {n}-blade config (soundfonts exported anyway)",
                            missing.len(),
                            profile.fonts.len()
                        ));
                        for m in missing {
                            notices.push(format!("⚠   missing: {m}"));
                        }
                    }
                }
            },
        }

        match export_profile_numbered(&self.library, &dest, &profile.name, &profile.fonts) {
            Ok(log) => {
                let out = dest.join(&profile.name);
                let mut lines = vec![format!("Exported \"{}\" → {}", profile.name, out.display())];
                lines.extend(notices);
                if let Some((n, text)) = config_text {
                    let file = out.join(format!("{}_{}blades.h", profile.name, n));
                    match std::fs::write(&file, text) {
                        Ok(()) => lines.push(format!("✓ Config ({n} blades) written  →  {}", file.display())),
                        Err(e) => lines.push(format!("⚠ Could not write config: {e}")),
                    }
                }
                lines.extend(log);
                self.result_log = lines;
                self.log_scroll = 0;
                self.log_return = Screen::Browser;
                self.screen = Screen::ResultLog;
            }
            Err(e) => {
                self.popup_message = format!("Export failed: {e}");
                self.screen = Screen::Popup;
            }
        }
    }

    pub fn log_scroll_up(&mut self) {
        if self.log_scroll > 0 {
            self.log_scroll -= 1;
        }
    }
    pub fn log_scroll_down(&mut self, max: usize) {
        if self.log_scroll + 1 < max {
            self.log_scroll += 1;
        }
    }
}

// ─── config / blade-preset management ────────────────────────────────────────

impl App {
    pub fn show_log(&mut self, lines: Vec<String>, ret: Screen) {
        self.result_log = lines;
        self.log_scroll = 0;
        self.log_return = ret;
        self.screen = Screen::ResultLog;
    }

    pub fn reload_stores(&mut self) {
        self.stores = config::load_all_stores(&self.configs_dir);
        if let Some(n) = self.active_blades {
            if !self.stores.contains_key(&n) {
                self.active_blades = self.stores.keys().next().copied();
            }
        }
    }

    /// Cycle: each stored blade count, then "fonts only" (None).
    pub fn cycle_active_blades(&mut self) {
        let mut opts: Vec<Option<usize>> = self.stores.keys().map(|k| Some(*k)).collect();
        opts.push(None);
        let pos = opts.iter().position(|o| *o == self.active_blades).unwrap_or(opts.len() - 1);
        self.active_blades = opts[(pos + 1) % opts.len()];
        self.config_cursor = 0;
    }

    fn font_has_config(&self, font: &SoundFont, blades: usize) -> bool {
        match self.stores.get(&blades) {
            Some(store) => config::preset_for(store, &self.library, font).is_some(),
            None => false,
        }
    }

    pub fn has_config(&self, font: &SoundFont, blades: usize) -> bool {
        self.font_has_config(font, blades)
    }

    /// Library indices shown on the config map (optionally only fonts lacking a config).
    pub fn config_visible(&self) -> Vec<usize> {
        (0..self.library.len())
            .filter(|&i| match (self.config_only_missing, self.active_blades) {
                (true, Some(n)) => !self.font_has_config(&self.library[i], n),
                _ => true,
            })
            .collect()
    }

    pub fn open_config_map(&mut self) {
        self.reload_stores();
        self.config_cursor = 0;
        self.screen = Screen::ConfigMap;
    }

    pub fn config_cursor_up(&mut self) {
        if self.config_cursor > 0 {
            self.config_cursor -= 1;
        }
    }
    pub fn config_cursor_down(&mut self) {
        if self.config_cursor + 1 < self.config_visible().len() {
            self.config_cursor += 1;
        }
    }

    /// (fonts with config, total fonts, selected-profile fonts covered, selected total, missing names)
    pub fn config_coverage(&self, blades: usize) -> (usize, usize, usize, usize, Vec<String>) {
        let have = self.library.iter().filter(|f| self.font_has_config(f, blades)).count();
        let fonts = self.working_profile().fonts;
        let missing = match self.stores.get(&blades) {
            Some(store) => config::missing_for_profile(store, &self.library, &fonts),
            None => fonts.clone(),
        };
        (have, self.library.len(), fonts.len() - missing.len(), fonts.len(), missing)
    }

    // ── file picker ──────────────────────────────────────────────────────────

    pub fn open_config_picker(&mut self) {
        self.picker_dir = config::config_library_dir(&self.library_path);
        let _ = std::fs::create_dir_all(&self.picker_dir);
        self.load_picker_entries();
        self.screen = Screen::ConfigPick;
    }

    pub fn load_picker_entries(&mut self) {
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&self.picker_dir) {
            for e in rd.filter_map(|e| e.ok()) {
                let path = e.path();
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                if path.is_dir() {
                    dirs.push(PickerEntry { name: format!("{name}/"), path, is_dir: true });
                } else if path.extension().map(|x| x.eq_ignore_ascii_case("h")).unwrap_or(false) {
                    files.push(PickerEntry { name, path, is_dir: false });
                }
            }
        }
        dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        files.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        self.picker_entries = dirs;
        self.picker_entries.extend(files);
        self.picker_cursor = 0;
    }

    pub fn picker_up_dir(&mut self) {
        if let Some(parent) = self.picker_dir.parent().map(|p| p.to_path_buf()) {
            self.picker_dir = parent;
            self.load_picker_entries();
        }
    }

    pub fn picker_cursor_up(&mut self) {
        if self.picker_cursor > 0 {
            self.picker_cursor -= 1;
        }
    }
    pub fn picker_cursor_down(&mut self) {
        if self.picker_cursor + 1 < self.picker_entries.len() {
            self.picker_cursor += 1;
        }
    }

    pub fn picker_enter(&mut self) {
        let Some(entry) = self.picker_entries.get(self.picker_cursor) else { return };
        let (path, is_dir) = (entry.path.clone(), entry.is_dir);
        if is_dir {
            self.picker_dir = path;
            self.load_picker_entries();
        } else {
            self.begin_import(path);
        }
    }

    // ── import ───────────────────────────────────────────────────────────────

    fn begin_import(&mut self, path: PathBuf) {
        let file_name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                self.show_log(vec![format!("⚠ Cannot read {}: {e}", path.display())], Screen::ConfigMap);
                return;
            }
        };
        let parsed = match config::parse_config(&text) {
            Ok(p) => p,
            Err(e) => {
                self.show_log(vec![format!("⚠ Import failed for {file_name}: {e}")], Screen::ConfigMap);
                return;
            }
        };
        if let Some(existing) = self.stores.get(&parsed.blades) {
            let (top_changed, bottom_changed) = config::template_diff(existing, &parsed);
            if top_changed || bottom_changed {
                self.pending_import = Some(PendingImport { parsed, file_name, top_changed, bottom_changed });
                self.screen = Screen::ConfigConfirm;
                return;
            }
        }
        self.finish_import_with(parsed, &file_name, false);
    }

    /// Called from the confirm screen. `replace` = overwrite the stored top/bottom.
    pub fn finish_import(&mut self, replace: bool) {
        if let Some(p) = self.pending_import.take() {
            self.finish_import_with(p.parsed, &p.file_name, replace);
        } else {
            self.screen = Screen::ConfigMap;
        }
    }

    pub fn cancel_import(&mut self) {
        self.pending_import = None;
        self.screen = Screen::ConfigMap;
    }

    fn finish_import_with(&mut self, parsed: ParsedConfig, file_name: &str, replace: bool) {
        let n = parsed.blades;
        let existing = self.stores.get(&n).cloned();
        let (store, report) = config::apply_import(existing, &parsed, &self.library, file_name, replace);
        if let Err(e) = store.save(&self.configs_dir) {
            self.show_log(vec![format!("⚠ Could not save {n}-blade config store: {e}")], Screen::ConfigMap);
            return;
        }
        self.stores.insert(n, store);
        if self.active_blades.is_none() {
            self.active_blades = Some(n);
        }

        let mut lines = vec![format!(
            "Imported {file_name} as a {n}-blade config  ({} stored, {} overwritten, {} not in library)",
            report.added.len() + report.overwritten.len(),
            report.overwritten.len(),
            report.unmatched.len()
        )];
        lines.push(if report.templates_replaced {
            "✓ Top/bottom template replaced with the uploaded one".into()
        } else {
            "Top/bottom template kept as stored".into()
        });
        for w in &report.warnings {
            lines.push(format!("⚠ {w}"));
        }
        for l in &report.overwritten {
            lines.push(format!("✓ {l}  →  overwrote existing {n}-blade entry"));
        }
        for l in &report.added {
            lines.push(format!("✓ {l}  →  new {n}-blade entry"));
        }
        for (name, reason) in &report.unmatched {
            lines.push(format!("SKIP {name} ({reason})"));
        }
        self.show_log(lines, Screen::ConfigMap);
    }
}

