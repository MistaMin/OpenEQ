//! The OpenEQ editor (port of Source/PluginEditor.{h,cpp} and the components it holds). One window
//! belongs to one instance and can edit another OpenEQ instance of the same process (the INST menu).
//! Edits reach the edited instance through its host when its own editor is open, otherwise through
//! its mailbox; see `Route`.

mod actions;
mod fmt;
mod gfx;
mod graph;
mod menu;
mod panels;
mod spectrum;
pub mod theme;
mod view;
mod widgets;

use crate::controller::{self, Edit};
use crate::params::{NUM_BANDS, PARAMS, PARAM_COUNT};
use crate::registry;
use crate::settings;
use crate::shared::Shared;
use gfx::R;
use openplugin::core::editor::{DamageRect, FileDialog, Key, Modifiers, SizeRange, TextEdit, Tooltip};
use openplugin::core::{Editor, EditorHost, EditorState, Frame};
use openplugin::dri::SceneCanvas;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use widgets::{Hit, Kind};

pub const BASE_W: f32 = 1500.0;
pub const BASE_H: f32 = 860.0;

thread_local! {
    /// The editor host of every OpenEQ instance whose editor is open on this (the main) thread.
    static HOSTS: RefCell<HashMap<i32, EditorHost>> = RefCell::new(HashMap::new());
    /// Mirror links between instances: own id -> (target id, last values both agreed on).
    static LINKS: RefCell<HashMap<i32, (i32, Vec<f32>)>> = RefCell::new(HashMap::new());
}

