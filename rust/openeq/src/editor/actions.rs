//! Input handling: mouse, wheel and keys, the popup menus (band, preset, instance, FFT, choices,
//! settings), presets, the JSON import, theme files and the graph's edit context.

use super::graph::{self, Ctx};
use super::menu::{Menu, Open};
use super::panels::{self, Row};
use super::view::{key_note_at, note_frequency};
use super::widgets::{self, Hit};
use super::{theme, send_to, DynView, KnobDrag, OpenEqEditor, Tab, TextFor, LINKS};
use crate::controller;
use crate::dsp::response_model::{self as rm, FilterType};
use crate::params::{band as bk, bp, g, FILTER_TYPES, NUM_BANDS, PARAMS, STEREO_MODES};
use crate::{preset_import, registry, settings, state};
use openplugin::core::editor::{FileDialog, Key, Modifiers};
use std::sync::atomic::Ordering;

// Buttons.
pub const B_INST: i32 = 1;
pub const B_SETTINGS: i32 = 2;
pub const B_FULL: i32 = 3;
pub const B_MONITOR: i32 = 4;
pub const B_UNDO: i32 = 5;
pub const B_REDO: i32 = 6;
pub const B_A: i32 = 7;
pub const B_B: i32 = 8;
pub const B_PRESET: i32 = 9;
pub const B_SOURCE: i32 = 10;
pub const B_RANGE: i32 = 11;
pub const B_FFT: i32 = 12;
pub const B_KEYS: i32 = 13;
pub const B_GRAB: i32 = 14;
pub const B_LIST: i32 = 15;
pub const B_ALERT_OK: i32 = 16;
pub const B_INPUT_CLEAR: i32 = 17;
pub const B_OUTPUT_CLEAR: i32 = 18;
pub const B_INSPECTOR_HEADER: i32 = 19;
pub const B_PREV_BAND: i32 = 20;
pub const B_NEXT_BAND: i32 = 21;
pub const B_LIST_AREA: i32 = 22;
pub const B_THEME_SAVE: i32 = 23;
pub const B_THEME_LOAD: i32 = 24;
pub const B_SETTINGS_CLOSE: i32 = 25;
pub const B_SETTINGS_RESET: i32 = 26;
pub const B_SETTINGS_RESTORE: i32 = 27;
pub const B_ENGINE: i32 = 28;
pub const B_IO: i32 = 29;
pub const B_BAND_ADD: i32 = 30;
pub const B_BAND_DEL: i32 = 31;
pub const B_BAND_STRIP_AREA: i32 = 32;
/// The background of a popover and of the inspector: takes the click, does nothing.
pub const B_POPOVER_BG: i32 = 33;
pub const B_INSPECTOR_BG: i32 = 34;
pub const B_TAB0: i32 = 100;
pub const B_DYN_VIEW0: i32 = 110;
pub const B_SETTING_ROW0: i32 = 200;
pub const B_FAVOURITE0: i32 = 400;
/// One pill per band in the inspector's band strip: B_BAND_PILL0 + band.
pub const B_BAND_PILL0: i32 = 500;
// Toggles the editor handles itself.
pub const A_DYN_D: i32 = 1;
pub const A_LISTEN: i32 = 2;
pub const A_SOLO_T: i32 = 3;
pub const A_SOLO_S: i32 = 4;
pub const A_SPLIT_QUICK: i32 = 5;
/// Cycle tag: a filter-type choice, which also runs ensure_cut_slope.
pub const CYCLE_TYPE: i32 = 1;

// Menu tags.
const M_BAND: i32 = 1;
const M_PRESET: i32 = 2;
const M_INST: i32 = 3;
const M_FFT: i32 = 4;
const M_CHOICE: i32 = 5;
const M_SETTING: i32 = 6;
const M_SOURCE: i32 = 7;

/// The band of a band strip pill.
fn band_pill(id: i32) -> Option<usize> {
    (B_BAND_PILL0..B_BAND_PILL0 + NUM_BANDS as i32).contains(&id).then(|| (id - B_BAND_PILL0) as usize)
}

// File dialog tags.
const F_LOAD_PRESET: u32 = 1;
const F_IMPORT_JSON: u32 = 2;
const F_THEME_LOAD: u32 = 3;

const TYPE_BASE: i32 = 1000;
const STEREO_BASE: i32 = 2000;
const GROUP_ORDER: [&str; 9] = ["Type E", "Type G", "British N", "EQ 250", "Vintage Tube", "Tone Stack", "Blue", "Misc", "OpenEQ Extras"];

pub fn type_group(t: usize) -> &'static str {
    match t {
        17..=24 => "Type E",
        25 | 43 | 44 | 46 | 47 => "Type G",
        26..=29 => "British N",
        30..=32 => "EQ 250",
        33..=39 => "Vintage Tube",
        40 | 41 => "Tone Stack",
        42 | 45 => "Blue",
        8 | 13 | 14 | 16 => "Misc",
        9 | 12 => "OpenEQ Extras",
        _ => "",
    }
}

/// BandMenu::addTypeItems: favourites, the common types, then one submenu per family.
pub fn add_type_items(menu: &mut Menu, current: i32, base: i32) {
    let fav = settings::favourite_types();
    if !fav.is_empty() {
        let mut f = Menu::default();
        for t in fav.iter().copied().filter(|t| (0..FILTER_TYPES.len() as i32).contains(t)) {
            f.item_full(base + t, FILTER_TYPES[t as usize], true, t == current);
        }
        menu.sub("Favourites", f);
        menu.separator();
    }
    for (t, name) in FILTER_TYPES.iter().enumerate() {
        if type_group(t).is_empty() {
            menu.item_full(base + t as i32, *name, true, t as i32 == current);
        }
    }
    for group in GROUP_ORDER {
        let mut sub = Menu::default();
        for (t, name) in FILTER_TYPES.iter().enumerate() {
            if type_group(t) == group {
                sub.item_full(base + t as i32, *name, true, t as i32 == current);
            }
        }
        menu.sub(group, sub);
    }
}

/// What an open menu refers to.
#[derive(Default)]
pub struct MenuCtx {
    pub band: usize,
    pub param: usize,
    pub tag: i32,
    pub row: usize,
    pub user_files: Vec<std::path::PathBuf>,
    pub inst_rows: Vec<(i32, bool)>,
}

/// The graph's view of the editor while painting: reads only.
pub struct ReadCtx<'a> {
    pub ed: &'a OpenEqEditor,
}

macro_rules! read_methods {
    () => {
        fn tilt(&self) -> f32 {
            self.e().sh().map(|s| s.display_tilt.load()).unwrap_or(0.0)
        }
        fn dyn_gain_db(&self, band: usize) -> f32 {
            self.e().sh().map(|s| s.dyn_gain_db[band].load()).unwrap_or(0.0)
        }
        fn dyn_envelope_db(&self, band: usize) -> f32 {
            self.e().sh().map(|s| s.dyn_envelope_db[band].load()).unwrap_or(-100.0)
        }
        fn dyn_threshold_db(&self, band: usize) -> f32 {
            self.e().sh().map(|s| s.dyn_threshold_db[band].load()).unwrap_or(-24.0)
        }
        fn spectrum_source(&self) -> i32 {
            self.e().sh().map(|s| s.spectrum_source.load(Ordering::Relaxed)).unwrap_or(0)
        }
        fn v(&self, index: usize) -> f32 {
            self.e().v(index)
        }
    };
}

impl ReadCtx<'_> {
    fn e(&self) -> &OpenEqEditor {
        self.ed
    }
}

impl Ctx for ReadCtx<'_> {
    read_methods!();
    fn begin(&mut self, _: &str) {}
    fn set(&mut self, _: usize, _: f32) {}
    fn end(&mut self) {}
    fn remove_bands(&mut self, _: &[usize]) {}
    fn copy_band(&mut self, _: usize) {}
    fn paste_band(&mut self, _: usize) -> Option<usize> {
        None
    }
    fn duplicate_band(&mut self, _: usize) -> Option<usize> {
        None
    }
    fn undo(&mut self) {}
    fn redo(&mut self) {}
    fn set_audition(&mut self, _: bool, _: i32) {}
    fn set_tilt(&mut self, _: f32) {}
}

/// The graph's edit context: the editor's recorded writes.
pub struct EditCtx<'a> {
    pub ed: &'a mut OpenEqEditor,
}

impl EditCtx<'_> {
    fn e(&self) -> &OpenEqEditor {
        self.ed
    }
}

impl Ctx for EditCtx<'_> {
    read_methods!();
    fn begin(&mut self, name: &str) {
        self.ed.begin_edit(name);
    }
    fn set(&mut self, index: usize, value: f32) {
        self.ed.set_recorded(index, value);
    }
    fn end(&mut self) {
        self.ed.end_edit();
    }
    fn remove_bands(&mut self, bands: &[usize]) {
        let e = controller::remove_bands(&self.ed.values, bands);
        self.ed.apply_batch("Remove Bands", e);
    }
    fn copy_band(&mut self, band: usize) {
        self.ed.copy_band(band);
    }
    fn paste_band(&mut self, band: usize) -> Option<usize> {
        self.ed.paste_band(band, false)
    }
    fn duplicate_band(&mut self, band: usize) -> Option<usize> {
        let (slot, e) = controller::duplicate_band(&self.ed.values, band, false)?;
        self.ed.apply_batch("Duplicate Band", e);
        Some(slot)
    }
    fn undo(&mut self) {
        self.ed.undo();
    }
    fn redo(&mut self) {
        self.ed.redo();
    }
    fn set_audition(&mut self, holding: bool, band: i32) {
        if let Some(sh) = self.ed.sh() {
            sh.set_audition(holding, band);
        }
    }
    fn set_tilt(&mut self, db_per_oct: f32) {
        if let Some(sh) = self.ed.sh() {
            sh.set_display_tilt(db_per_oct);
        }
    }
}

fn mods_flags(m: Modifiers) -> i32 {
    (m.shift as i32) | ((m.ctrl as i32) << 1) | ((m.alt as i32) << 2) | ((m.command as i32) << 3)
}

impl OpenEqEditor {
    fn with_graph<T>(&mut self, f: impl FnOnce(&mut graph::Graph, &mut dyn Ctx, &mut Vec<graph::Event>) -> T) -> T {
        let mut gr = std::mem::take(&mut self.graph);
        let mut ev = std::mem::take(&mut self.pending_events);
        let out = {
            let mut ctx = EditCtx { ed: self };
            f(&mut gr, &mut ctx, &mut ev)
        };
        self.graph = gr;
        self.pending_events = ev;
        out
    }

    pub(super) fn copy_band(&mut self, band: usize) {
        let cap = controller::capture_band(&self.values, band);
        if let Some(sh) = self.sh() {
            sh.controller().clipboard = Some(cap);
        }
    }

    pub(super) fn paste_band(&mut self, band: usize, invert: bool) -> Option<usize> {
        let clip = self.sh()?.controller().clipboard.clone()?;
        let (slot, e) = controller::paste_band(&self.values, &clip, band, invert)?;
        self.apply_batch("Paste Band", e);
        Some(slot)
    }

    fn has_clipboard(&self) -> bool {
        self.sh().is_some_and(|s| s.controller().clipboard.is_some())
    }

    fn open_menu(&mut self, menu: Menu, x: f32, y: f32, tag: i32) {
        self.menu = Some(Open::new(menu, x, y, (0.0, 0.0, self.width, self.height), tag));
    }

    fn below(&self, id: i32) -> (f32, f32) {
        self.regions.iter().find(|r| r.hit == Hit::Button(id)).map(|r| (r.rect.0, r.rect.1 + r.rect.3)).unwrap_or((0.0, 0.0))
    }

    pub(super) fn open_band_menu(&mut self, band: usize, x: f32, y: f32) {
        let mut m = Menu::default();
        if controller::is_band_used(&self.values, band) {
            let ty = self.v(bp(band, bk::TYPE)) as i32;
            let stereo = self.v(bp(band, bk::STEREO)) as i32;
            let active = self.v(bp(band, bk::ACTIVE)) > 0.5;
            let dynamic = self.v(bp(band, bk::DYN_ON)) > 0.5;
            let splittable = (1..=4).contains(&stereo);
            let mut types = Menu::default();
            add_type_items(&mut types, ty, TYPE_BASE);
            m.sub("Types", types);
            let mut st = Menu::default();
            for (i, name) in STEREO_MODES.iter().enumerate() {
                st.item_full(STEREO_BASE + i as i32, *name, true, i as i32 == stereo);
            }
            m.sub("Stereo", st);
            m.separator();
            m.item(1, if active { "Disable" } else { "Enable" });
            m.item_full(2, if dynamic { "Disable Dynamic" } else { "Enable Dynamic" }, rm::supports_dynamics(FilterType::from_index(ty)), false);
            m.item(3, "Invert Gain");
            m.item_full(4, "Split to Opposite Channel", splittable, false);
            m.separator();
            m.item(5, "Copy");
            m.item(6, "Copy In Place");
            m.item(7, "Cut");
            m.item(10, "Remove");
        }
        if self.has_clipboard() {
            m.separator();
            m.item(8, "Paste");
            m.item(9, "Paste Inverted");
        }
        m.separator();
        m.item(11, "Sort by Frequency");
        m.item(12, "Sort by Type");
        m.item(13, "Clear All Bands");
        self.mctx.band = band;
        self.open_menu(m, x, y, M_BAND);
    }

    fn band_menu_choice(&mut self, id: i32) {
        let b = self.mctx.band;
        let mut next = b;
        if (STEREO_BASE..STEREO_BASE + 10).contains(&id) {
            self.begin_edit("Change Stereo Mode");
            self.set_recorded(bp(b, bk::STEREO), (id - STEREO_BASE) as f32);
            self.end_edit();
        } else if (TYPE_BASE..TYPE_BASE + FILTER_TYPES.len() as i32).contains(&id) {
            self.set_type(b, id - TYPE_BASE);
        } else {
            match id {
                1 => self.toggle_recorded(bp(b, bk::ACTIVE), "Toggle Band"),
                2 => self.toggle_recorded(bp(b, bk::DYN_ON), "Toggle Dynamic"),
                3 => {
                    self.begin_edit("Invert Gain");
                    self.set_recorded(bp(b, bk::GAIN), -self.v(bp(b, bk::GAIN)));
                    self.end_edit();
                }
                4 => {
                    if let Some((slot, e)) = controller::split_band(&self.values, b) {
                        self.apply_batch("Split Band", e);
                        next = slot;
                    }
                }
                5 => self.copy_band(b),
                6 => {
                    if let Some((slot, e)) = controller::duplicate_band(&self.values, b, false) {
                        self.apply_batch("Copy In Place", e);
                        next = slot;
                    }
                }
                7 => {
                    self.copy_band(b);
                    let e = controller::remove_bands(&self.values, &[b]);
                    self.apply_batch("Cut Band", e);
                }
                8 | 9 => {
                    if let Some(slot) = self.paste_band(b, id == 9) {
                        next = slot;
                    }
                }
                10 => {
                    let e = controller::remove_bands(&self.values, &[b]);
                    self.apply_batch("Remove Band", e);
                }
                11 | 12 => {
                    let e = controller::sort_bands(&self.values, id == 12);
                    self.apply_batch("Sort Bands", e);
                }
                13 => {
                    let e = controller::clear_all_bands(&self.values);
                    self.apply_batch("Clear All Bands", e);
                }
                _ => {}
            }
        }
        self.select_band(next);
    }