/// Sends one write to an instance: through its host when its editor is open, else to its mailbox
/// (the audio thread applies it), and into its shared values so every window sees it at once.
fn send_to(id: i32, sh: &Shared, index: usize, value: f32, gesture: u8) {
    let v = controller::snap(index, value);
    let via_host = HOSTS.with(|h| {
        h.borrow().get(&id).map(|host| match gesture {
            0 => host.begin(index),
            1 => host.perform(index, v),
            2 => host.end(index),
            _ => host.set(index, v),
        })
    });
    if gesture == 1 || gesture == 3 {
        sh.values[index].store(v);
        if via_host.is_none() {
            sh.mailbox.post(index, v);
            sh.remote_generation.fetch_add(1, Ordering::Release);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Eq,
    Dyn,
    Split,
    Spec,
    List,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DynView {
    Main,
    Detector,
}

/// A knob being dragged.
struct KnobDrag {
    param: usize,
    kind: Kind,
    start_y: f32,
    start_prop: f32,
    sensitivity: f32,
}

/// What a typed text field is for.
#[derive(Clone, Debug)]
enum TextFor {
    Knob { param: usize, kind: Kind },
    NodeValue,
    Rename(i32),
    PresetName,
    ThemeName,
}

pub struct OpenEqEditor {
    own_host: EditorHost,
    own: Option<Arc<Shared>>,
    own_id: i32,
    ctl: Option<Arc<Shared>>,
    ctl_id: i32,
    /// The edited instance's parameter values, as this window last saw them.
    values: Vec<f32>,
    graph: graph::Graph,
    analyzer: spectrum::Analyzer,
    canvas: SceneCanvas,
    width: f32,
    height: f32,
    gui_scale: f32,
    full: bool,
    restore: (u32, u32),
    modifiers: Modifiers,
    hover: Option<(f32, f32)>,
    pressed: Option<Hit>,
    regions: Vec<widgets::Region>,
    knob_drag: Option<KnobDrag>,
    graph_drag: bool,
    keys_drag: bool,
    menu: Option<menu::Open>,
    tab: Tab,
    dyn_view: DynView,
    inspector_open: bool,
    inspector_moved: Option<(f32, f32)>,
    inspector_drag: Option<(f32, f32, f32, f32, bool)>,
    pub(super) engine_open: bool,
    pub(super) io_open: bool,
    pub(super) band_strip_scroll: f32,
    /// Wheel travel over the analyzer view key not yet turned into a step.
    source_wheel: f32,
    keys_visible: bool,
    settings_open: bool,
    settings_scroll: f32,
    listen: bool,
    list_scroll: f32,
    list_drag: Option<(usize, f32, f32, bool)>,
    list_drop: Option<usize>,
    in_meter: widgets::Meter,
    out_meter: widgets::Meter,
    split_meter: [f32; 3],
    alert: Option<(String, String)>,
    text_request: Option<TextEdit>,
    text_for: Option<TextFor>,
    file_request: Option<FileDialog>,
    pending_events: Vec<graph::Event>,
    damage_all: bool,
    tick_count: u64,
    last_values_gen: u64,
    last_remote_gen: u64,
    last_registry_gen: u32,
    badge: (String, Option<u32>),
    mctx: actions::MenuCtx,
    settings_slider: Option<usize>,
    settings_list: R,
    settings_content_h: f32,
}

impl OpenEqEditor {
    pub fn new(host: EditorHost) -> Self {
        theme::apply_from_settings();
        let gs = settings::gui_scale_percent() as f32 / 100.0;
        Self {
            own_host: host,
            own: None,
            own_id: 0,
            ctl: None,
            ctl_id: 0,
            values: controller::default_values(),
            graph: graph::Graph::default(),
            analyzer: spectrum::Analyzer::default(),
            canvas: SceneCanvas::new(BASE_W, BASE_H),
            width: BASE_W,
            height: BASE_H,
            gui_scale: gs,
            full: false,
            restore: ((BASE_W * gs) as u32, (BASE_H * gs) as u32),
            modifiers: Modifiers::NONE,
            hover: None,
            pressed: None,
            regions: Vec::new(),
            knob_drag: None,
            graph_drag: false,
            keys_drag: false,
            menu: None,
            tab: Tab::Eq,
            dyn_view: DynView::Main,
            inspector_open: true,
            inspector_moved: None,
            inspector_drag: None,
            engine_open: false,
            io_open: false,
            band_strip_scroll: 0.0,
            source_wheel: 0.0,
            keys_visible: false,
            settings_open: false,
            settings_scroll: 0.0,
            listen: false,
            list_scroll: 0.0,
            list_drag: None,
            list_drop: None,
            in_meter: widgets::Meter::default(),
            out_meter: widgets::Meter::default(),
            split_meter: [0.0, 0.0, 0.5],
            alert: None,
            text_request: None,
            text_for: None,
            file_request: None,
            pending_events: Vec::new(),
            damage_all: true,
            tick_count: 0,
            last_values_gen: 0,
            last_remote_gen: 0,
            last_registry_gen: u32::MAX,
            badge: (String::new(), None),
            mctx: actions::MenuCtx::default(),
            settings_slider: None,
            settings_list: (0.0, 0.0, 0.0, 0.0),
            settings_content_h: 0.0,
        }
    }

    fn sh(&self) -> Option<&Arc<Shared>> {
        self.ctl.as_ref()
    }

    pub fn current_tab(&self) -> Tab {
        self.tab
    }

    pub fn current_dyn_view(&self) -> DynView {
        self.dyn_view
    }

    pub fn is_inspector_open(&self) -> bool {
        self.inspector_open
    }

    pub fn is_engine_open(&self) -> bool {
        self.engine_open
    }

    pub fn is_io_open(&self) -> bool {
        self.io_open
    }

    pub fn is_keys_visible(&self) -> bool {
        self.keys_visible
    }

    pub fn is_settings_open(&self) -> bool {
        self.settings_open
    }

    pub fn selected_band(&self) -> usize {
        self.graph.selected
    }

    pub fn button_center(&self, id: i32) -> Option<(f32, f32)> {
        let s = self.gui_scale;
        self.regions
            .iter()
            .rev()
            .find(|r| r.hit == Hit::Button(id))
            .map(|r| ((r.rect.0 + r.rect.2 * 0.5) * s, (r.rect.1 + r.rect.3 * 0.5) * s))
    }

    pub fn regions_bounds(&self) -> Vec<(f32, f32, f32, f32)> {
        self.regions.iter().map(|r| r.rect).collect()
    }

    pub fn graph_bounds(&self) -> (f32, f32, f32, f32) {
        self.layout().graph_bounds
    }

    pub fn plot_bounds(&self) -> (f32, f32, f32, f32) {
        self.layout().plot
    }

    pub fn inspector_bounds(&self) -> (f32, f32, f32, f32) {
        self.layout().inspector
    }

    #[allow(clippy::type_complexity)]
    pub fn layout_rects(&self) -> (R, R, R, R) {
        let l = self.layout();
        (l.graph_bounds, l.plot, l.inspector, (0.0, 0.0, self.width, self.height))
    }

    fn editing_other(&self) -> bool {
        self.ctl_id != self.own_id
    }

    fn v(&self, i: usize) -> f32 {
        self.values.get(i).copied().unwrap_or(0.0)
    }

    // ---- writes ----

    fn gesture(&mut self, index: usize, value: f32, kind: u8) {
        if index >= PARAM_COUNT {
            return;
        }
        if kind == 1 || kind == 3 {
            self.values[index] = controller::snap(index, value);
        }
        if let Some(sh) = self.ctl.clone() {
            send_to(self.ctl_id, &sh, index, value, kind);
        } else {
            match kind {
                0 => self.own_host.begin(index),
                1 => self.own_host.perform(index, value),
                2 => self.own_host.end(index),
                _ => self.own_host.set(index, value),
            }
        }
        self.damage_all = true;
    }

    /// A complete one-step write (begin, value, end), as a JUCE attachment wrote a click.
    fn set_param(&mut self, index: usize, value: f32) {
        self.gesture(index, value, 3);
    }

    /// Writes recorded for undo: the JUCE processor's setRawFromUI inside a gesture.
    fn begin_edit(&mut self, name: &str) {
        if let Some(sh) = self.ctl.clone() {
            sh.controller().begin_edit(name);
        }
    }

    fn set_recorded(&mut self, index: usize, value: f32) {
        let from = self.v(index);
        let to = controller::snap(index, value);
        if let Some(sh) = self.ctl.clone() {
            sh.controller().record(index, from, to);
        }
        self.set_param(index, to);
    }

    fn end_edit(&mut self) {
        if let Some(sh) = self.ctl.clone() {
            sh.controller().end_edit();
        }
    }

    fn apply_batch(&mut self, name: &str, edits: Vec<Edit>) {
        if edits.is_empty() {
            return;
        }
        self.begin_edit(name);
        for e in edits {
            self.set_recorded(e.index, e.value);
        }
        self.end_edit();
    }

    /// Writes that are not recorded (undo itself, A/B, presets loaded by replacing the state).
    fn apply_plain(&mut self, edits: Vec<Edit>) {
        for e in edits {
            self.set_param(e.index, e.value);
        }
    }

    fn undo(&mut self) {
        let edits = self.ctl.clone().and_then(|sh| sh.controller().undo());
        if let Some(e) = edits {
            self.apply_plain(e);
        }
    }

    fn redo(&mut self) {
        let edits = self.ctl.clone().and_then(|sh| sh.controller().redo());
        if let Some(e) = edits {
            self.apply_plain(e);
        }
    }

    // ---- instance switching ----

    fn bind_to(&mut self, id: i32) {
        let target = if id == self.own_id { self.own.clone() } else { registry::shared_for(id) };
        let Some(sh) = target else { return };
        if let Some(old) = &self.ctl {
            if old.open_views.fetch_sub(1, Ordering::AcqRel) == 1 {
                old.set_monitor_mode(0);
                old.set_audition(false, -1);
                old.set_detector_audition(false, -1);
            }
        }
        sh.open_views.fetch_add(1, Ordering::AcqRel);
        self.values = sh.all_values();
        self.ctl_id = sh.instance_id;
        self.ctl = Some(sh);
        self.last_values_gen = 0;
        self.analyzer = spectrum::Analyzer::default();
        self.graph.refresh(&self.values);
        self.damage_all = true;
    }

    fn select_band(&mut self, b: usize) {
        self.graph.selected = b.min(NUM_BANDS - 1);
        if self.listen {
            if let Some(sh) = &self.ctl {
                sh.set_detector_audition(true, self.graph.selected as i32);
            }
        }
        self.damage_all = true;
    }

    fn set_tab(&mut self, t: Tab) {
        self.tab = t;
        self.inspector_open = true;
        self.damage_all = true;
    }

    fn logical(&self, x: f32, y: f32) -> (f32, f32) {
        (x / self.gui_scale, y / self.gui_scale)
    }

    fn region_at(&self, x: f32, y: f32) -> Option<widgets::Region> {
        self.regions.iter().rev().find(|r| gfx::inside(r.rect, x, y)).cloned()
    }

    fn knob_sensitivity(&self, kind: Kind, wheel: bool) -> f32 {
        let mut speed = if wheel { settings::knob_wheel_speed() } else { settings::knob_drag_speed() } / 100.0;
        let ctl = widgets::speed_control(kind);
        if ctl >= 0 {
            speed *= settings::knob_speed_factor(ctl, wheel);
        }
        if kind == Kind::Gain && settings::gain_knob_speed_follows_display_range() {
            speed *= graph::range_db().clamp(6.0, 30.0) / 30.0;
        }
        if graph::invert_held(settings::fine_tune_modifier(), self.modifiers) {
            speed *= 0.1;
        }
        speed
    }

    fn clamp_gain_to_range(kind: Kind, v: f32) -> f32 {
        if kind != Kind::Gain || !settings::gain_knob_follows_display_range() {
            return v;
        }
        let l = graph::range_db();
        v.clamp(-l, l)
    }

    fn reset_knob(&mut self, param: usize) {
        self.set_param(param, PARAMS[param].default);
    }

    fn open_text(&mut self, rect: R, text: String, label: &str, purpose: TextFor) {
        let s = self.gui_scale;
        self.text_request = Some(TextEdit {
            rect: DamageRect::new(rect.0 * s, rect.1 * s, rect.2 * s, rect.3 * s),
            text,
            label: label.to_string(),
        });
        self.text_for = Some(purpose);
    }

    fn handle_events(&mut self) {
        let events = std::mem::take(&mut self.pending_events);
        for e in events {
            match e {
                graph::Event::Selected(b) => self.select_band(b),
                graph::Event::BandMenu(b, x, y) => self.open_band_menu(b, x, y),
                graph::Event::GrabToggle => {
                    let armed = !self.graph.grab_armed;
                    self.set_grab(armed);
                }
                graph::Event::TextEntry { rect, text, .. } => self.open_text(rect, text, "Frequency and gain", TextFor::NodeValue),
                graph::Event::PeakFor(hz) => {
                    let sr = self.sh().map(|s| s.base_sample_rate.load()).unwrap_or(44100.0);
                    let peak = self.analyzer.peak_near(hz, sr);
                    self.graph.set_peak(peak);
                }
            }
        }
    }

    fn set_grab(&mut self, armed: bool) {
        self.graph.set_grab_armed(armed);
        self.analyzer.frozen = armed;
    }

    /// The two-way parameter mirror between this window's own instance and the one it is linked to.
    fn pump_links(&mut self) {
        let Some(own) = self.own.clone() else { return };
        LINKS.with(|l| {
            let mut links = l.borrow_mut();
            let Some((target, last)) = links.get_mut(&self.own_id) else { return };
            let Some(other) = registry::shared_for(*target) else {
                links.remove(&self.own_id);
                return;
            };
            let a = own.all_values();
            let b = other.all_values();
            for i in 0..PARAM_COUNT {
                if a[i].to_bits() != last[i].to_bits() {
                    send_to(other.instance_id, &other, i, a[i], 3);
                    last[i] = a[i];
                } else if b[i].to_bits() != last[i].to_bits() {
                    send_to(own.instance_id, &own, i, b[i], 3);
                    last[i] = b[i];
                }
            }
        });
    }
}

impl Drop for OpenEqEditor {
    fn drop(&mut self) {
        HOSTS.with(|h| {
            h.borrow_mut().remove(&self.own_id);
        });
        if let Some(sh) = &self.ctl {
            if sh.open_views.fetch_sub(1, Ordering::AcqRel) == 1 {
                sh.set_monitor_mode(0);
                sh.set_audition(false, -1);
                sh.set_detector_audition(false, -1);
            }
        }
    }
}

impl Editor for OpenEqEditor {
    fn size(&self) -> (u32, u32) {
        ((self.width * self.gui_scale).round() as u32, (self.height * self.gui_scale).round() as u32)
    }

    fn size_range(&self) -> SizeRange {
        let s = self.gui_scale;
        SizeRange::between(((1100.0 * s) as u32, (640.0 * s) as u32), ((1900.0 * s) as u32, (1200.0 * s) as u32))
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.width = (width as f32 / self.gui_scale).max(400.0);
        self.height = (height as f32 / self.gui_scale).max(300.0);
        self.canvas.resize(self.width, self.height);
        self.damage_all = true;
    }

    fn bind(&mut self, state: Option<EditorState>) {
        let Some(sh) = state.and_then(|s| s.downcast::<Shared>().ok()) else { return };
        self.own_id = sh.instance_id;
        HOSTS.with(|h| {
            h.borrow_mut().insert(self.own_id, self.own_host.clone());
        });
        // Values another window wrote through the mailbox while no editor was open reach the host now.
        let host_values = sh.all_values();
        self.own = Some(sh);
        self.bind_to(self.own_id);
        for (i, v) in host_values.iter().enumerate() {
            if self.values[i].to_bits() != v.to_bits() {
                self.own_host.set(i, *v);
            }
        }
    }

    fn param_changed(&mut self, index: usize, plain: f32) {
        if self.editing_other() || index >= PARAM_COUNT {
            return;
        }
        if self.values[index].to_bits() != plain.to_bits() {
            self.values[index] = plain;
            self.damage_all = true;
        }
    }

    fn tick(&mut self, _dt: f32) {
        self.tick_count += 1;
        let Some(sh) = self.ctl.clone() else { return };
        if self.editing_other() {
            let now = sh.all_values();
            if now != self.values {
                self.values = now;
            }
        } else {
            // A state load (session, preset, A/B) shows up as a new generation of the shared values.
            let vg = sh.values_generation.load(Ordering::Acquire);
            if vg != self.last_values_gen {
                self.last_values_gen = vg;
                self.values = sh.all_values();
            }
            // Another window edited this instance through its mailbox: tell the host.
            let rg = sh.remote_generation.load(Ordering::Acquire);
            if rg != self.last_remote_gen {
                self.last_remote_gen = rg;
                let now = sh.all_values();
                for (i, v) in now.iter().enumerate() {
                    if self.values[i].to_bits() != v.to_bits() {
                        self.own_host.set(i, *v);
                        self.values[i] = *v;
                    }
                }
            }
        }
        self.pump_links();
        self.graph.refresh(&self.values);
        self.graph.step_motion();
        let source = sh.spectrum_source.load(Ordering::Relaxed);
        self.analyzer.monitor_mode = sh.monitor_mode.load(Ordering::Relaxed);
        let rate = settings::analyzer_refresh_hz();
        let every = (60 / rate.max(15)).max(1) as u64;
        if self.tick_count.is_multiple_of(every) || self.tick_count.is_multiple_of(2) {
            self.analyzer.tick(&sh, source, sh.base_sample_rate.load(), sh.display_tilt.load(), settings::spectrum_centre_hz());
        }
        self.in_meter.update([sh.input_peak[0].load(), sh.input_peak[1].load()], [sh.input_rms[0].load(), sh.input_rms[1].load()]);
        self.out_meter.update([sh.meter_peak[0].load(), sh.meter_peak[1].load()], [sh.meter_rms[0].load(), sh.meter_rms[1].load()]);
        let (t, s, r) = (sh.split_transient_meter.load(), sh.split_tonal_meter.load(), sh.split_ratio_meter.load());
        self.split_meter[0] += (t - self.split_meter[0]) * 0.35;
        self.split_meter[1] += (s - self.split_meter[1]) * 0.35;
        self.split_meter[2] += (r - self.split_meter[2]) * 0.25;
        let other = sh.controller().other_slot_split();
        sh.other_slot_split.store(other, Ordering::Relaxed);
        if registry::generation() != self.last_registry_gen {
            self.last_registry_gen = registry::generation();
            self.refresh_badge();
        }
        if sh.last_audio_ms.load(Ordering::Relaxed) == 0 || self.tick_count.is_multiple_of(15) {
            // No audio yet (or an idle host): the graph comes from the parameters.
            self.idle_graph();
        }
        self.damage_all = true;
    }

    fn damage(&mut self) -> Option<Vec<DamageRect>> {
        if self.damage_all {
            let s = self.gui_scale;
            Some(vec![DamageRect::new(0.0, 0.0, self.width * s, self.height * s)])
        } else {
            None
        }
    }

    fn render(&mut self, scale: f32) -> Frame<'_> {
        self.damage_all = false;
        let mut scene = openplugin::dri::goodlookindri::scene::Scene::new();
        self.paint(&mut scene);
        self.canvas.frame(scale * self.gui_scale, |dl| dl.append(scene))
    }

    fn modifiers_changed(&mut self, modifiers: Modifiers) {
        self.modifiers = modifiers;
    }

    fn wants_keys(&self) -> bool {
        true
    }

    fn key_down(&mut self, key: Key, modifiers: Modifiers) -> bool {
        self.modifiers = modifiers;
        let handled = self.on_key(key);
        self.handle_events();
        handled
    }

    fn mouse_down(&mut self, x: f32, y: f32, clicks: u32) {
        let (x, y) = self.logical(x, y);
        self.on_mouse_down(x, y, clicks, false);
        self.handle_events();
        self.damage_all = true;
    }

    fn right_mouse_down(&mut self, x: f32, y: f32) -> bool {
        let (x, y) = self.logical(x, y);
        self.on_mouse_down(x, y, 1, true);
        self.handle_events();
        self.damage_all = true;
        true
    }

    fn mouse_move(&mut self, x: f32, y: f32) {
        let (x, y) = self.logical(x, y);
        self.on_mouse_move(x, y);
        self.handle_events();
        self.damage_all = true;
    }

    fn mouse_up(&mut self, x: f32, y: f32) {
        let (x, y) = self.logical(x, y);
        self.on_mouse_up(x, y);
        self.handle_events();
        self.damage_all = true;
    }

    fn wheel(&mut self, x: f32, y: f32, dy: f32) {
        let (x, y) = self.logical(x, y);
        self.on_wheel(x, y, dy);
        self.damage_all = true;
    }

    fn take_text_edit(&mut self) -> Option<TextEdit> {
        self.text_request.take()
    }

    fn text_edit_commit(&mut self, text: &str) -> bool {
        let purpose = self.text_for.take();
        self.on_text(purpose, text);
        self.damage_all = true;
        true
    }

    fn text_edit_cancel(&mut self) {
        self.text_for = None;
        self.graph.value_band = None;
    }

    fn take_file_dialog(&mut self) -> Option<FileDialog> {
        self.file_request.take()
    }

    fn file_dialog_done(&mut self, tag: u32, paths: Option<Vec<std::path::PathBuf>>) {
        if let Some(p) = paths.and_then(|v| v.into_iter().next()) {
            self.on_file(tag, &p);
        }
        self.damage_all = true;
    }

    fn tooltips(&self) -> Vec<Tooltip> {
        let s = self.gui_scale;
        self.regions
            .iter()
            .filter(|r| !r.tip.is_empty())
            .map(|r| Tooltip { rect: DamageRect::new(r.rect.0 * s, r.rect.1 * s, r.rect.2 * s, r.rect.3 * s), text: r.tip.clone() })
            .collect()
    }

    fn wants_drops(&self) -> bool {
        true
    }

    fn files_dropped(&mut self, paths: &[std::path::PathBuf], _x: f32, _y: f32) -> bool {
        let Some(p) = paths.first() else { return false };
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        match ext.as_str() {
            "opeq" | "godeq" => self.load_preset_file(p),
            "json" => self.import_json(p),
            "opeq_theme" => {
                if theme::load_file(p) {
                    settings::set_str("customThemeFile", &p.to_string_lossy());
                }
            }
            _ => return false,
        }
        self.damage_all = true;
        true
    }
}