    fn set_type(&mut self, b: usize, t: i32) {
        self.begin_edit("Change Type");
        self.set_recorded(bp(b, bk::TYPE), t as f32);
        for e in controller::ensure_cut_slope(&self.values, b) {
            self.set_recorded(e.index, e.value);
        }
        self.end_edit();
    }

    fn toggle_recorded(&mut self, index: usize, name: &str) {
        let on = self.v(index) > 0.5;
        self.begin_edit(name);
        self.set_recorded(index, if on { 0.0 } else { 1.0 });
        self.end_edit();
    }

    fn open_preset_menu(&mut self) {
        let files = settings::list_user_presets();
        let mut m = Menu::default();
        m.item(1, "Init").item(2, "Tilt").item(3, "Presence").separator();
        let mut u = Menu::default();
        for (i, f) in files.iter().enumerate() {
            u.item(100 + i as i32, f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
        }
        let has = !files.is_empty();
        m.sub_enabled("User Presets", u, has);
        m.item(200, "Save Preset...").item(201, "Load Preset...").item(204, "Import JSON Preset...").separator();
        m.item(202, "Save as Default").item(203, "Reset to Default");
        self.mctx.user_files = files;
        let (x, y) = self.below(super::actions::B_PRESET);
        self.open_menu(m, x, y, M_PRESET);
    }

    fn preset_choice(&mut self, id: i32) {
        match id {
            1..=3 => self.factory(id as usize - 1),
            200 => {
                let (x, y) = self.below(B_PRESET);
                self.open_text((x, y, 240.0, 24.0), "Preset".into(), "Preset name (saved in the OpenEQ Presets folder)", TextFor::PresetName);
            }
            201 => self.file_request = Some(FileDialog { tag: F_LOAD_PRESET, title: "Load OpenEQ preset".into(), extensions: vec!["opeq".into(), "godeq".into()], multiple: false }),
            204 => self.file_request = Some(FileDialog { tag: F_IMPORT_JSON, title: "Import a JSON preset".into(), extensions: vec![], multiple: false }),
            202 => {
                let path = settings::default_preset_file();
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if std::fs::write(&path, state::preset_file(&self.values)).is_err() {
                    self.alert = Some(("Save as Default".into(), format!("Could not write {}.", path.display())));
                }
            }
            203 => self.factory(0),
            _ => {
                let i = (id - 100) as usize;
                if let Some(p) = self.mctx.user_files.get(i).cloned() {
                    self.load_preset_file(&p);
                }
            }
        }
    }

    fn factory(&mut self, index: usize) {
        let e = controller::factory_preset(&self.values, index);
        self.apply_batch("Load Preset", e);
        self.show_band(0);
    }

    pub(super) fn load_preset_file(&mut self, p: &std::path::Path) {
        let Ok(data) = std::fs::read(p) else { return };
        let mut next = self.values.clone();
        if state::load(&data, &mut next).is_none() {
            self.alert = Some(("Load Preset".into(), format!("{} is not an OpenEQ preset.", p.display())));
            return;
        }
        let e = controller::diff(&self.values, &next);
        self.apply_batch("Load Preset", e);
    }

    pub(super) fn import_json(&mut self, p: &std::path::Path) {
        let text = std::fs::read_to_string(p).unwrap_or_default();
        let r = preset_import::import(&text, &self.values);
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut body = format!("{} bands imported from {}.", r.bands_imported, name);
        for n in &r.notes {
            body.push('\n');
            body.push_str(n);
        }
        self.apply_batch("Import Preset", r.edits);
        self.alert = Some(("Preset Import".into(), body));
    }

    fn open_instance_menu(&mut self) {
        let snap = registry::snapshot();
        let link = LINKS.with(|l| l.borrow().get(&self.own_id).map(|t| t.0)).unwrap_or(0);
        let mut m = Menu::default();
        m.header("Edit in this window");
        self.mctx.inst_rows.clear();
        for (i, e) in snap.iter().enumerate() {
            let own = e.id == self.own_id;
            let label = if own { format!("{}  (this plug-in)", e.name) } else { e.name.clone() };
            m.item_full(1000 + i as i32, label, true, e.id == self.ctl_id);
            self.mctx.inst_rows.push((e.id, own));
        }
        m.separator();
        m.item(3, format!("Rename {}...", registry::display_name(self.ctl_id)));
        if snap.len() <= 1 {
            m.item_full(0, "No other OpenEQ instance in this process. Hosts that run each plug-in in its own process cannot show them here.", false, false);
        } else {
            let mut l = Menu::default();
            l.item_full(2, "Off", true, link == 0);
            for (i, e) in snap.iter().enumerate() {
                if e.id != self.own_id {
                    l.item_full(3000 + i as i32, e.name.clone(), true, e.id == link);
                }
            }
            m.sub(format!("Mirror parameters of {} with", registry::display_name(self.own_id)), l);
            m.item_full(0, "Only instances in this host process are listed", false, false);
        }
        let (x, y) = self.below(B_INST);
        self.open_menu(m, x, y, M_INST);
    }

    fn instance_choice(&mut self, id: i32) {
        match id {
            2 => LINKS.with(|l| {
                l.borrow_mut().remove(&self.own_id);
            }),
            3 => {
                let cur = self.sh().map(|s| s.controller().user_name.clone()).unwrap_or_default();
                let (x, y) = self.below(B_INST);
                self.open_text((x, y, 240.0, 24.0), cur, "Rename instance. Leave empty to use the track name.", TextFor::Rename(self.ctl_id));
            }
            1000..=2999 => {
                if let Some(&(iid, _)) = self.mctx.inst_rows.get((id - 1000) as usize) {
                    self.bind_to(iid);
                    self.refresh_badge();
                }
            }
            3000.. => {
                if let Some(&(iid, _)) = self.mctx.inst_rows.get((id - 3000) as usize) {
                    // The link starts from this instance's values: the other one takes them.
                    if let (Some(own), Some(other)) = (self.own.clone(), registry::shared_for(iid)) {
                        let vals = own.all_values();
                        for (i, v) in vals.iter().enumerate() {
                            send_to(other.instance_id, &other, i, *v, 3);
                        }
                        LINKS.with(|l| l.borrow_mut().insert(self.own_id, (iid, vals)));
                    }
                }
            }
            _ => {}
        }
    }

    fn open_fft_menu(&mut self) {
        let cur = super::spectrum::display_settings();
        let mut res = Menu::default();
        for (i, n) in ["Every bin", "Pairs of bins", "Groups of four", "Groups of eight"].iter().enumerate() {
            res.item_full(10 + i as i32, *n, true, i as i32 == cur.resolution);
        }
        let mut sp = Menu::default();
        for (i, n) in ["Fast", "Medium", "Slow"].iter().enumerate() {
            sp.item_full(20 + i as i32, *n, true, i as i32 == cur.speed);
        }
        let mut rg = Menu::default();
        for i in 0..3 {
            let v = 60.0 + 30.0 * i as f32;
            rg.item_full(30 + i, format!("{} dB", v as i32), true, (cur.range_db - v).abs() < 0.5);
        }
        // The FIR and offline render settings live in the Engine popover.
        let mut m = Menu::default();
        m.sub("Resolution", res).sub("Speed", sp).sub("Range", rg);
        if self.sh().is_some_and(|s| s.display_tilt.load().abs() > 1.0e-3) {
            m.separator().item(40, "Reset Display Tilt");
        }
        let (x, y) = self.below(B_FFT);
        self.open_menu(m, x, y, M_FFT);
    }

    fn fft_choice(&mut self, id: i32) {
        let mut s = super::spectrum::display_settings();
        match id {
            10..=13 => s.resolution = id - 10,
            20..=22 => s.speed = id - 20,
            30..=32 => s.range_db = 60.0 + 30.0 * (id - 30) as f32,
            40 => {
                if let Some(sh) = self.sh() {
                    sh.set_display_tilt(0.0);
                }
            }
            _ => {}
        }
        super::spectrum::set_display_settings(s);
    }

    fn open_source_menu(&mut self) {
        let cur = self.sh().map(|s| s.spectrum_source.load(Ordering::Relaxed)).unwrap_or(0);
        let mut m = Menu::default();
        for (i, n) in ["Post", "Pre", "Sidechain", "Waterfall", "Spectrogram", "3D Spectrogram"].iter().enumerate() {
            m.item_full(i as i32, *n, true, i as i32 == cur);
        }
        let (x, y) = self.below(B_SOURCE);
        self.open_menu(m, x, y, M_SOURCE);
    }

    /// A choice key's menu (CycleButton): the choices of `param`, the filter types grouped.
    fn open_choice_menu(&mut self, param: usize, grouped: bool, tag: i32, x: f32, y: f32) {
        let cur = self.v(param) as i32;
        let mut m = Menu::default();
        if grouped {
            add_type_items(&mut m, cur, 0);
        } else {
            for (i, n) in PARAMS[param].choices.iter().enumerate() {
                m.item_full(i as i32, *n, true, i as i32 == cur);
            }
        }
        self.mctx.param = param;
        self.mctx.tag = tag;
        self.open_menu(m, x, y, M_CHOICE);
    }

    fn choice_choice(&mut self, id: i32) {
        let param = self.mctx.param;
        if self.mctx.tag == CYCLE_TYPE {
            self.set_type(self.graph.selected, id);
        } else {
            self.set_param(param, id as f32);
        }
    }

    fn menu_chosen(&mut self, tag: i32, id: i32) {
        match tag {
            M_BAND => self.band_menu_choice(id),
            M_PRESET => self.preset_choice(id),
            M_INST => self.instance_choice(id),
            M_FFT => self.fft_choice(id),
            M_CHOICE => self.choice_choice(id),
            M_SETTING => self.setting_choice(id),
            M_SOURCE => {
                if let Some(sh) = self.sh() {
                    sh.set_spectrum_source(id);
                }
            }
            _ => {}
        }
    }

    // ---- settings ----

    fn setting_choice(&mut self, idx: i32) {
        let rows = panels::settings_rows();
        let Some(Row::Combo(_, key, _, _)) = rows.get(self.mctx.row).copied() else { return };
        match key {
            "fineTuneModifier" | "wheelInvertModifier" | "knobResetModifier" => settings::set_i32(key, panels::MOD_FLAGS[idx.clamp(0, 4) as usize]),
            "analyzerRefreshHz" => settings::set_i32(key, [15, 30, 60][idx.clamp(0, 2) as usize]),
            "guiScalePercent" => {
                let pc = [80, 90, 100, 110, 125, 150][idx.clamp(0, 5) as usize];
                settings::set_i32(key, pc);
                self.apply_gui_scale(pc as f32 / 100.0);
            }
            "theme" => {
                settings::set_i32(key, idx);
                theme::apply(idx);
            }
            _ => settings::set_i32(key, idx),
        }
    }

    fn apply_gui_scale(&mut self, s: f32) {
        self.gui_scale = s;
        let range = openplugin::core::editor::SizeRange::between(((1100.0 * s) as u32, (640.0 * s) as u32), ((1900.0 * s) as u32, (1200.0 * s) as u32));
        let (w, h) = ((self.width * s).round() as u32, (self.height * s).round() as u32);
        self.own_host.request_resize(&range, w, h);
    }

    fn setting_click(&mut self, row: usize, x: f32) {
        let rows = panels::settings_rows();
        let Some(r) = rows.get(row).copied() else { return };
        match r {
            Row::Toggle(_, key, on) => settings::set_bool(key, !on),
            Row::Combo(_, _, items, cur) => {
                let mut m = Menu::default();
                for (i, n) in items.iter().enumerate() {
                    m.item_full(i as i32, *n, true, i as i32 == cur);
                }
                self.mctx.row = row;
                let rr = self.regions.iter().find(|g| g.hit == Hit::Button(B_SETTING_ROW0 + row as i32)).map(|g| g.rect).unwrap_or_default();
                self.open_menu(m, rr.0, rr.1 + rr.3, M_SETTING);
            }
            Row::Slider(_, key, lo, hi, _, _) => {
                self.settings_slider = Some(row);
                let tr = self.settings_list.0 + 300.0;
                let t = ((x - tr) / 300.0).clamp(0.0, 1.0);
                let v = if hi / lo.max(1.0) > 50.0 { lo * (hi / lo).powf(t) } else { lo + (hi - lo) * t };
                let v = v.round();
                if let Some(rest) = key.strip_prefix("knobSpeed.") {
                    let ctl: i32 = rest[..1].parse().unwrap_or(0);
                    settings::set_knob_speed_factor(ctl, rest.ends_with("wheel"), v / 100.0);
                } else {
                    settings::set_f64(key, v as f64);
                }
            }
            Row::Button(..) | Row::Header(_) => {}
        }
    }

    // ---- buttons ----

    fn button(&mut self, id: i32, x: f32, y: f32, clicks: u32) {
        match id {
            B_INST => self.open_instance_menu(),
            B_SETTINGS => self.settings_open = true,
            B_FULL => {
                let s = self.gui_scale;
                let range = openplugin::core::editor::SizeRange::between(((1100.0 * s) as u32, (640.0 * s) as u32), ((1900.0 * s) as u32, (1200.0 * s) as u32));
                if self.full {
                    let (w, h) = self.restore;
                    self.own_host.request_resize(&range, w, h);
                } else {
                    self.restore = ((self.width * s) as u32, (self.height * s) as u32);
                    self.own_host.request_resize(&range, range.max.0, range.max.1);
                }
                self.full = !self.full;
            }
            B_MONITOR => {
                if let Some(sh) = self.sh() {
                    let m = (sh.monitor_mode.load(Ordering::Relaxed) + 1) % 5;
                    sh.set_monitor_mode(m);
                }
            }
            B_UNDO => self.undo(),
            B_REDO => self.redo(),
            B_A | B_B => {
                let want = (id - B_A) as usize;
                let Some(sh) = self.ctl.clone() else { return };
                let edits = {
                    let mut c = sh.controller();
                    if c.ab_slot == want { None } else { Some(c.switch_ab(&self.values)) }
                };
                if let Some(e) = edits {
                    self.apply_plain(e);
                }
            }
            B_PRESET => self.open_preset_menu(),
            B_SOURCE => self.open_source_menu(),
            B_ENGINE => self.toggle_popover(true),
            B_IO => self.toggle_popover(false),
            B_POPOVER_BG | B_INSPECTOR_BG => {}
            B_BAND_ADD => self.add_band(),
            B_BAND_DEL => {
                let b = self.graph.selected;
                if controller::is_band_used(&self.values, b) {
                    let e = controller::remove_bands(&self.values, &[b]);
                    self.apply_batch("Remove Band", e);
                    let next = (0..NUM_BANDS).find(|&i| controller::is_band_used(&self.values, i)).unwrap_or(0);
                    self.show_band(next);
                }
            }
            B_RANGE => {
                let c = graph::range_db();
                graph::set_range_db(if c < 13.0 { 18.0 } else if c < 19.0 { 30.0 } else { 12.0 });
            }
            B_FFT => self.open_fft_menu(),
            B_KEYS => self.keys_visible = !self.keys_visible,
            B_GRAB => {
                let a = !self.graph.grab_armed;
                self.set_grab(a);
            }
            B_LIST => {
                self.tab = if self.tab == Tab::List { Tab::Eq } else { Tab::List };
                self.inspector_open = true;
            }
            B_ALERT_OK => self.alert = None,
            B_INPUT_CLEAR => {
                if let Some(sh) = self.sh() {
                    sh.clear_input_max();
                }
            }
            B_OUTPUT_CLEAR => {
                if let Some(sh) = self.sh() {
                    sh.clear_meter_clip();
                }
            }
            B_INSPECTOR_HEADER => {
                let l = self.layout();
                self.inspector_drag = Some((x, y, l.inspector.0, l.inspector.1, false));
            }
            B_PREV_BAND | B_NEXT_BAND => self.step_band(if id == B_PREV_BAND { -1 } else { 1 }),
            B_LIST_AREA => self.list_down(x, y, clicks),
            B_THEME_SAVE => {
                let (x, y) = (self.settings_list.0, self.settings_list.1);
                self.open_text((x, y, 240.0, 24.0), "My Theme".into(), "Theme name (saved in the OpenEQ folder)", TextFor::ThemeName);
            }
            B_THEME_LOAD => self.file_request = Some(FileDialog { tag: F_THEME_LOAD, title: "Load an OpenEQ theme".into(), extensions: vec!["opeq_theme".into()], multiple: false }),
            B_SETTINGS_CLOSE => self.settings_open = false,
            B_SETTINGS_RESET => {
                settings::reset_to_defaults();
                theme::apply_from_settings();
                self.apply_gui_scale(settings::gui_scale_percent() as f32 / 100.0);
            }
            B_SETTINGS_RESTORE => {
                let s = self.gui_scale;
                let range = openplugin::core::editor::SizeRange::between(((1100.0 * s) as u32, (640.0 * s) as u32), ((1900.0 * s) as u32, (1200.0 * s) as u32));
                self.own_host.request_resize(&range, (super::BASE_W * s) as u32, (super::BASE_H * s) as u32);
                self.full = false;
            }
            i if (B_TAB0..B_TAB0 + panels::TABS.len() as i32).contains(&i) => self.set_tab(panels::TABS[(i - B_TAB0) as usize]),
            i if (B_DYN_VIEW0..B_DYN_VIEW0 + 2).contains(&i) => self.dyn_view = [DynView::Main, DynView::Detector][(i - B_DYN_VIEW0) as usize],
            i if (B_FAVOURITE0..B_FAVOURITE0 + 64).contains(&i) => {
                let t = i - B_FAVOURITE0;
                let mut f = settings::favourite_types();
                if let Some(p) = f.iter().position(|&x| x == t) {
                    f.remove(p);
                } else {
                    f.push(t);
                }
                settings::set_favourite_types(&f);
            }
            i if (B_SETTING_ROW0..B_FAVOURITE0).contains(&i) => self.setting_click((i - B_SETTING_ROW0) as usize, x),
            _ => {
                if let Some(b) = band_pill(id) {
                    self.select_band(b);
                }
            }
        }
    }

    /// The Engine (`engine`) or Master I/O popover: opens it and closes the other, or closes it.
    fn toggle_popover(&mut self, engine: bool) {
        let open = if engine { !self.engine_open } else { !self.io_open };
        self.engine_open = engine && open;
        self.io_open = !engine && open;
    }

    /// Shows the first free band slot and selects it.
    fn add_band(&mut self) {
        if let Some(slot) = controller::find_free_band_slot(&self.values) {
            self.begin_edit("Add Band");
            self.set_recorded(bp(slot, bk::ACTIVE), 1.0);
            self.set_recorded(bp(slot, bk::SHOWN), 1.0);
            self.end_edit();
            self.select_band(slot);
        }
    }

    /// How far the band strip scrolls: until its rightmost pill meets the strip's right edge. A strip
    /// that leaves scrolled-out pills unregistered gets one wheel step more, so it never sticks.
    fn band_strip_max(&self) -> f32 {
        let Some(strip) = self.regions.iter().find(|r| r.hit == Hit::Button(B_BAND_STRIP_AREA)).map(|r| r.rect) else { return 0.0 };
        let pills: Vec<_> = self.regions.iter().filter(|r| matches!(r.hit, Hit::Button(id) if band_pill(id).is_some())).map(|r| r.rect).collect();
        let right = pills.iter().map(|p| p.0 + p.2).fold(strip.0, f32::max);
        let slack = if pills.len() < panels::used_bands(self).len() { 40.0 } else { 0.0 };
        (self.band_strip_scroll + right - (strip.0 + strip.2)).max(0.0) + slack
    }

    fn step_band(&mut self, dir: i32) {
        let used = panels::used_bands(self);
        let cur = self.graph.selected;
        let next = if used.is_empty() {
            (cur as i32 + dir).rem_euclid(NUM_BANDS as i32) as usize
        } else {
            let pos = used.iter().position(|&b| b == cur);
            match pos {
                Some(p) => used[(p as i32 + dir).rem_euclid(used.len() as i32) as usize],
                None => used[0],
            }
        };
        self.select_band(next);
    }

    fn action(&mut self, id: i32) {
        let b = self.graph.selected;
        match id {
            A_DYN_D => {
                // D on: the band goes dynamic; with neither panel on, Above starts on. Shows the DYN tab.
                let on = self.v(bp(b, bk::DYN_ON)) > 0.5;
                self.begin_edit("Toggle Dynamic");
                self.set_recorded(bp(b, bk::DYN_ON), if on { 0.0 } else { 1.0 });
                if !on && self.v(bp(b, bk::DYN_BELOW_ON)) < 0.5 && self.v(bp(b, bk::DYN_ABOVE_ON)) < 0.5 {
                    self.set_recorded(bp(b, bk::DYN_ABOVE_ON), 1.0);
                }
                self.end_edit();
                if !on {
                    self.set_tab(Tab::Dyn);
                }
            }
            A_LISTEN => {
                self.listen = !self.listen;
                if let Some(sh) = self.sh() {
                    sh.set_detector_audition(self.listen, if self.listen { b as i32 } else { -1 });
                }
            }
            A_SOLO_T | A_SOLO_S => {
                let which = if id == A_SOLO_T { 1.0 } else { 2.0 };
                let cur = self.v(g::SPLIT_SOLO);
                self.set_param(g::SPLIT_SOLO, if cur == which { 0.0 } else { which });
            }
            A_SPLIT_QUICK => {
                let on = self.v(bp(b, bk::SPLIT_ON)) > 0.5;
                self.toggle_recorded(bp(b, bk::SPLIT_ON), "Toggle Split");
                if !on {
                    self.set_tab(Tab::Split);
                }
            }
            _ => {}
        }
    }

    // ---- band list ----

    fn list_body(&self) -> super::gfx::R {
        panels::inspector_body(self.layout().inspector)
    }

    fn list_card_at(&self, x: f32, y: f32) -> Option<usize> {
        let body = self.list_body();
        (0..panels::used_bands(self).len()).find(|&k| super::gfx::inside(panels::card_rect(body, k, self.list_scroll), x, y))
    }

    fn list_down(&mut self, x: f32, y: f32, clicks: u32) {
        let used = panels::used_bands(self);
        let body = self.list_body();
        let card = self.list_card_at(x, y);
        if clicks >= 2 {
            match card {
                None => self.add_band(),
                Some(k) => {
                    let i = used[k];
                    self.select_band(i);
                    if y - panels::card_rect(body, k, self.list_scroll).1 > 20.0 {
                        self.set_tab(Tab::Eq);
                    }
                }
            }
            return;
        }
        let Some(k) = card else { return };
        let i = used[k];
        let r = panels::card_rect(body, k, self.list_scroll);
        let power = (r.0 + r.2 - 18.0, r.1 + 3.0, 14.0, 14.0);
        if super::gfx::inside(power, x, y) {
            self.toggle_recorded(bp(i, bk::ACTIVE), "Toggle Band");
            return;
        }
        self.select_band(i);
        self.list_drag = Some((i, x, y, false));
    }

    fn list_up(&mut self, x: f32, y: f32) {
        let Some((src, _, _, dragging)) = self.list_drag.take() else { return };
        self.list_drop = None;
        if !dragging {
            return;
        }
        let used = panels::used_bands(self);
        let body = self.list_body();
        let dest = match self.list_card_at(x, y) {
            Some(k) => Some(used[k]),
            None if !used.is_empty() && x > { let r = panels::card_rect(body, used.len() - 1, self.list_scroll); r.0 + r.2 } => controller::find_free_band_slot(&self.values),
            None => None,
        };
        match dest {
            Some(d) if d != src => {
                let e = controller::swap_bands(&self.values, src, d);
                self.apply_batch("Move Band", e);
                self.select_band(d);
            }
            _ => self.select_band(src),
        }
    }

    // ---- pointer ----

    pub(super) fn on_mouse_down(&mut self, x: f32, y: f32, clicks: u32, right: bool) {
        self.hover = Some((x, y));
        if let Some(mut m) = self.menu.take() {
            if right {
                return;
            }
            match m.click(x, y) {
                None => self.menu = Some(m),
                Some(Some(id)) => self.menu_chosen(m.tag, id),
                Some(None) => {}
            }
            return;
        }
        if self.alert.is_some() {
            if let Some(widgets::Region { hit: Hit::Button(B_ALERT_OK), .. }) = self.region_at(x, y) {
                self.alert = None;
            }
            return;
        }
        let region = self.region_at(x, y);
        if self.engine_open || self.io_open {
            // A click outside the open popover (and off its own keys) closes it, and still acts.
            let l = self.layout();
            let on_popover = [l.engine_popover, l.io_popover].into_iter().flatten().any(|p| super::gfx::inside(p, x, y));
            if !on_popover && !matches!(region.as_ref().map(|r| &r.hit), Some(Hit::Button(B_POPOVER_BG | B_ENGINE | B_IO))) {
                self.engine_open = false;
                self.io_open = false;
            }
        }
        if self.settings_open && !matches!(region, Some(widgets::Region { hit: Hit::Button(_), .. })) {
            return;
        }
        if let Some(r) = region {
            if !r.enabled {
                return;
            }
            if right {
                match &r.hit {
                    Hit::Button(B_LIST_AREA) => {
                        if let Some(k) = self.list_card_at(x, y) {
                            let i = panels::used_bands(self)[k];
                            self.open_band_menu(i, x, y);
                        }
                    }
                    Hit::Knob { param, .. } => {
                        let s = self.gui_scale;
                        if !self.editing_other() {
                            self.own_host.context_menu(*param, x * s, y * s);
                        }
                    }
                    Hit::Button(id) => {
                        if let Some(b) = band_pill(*id) {
                            self.open_band_menu(b, x, y);
                        }
                    }
                    _ => {}
                }
                return;
            }
            self.pressed = Some(r.hit.clone());
            match r.hit {
                Hit::Knob { param, kind, .. } => {
                    let reset = settings::knob_reset_modifier();
                    if reset != 0 && mods_flags(self.modifiers) & reset == reset {
                        self.reset_knob(param);
                        self.pressed = None;
                        return;
                    }
                    if clicks >= 2 {
                        self.pressed = None;
                        if settings::knob_double_click_action() == 1 {
                            let text = widgets::format(kind, self.v(param));
                            // A rail's value pill is narrower than a typed value: widen the field, in the window.
                            let w = r.rect.2.max(72.0);
                            let fx = (r.rect.0 + (r.rect.2 - w) * 0.5).clamp(0.0, (self.width - w).max(0.0));
                            self.open_text((fx, r.rect.1, w, r.rect.3), text, PARAMS[param].name, TextFor::Knob { param, kind });
                        } else {
                            self.reset_knob(param);
                        }
                        return;
                    }
                    let prop = PARAMS[param].to_normalized(self.v(param));
                    let sens = 250.0 / self.knob_sensitivity(kind, false).max(0.01);
                    self.gesture(param, 0.0, 0);
                    self.knob_drag = Some(KnobDrag { param, kind, start_y: y, start_prop: prop, sensitivity: sens.round() });
                }
                Hit::Toggle { param } => self.set_param(param, if self.v(param) > 0.5 { 0.0 } else { 1.0 }),
                Hit::Action(id) => self.action(id),
                Hit::Cycle { param, grouped, tag } => self.open_choice_menu(param, grouped, tag, r.rect.0, r.rect.1 + r.rect.3),
                Hit::Button(id) => self.button(id, x, y, clicks),
            }
            return;
        }
        let l = self.layout();
        if let Some(k) = l.keys.filter(|k| super::gfx::inside(*k, x, y)) {
            let n = key_note_at(k, x, y);
            let b = self.graph.selected;
            self.begin_edit("Set Frequency");
            self.set_recorded(bp(b, bk::FREQ), note_frequency(n));
            self.end_edit();
            self.keys_drag = true;
            return;
        }
        if super::gfx::inside(l.plot, x, y) {
            let mods = self.modifiers;
            if clicks >= 2 && !right {
                self.with_graph(|gr, ctx, ev| gr.double_click(ctx, x, y, ev));
            } else {
                self.with_graph(|gr, ctx, ev| gr.mouse_down(ctx, x, y, mods, right, ev));
                self.graph_drag = !right;
            }
        }
    }

    pub(super) fn on_mouse_move(&mut self, x: f32, y: f32) {
        self.hover = Some((x, y));
        if let Some(m) = &mut self.menu {
            m.mouse_move(x, y);
            return;
        }
        if let Some(d) = &self.knob_drag {
            let (param, kind) = (d.param, d.kind);
            let prop = (d.start_prop + (d.start_y - y) / d.sensitivity).clamp(0.0, 1.0);
            let v = Self::clamp_gain_to_range(kind, PARAMS[param].from_normalized(prop));
            self.gesture(param, v, 1);
            return;
        }
        if let Some((sx, sy, ix, iy, moved)) = self.inspector_drag {
            if moved || (x - sx).hypot(y - sy) > 3.0 {
                self.inspector_drag = Some((sx, sy, ix, iy, true));
                self.inspector_moved = Some((ix + x - sx, iy + y - sy));
            }
            return;
        }
        if let Some(row) = self.settings_slider {
            self.setting_click(row, x);
            return;
        }
        if let Some((src, sx, sy, dragging)) = self.list_drag {
            if dragging || (x - sx).hypot(y - sy) > 6.0 {
                self.list_drag = Some((src, sx, sy, true));
                self.list_drop = self.list_card_at(x, y);
            }
            return;
        }
        if self.keys_drag {
            if let Some(k) = self.layout().keys {
                let n = key_note_at(k, x.clamp(k.0, k.0 + k.2), y.clamp(k.1, k.1 + k.3));
                let b = self.graph.selected;
                self.begin_edit("Set Frequency");
                self.set_recorded(bp(b, bk::FREQ), note_frequency(n));
                self.end_edit();
            }
            return;
        }
        let mods = self.modifiers;
        if self.graph_drag {
            self.with_graph(|gr, ctx, _| gr.mouse_drag(ctx, x, y, mods));
        } else if super::gfx::inside(self.layout().plot, x, y) && self.region_at(x, y).is_none() {
            // Popovers, the inspector and the graph's keys hide the graph's hover under them.
            self.graph.mouse_move(x, y);
        } else {
            self.graph.mouse_exit();
        }
    }

    pub(super) fn on_mouse_up(&mut self, x: f32, y: f32) {
        self.pressed = None;
        if let Some(d) = self.knob_drag.take() {
            self.gesture(d.param, 0.0, 2);
        }
        if let Some((_, _, _, _, moved)) = self.inspector_drag.take() {
            if !moved {
                self.inspector_open = !self.inspector_open;
            }
        }
        self.settings_slider = None;
        self.keys_drag = false;
        if self.list_drag.is_some() {
            self.list_up(x, y);
        }
        if self.graph_drag {
            self.graph_drag = false;
            self.with_graph(|gr, ctx, ev| gr.mouse_up(ctx, ev));
        }
    }

    pub(super) fn on_wheel(&mut self, x: f32, y: f32, dy: f32) {
        if self.menu.is_some() || self.alert.is_some() {
            return;
        }
        if self.settings_open {
            let max = (self.settings_content_h - self.settings_list.3).max(0.0);
            self.settings_scroll = (self.settings_scroll - dy * 28.0).clamp(0.0, max);
            return;
        }
        if let Some(r) = self.region_at(x, y) {
            match r.hit {
                Hit::Knob { param, kind, .. } if r.enabled => {
                    let mut dir = if settings::reverse_wheel() { -1.0 } else { 1.0 };
                    if graph::invert_held(settings::wheel_invert_modifier(), self.modifiers) {
                        dir = -dir;
                    }
                    let speed = self.knob_sensitivity(kind, true);
                    let prop = (PARAMS[param].to_normalized(self.v(param)) + dir * dy * 0.25 * speed).clamp(0.0, 1.0);
                    let v = Self::clamp_gain_to_range(kind, PARAMS[param].from_normalized(prop));
                    self.set_param(param, v);
                }
                Hit::Button(B_LIST_AREA) => {
                    let n = panels::used_bands(self).len() as f32;
                    let span = n * (panels::CARD_W + panels::CARD_GAP) + 16.0;
                    let max = (span - self.list_body().2).max(0.0);
                    self.list_scroll = (self.list_scroll - dy * 40.0).clamp(0.0, max);
                }
                Hit::Button(id) if id == B_BAND_STRIP_AREA || band_pill(id).is_some() => {
                    self.band_strip_scroll = (self.band_strip_scroll - dy * 40.0).clamp(0.0, self.band_strip_max());
                }
                Hit::Button(B_SOURCE) => {
                    // One view per wheel notch; a trackpad's small steps add up to one.
                    self.source_wheel += dy;
                    if self.source_wheel.abs() >= 1.0 {
                        let step = if self.source_wheel > 0.0 { -1 } else { 1 };
                        self.source_wheel = 0.0;
                        if let Some(sh) = self.sh() {
                            sh.set_spectrum_source((sh.spectrum_source.load(Ordering::Relaxed) + step).rem_euclid(6));
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        if super::gfx::inside(self.layout().plot, x, y) {
            let mods = self.modifiers;
            self.with_graph(|gr, ctx, _| gr.wheel(ctx, x, y, dy, mods));
        }
    }

    pub(super) fn on_key(&mut self, key: Key) -> bool {
        if let Some(m) = self.menu.take() {
            if key != Key::Escape {
                self.menu = Some(m);
            }
            return true;
        }
        if key == Key::Escape {
            if self.alert.take().is_some() || std::mem::take(&mut self.settings_open) {
                return true;
            }
            let open = self.engine_open || self.io_open;
            self.engine_open = false;
            self.io_open = false;
            return open;
        }
        let mods = self.modifiers;
        let ch = match key {
            Key::Char(c) => Some(c),
            _ => None,
        };
        let delete = matches!(key, Key::Delete | Key::Backspace);
        if self.with_graph(|gr, ctx, ev| gr.key(ctx, ch, delete, mods, ev)) {
            return true;
        }
        if mods.command || mods.ctrl {
            return false;
        }
        match key {
            Key::Space | Key::Char('c') => self.inspector_open = !self.inspector_open,
            Key::Char('m') => {
                // Move: the inspector goes back to its place under the graph, or to the top.
                self.inspector_moved = if self.inspector_moved.is_some() { None } else { Some((self.layout().graph_bounds.0 + 12.0, 80.0)) };
            }
            Key::Char('r') => self.inspector_moved = None,
            Key::Char(c @ '1'..='6') => self.set_tab(panels::TABS[(c as u8 - b'1') as usize]),
            Key::Char('e') => self.toggle_popover(true),
            Key::Char('i') => self.toggle_popover(false),
            Key::Char('k') => self.keys_visible = !self.keys_visible,
            Key::Left => self.step_band(-1),
            Key::Right => self.step_band(1),
            _ => return false,
        }
        true
    }

    // ---- text fields and files ----

    pub(super) fn on_text(&mut self, purpose: Option<TextFor>, text: &str) {
        match purpose {
            Some(TextFor::Knob { param, kind }) => {
                if let Some(v) = widgets::parse(kind, text) {
                    let v = Self::clamp_gain_to_range(kind, v);
                    self.set_param(param, v);
                }
            }
            Some(TextFor::NodeValue) => self.with_graph(|gr, ctx, _| gr.commit_value_entry(ctx, text)),
            Some(TextFor::Rename(id)) => {
                let name = text.trim().to_string();
                if let Some(sh) = registry::shared_for(id) {
                    sh.controller().user_name = name.clone();
                }
                registry::set_user_name(id, &name);
                self.refresh_badge();
            }
            Some(TextFor::PresetName) => {
                let name: String = text.trim().chars().filter(|c| !matches!(c, '/' | '\\' | ':')).collect();
                if name.is_empty() {
                    return;
                }
                let dir = settings::user_preset_dir();
                let _ = std::fs::create_dir_all(&dir);
                let path = dir.join(format!("{name}.opeq"));
                if std::fs::write(&path, state::preset_file(&self.values)).is_err() {
                    self.alert = Some(("Save Preset".into(), format!("Could not write {}.", path.display())));
                }
            }
            Some(TextFor::ThemeName) => {
                let name: String = text.trim().chars().filter(|c| !matches!(c, '/' | '\\' | ':')).collect();
                if name.is_empty() {
                    return;
                }
                let dir = settings::preset_root().join("Themes");
                let _ = std::fs::create_dir_all(&dir);
                let path = dir.join(format!("{name}.opeq_theme"));
                if theme::save_file(&path) {
                    settings::set_str("customThemeFile", &path.to_string_lossy());
                } else {
                    self.alert = Some(("Save Theme".into(), format!("Could not write {}.", path.display())));
                }
            }
            None => {}
        }
    }

    pub(super) fn on_file(&mut self, tag: u32, p: &std::path::Path) {
        match tag {
            F_LOAD_PRESET => self.load_preset_file(p),
            F_IMPORT_JSON => self.import_json(p),
            F_THEME_LOAD => {
                if theme::load_file(p) {
                    settings::set_str("customThemeFile", &p.to_string_lossy());
                } else {
                    self.alert = Some(("Load Theme".into(), format!("{} is not an OpenEQ theme.", p.display())));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{gfx::R, view::BAR_H};
    use super::*;
    use crate::params::{hp, NUM_HARMONICS};
    use openplugin::core::editor::EditorHost;
    use openplugin::core::Editor;
    use openplugin::dri::goodlookindri::scene::Scene;
    use openplugin::prelude::Plugin;

    /// An unbound editor `w` points wide, painted once so its regions exist.
    fn editor(w: f32) -> OpenEqEditor {
        let mut ed = OpenEqEditor::new(EditorHost::detached());
        ed.gui_scale = 1.0;
        (ed.width, ed.height) = (w, 860.0);
        ed.paint(&mut Scene::new());
        ed
    }

    fn button_rect(ed: &OpenEqEditor, id: i32) -> R {
        ed.regions.iter().find(|r| r.hit == Hit::Button(id)).map(|r| r.rect).expect("painted")
    }

    #[test]
    fn top_bar_fits_in_one_row_with_room_to_spare() {
        for w in [1100.0, 1300.0, 1500.0, 1900.0] {
            let ed = editor(w);
            let mut bar: Vec<R> = ed.regions.iter().map(|r| r.rect).filter(|r| r.1 < BAR_H).collect();
            bar.sort_by(|a, b| a.0.total_cmp(&b.0));
            for k in bar.windows(2) {
                assert!(k[0].0 + k[0].2 <= k[1].0 + 0.01, "{w}: {:?} overlaps {:?}", k[0], k[1]);
            }
            assert!(bar.iter().all(|r| r.0 >= 0.0 && r.0 + r.2 <= w && r.1 + r.3 <= BAR_H), "{w}: outside the bar");
            let (inst, undo) = (button_rect(&ed, B_INST), button_rect(&ed, B_UNDO));
            let (engine, mon) = (button_rect(&ed, B_ENGINE), button_rect(&ed, B_MONITOR));
            assert!(undo.0 - (inst.0 + inst.2) >= 16.0, "{w}: no room left of Undo");
            assert!(mon.0 - (engine.0 + engine.2) >= 16.0, "{w}: no room right of Engine");
        }
    }

    #[test]
    fn popover_keys_swap_and_escape_closes() {
        let mut ed = editor(1100.0);
        assert!(ed.on_key(Key::Char('e')) && ed.is_engine_open());
        ed.on_key(Key::Char('i'));
        assert!(ed.is_io_open() && !ed.is_engine_open());
        assert!(ed.on_key(Key::Escape) && !ed.is_io_open() && !ed.is_engine_open());
        assert!(!ed.on_key(Key::Escape), "nothing left to close");
    }

    #[test]
    fn popover_keeps_its_clicks_and_an_outside_click_closes_it() {
        let mut ed = editor(1100.0);
        ed.button(B_ENGINE, 0.0, 0.0, 1);
        ed.paint(&mut Scene::new());
        let pop = ed.layout().engine_popover.expect("open");
        // The margin under the cards: the popover's background.
        let (x, y) = (pop.0 + 4.0, pop.1 + pop.3 - 3.0);
        ed.on_mouse_down(x, y, 1, false);
        ed.on_mouse_up(x, y);
        assert!(ed.is_engine_open() && !ed.graph_drag);
        let (x, y) = ed.button_center(B_INPUT_CLEAR).expect("input rail");
        ed.on_mouse_down(x, y, 1, false);
        ed.on_mouse_up(x, y);
        assert!(!ed.is_engine_open());
    }

    #[test]
    fn band_buttons_add_then_remove_the_selected_band() {
        assert_eq!(band_pill(B_BAND_PILL0 + 3), Some(3));
        assert_eq!(band_pill(B_BAND_PILL0 + NUM_BANDS as i32), None);
        let mut ed = editor(1100.0);
        let before = panels::used_bands(&ed).len();
        ed.button(B_BAND_ADD, 0.0, 0.0, 1);
        let added = ed.selected_band();
        assert!(controller::is_band_used(&ed.values, added));
        assert_eq!(panels::used_bands(&ed).len(), before + 1);
        ed.button(B_BAND_DEL, 0.0, 0.0, 1);
        assert!(!controller::is_band_used(&ed.values, added));
        assert_eq!(panels::used_bands(&ed).len(), before);
        assert!(before == 0 || controller::is_band_used(&ed.values, ed.selected_band()));
    }

    #[test]
    fn keys_pick_tabs_and_show_the_keyboard() {
        let mut ed = editor(1100.0);
        ed.on_key(Key::Char('5'));
        assert_eq!(ed.current_tab(), Tab::List);
        ed.on_key(Key::Char('6'));
        assert_eq!(ed.current_tab(), Tab::Harm);
        ed.on_key(Key::Char('2'));
        assert_eq!(ed.current_tab(), Tab::Dyn);
        assert!(ed.layout().keys.is_none());
        ed.on_key(Key::Char('k'));
        assert!(ed.is_keys_visible() && ed.layout().keys.is_some());
    }

    /// Every harmonic amount, of each band and of the main output, has its own knob: a drag, the wheel
    /// and a double-click move that amount alone, in whole percent.
    #[test]
    fn every_harmonic_amount_has_a_working_knob() {
        let mut ed = editor(1100.0);
        for b in 0..=NUM_BANDS {
            // Past the last band sits the main output, in the I/O popover.
            if b < NUM_BANDS {
                ed.values[bp(b, bk::ACTIVE)] = 1.0;
                ed.select_band(b);
                ed.set_tab(Tab::Harm);
            } else {
                ed.toggle_popover(false);
            }
            ed.paint(&mut Scene::new());
            for k in 0..NUM_HARMONICS {
                let param = hp(b, k);
                let name = PARAMS[param].name;
                let r = ed.regions.iter().find(|r| r.enabled && matches!(r.hit, Hit::Knob { param: p, .. } if p == param)).unwrap_or_else(|| panic!("no knob for {name}")).rect;
                let (x, y) = (r.0 + r.2 * 0.5, r.1 + r.3 * 0.5);
                let was = ed.values.clone();
                ed.on_mouse_down(x, y, 1, false);
                ed.on_mouse_move(x, y - 90.7);
                ed.on_mouse_up(x, y - 90.7);
                let dragged = ed.v(param);
                assert!(dragged > 0.0 && dragged.fract() == 0.0, "{name}: a drag gave {dragged}");
                ed.on_wheel(x, y, 0.1);
                let wheeled = ed.v(param);
                assert!(wheeled > dragged && wheeled.fract() == 0.0, "{name}: the wheel gave {wheeled} from {dragged}");
                let moved: Vec<usize> = (0..was.len()).filter(|&i| ed.values[i] != was[i]).collect();
                assert_eq!(moved, [param], "{name}");
                ed.on_mouse_down(x, y, 2, false);
                ed.on_mouse_up(x, y);
                assert_eq!(ed.values, was, "{name}: a double-click resets");
            }
        }
    }

    /// The tab, the graph and the band's card each show one more amber mark while the band has harmonics.
    #[test]
    fn harmonics_are_marked_on_the_tab_the_graph_and_the_list() {
        use super::super::panels::HARM;
        use openplugin::dri::goodlookindri::scene::Cmd;
        let mut plugin = crate::OpenEQ::default();
        let mut marks = |amount: f32| {
            plugin.set_param_index(hp(0, 3), amount);
            let mut ed = editor(1100.0);
            ed.bind(plugin.editor_state());
            ed.set_tab(Tab::List);
            for _ in 0..5 {
                ed.tick(1.0 / 30.0);
            }
            let mut s = Scene::new();
            ed.paint(&mut s);
            let dots = s.cmds.iter().filter(|c| matches!(c, Cmd::FillEllipse { top, .. } if *top == HARM)).count();
            let tags = s.cmds.iter().filter(|c| matches!(c, Cmd::Text { text, size, .. } if text == "H" && *size == 8.5)).count();
            (dots, tags)
        };
        assert_eq!(marks(0.0), (0, 0));
        assert_eq!(marks(1.0), (2, 1));
    }

    #[test]
    fn source_key_wheel_steps_one_view_per_notch() {
        let plugin = crate::OpenEQ::default();
        let mut ed = editor(1100.0);
        ed.bind(plugin.editor_state());
        ed.paint(&mut Scene::new());
        let (x, y) = ed.button_center(B_SOURCE).expect("graph keys");
        let source = |ed: &OpenEqEditor| ed.sh().expect("bound").spectrum_source.load(Ordering::Relaxed);
        let start = source(&ed);
        ed.on_wheel(x, y, -0.6);
        assert_eq!(source(&ed), start, "a trackpad's small step waits for more");
        ed.on_wheel(x, y, -0.6);
        assert_eq!(source(&ed), (start + 1) % 6);
        ed.on_wheel(x, y, 1.0);
        ed.on_wheel(x, y, 1.0);
        assert_eq!(source(&ed), (start + 5) % 6, "wraps past the first view");
    }
}
