//! The OpenEQ editor (port of Source/PluginEditor.{h,cpp} and the components it holds). One window
//! belongs to one instance and can edit another OpenEQ instance of the same process (the INST menu).
//! Edits reach the edited instance through its host when its own editor is open, otherwise through
//! its mailbox; see `Route`.

mod actions;
mod fmt;
mod gfx;
mod graph;
mod path_raster;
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
use openplugin::core::editor::{DamageRect, DamageTracker, FileDialog, Key, Modifiers, SizeRange, TextEdit, Tooltip};
use openplugin::core::{Editor, EditorHost, EditorState, Frame};
use openplugin::dri::goodlookindri::scene::{Image, Rect, Scene};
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
    Harm,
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
    /// Logical rectangles that still need painting. `None` from `pending` means the whole window.
    dirty: DamageTracker,
    /// Bumped when the cached chassis must be redrawn.
    static_gen: u64,
    /// `(static_gen, width bits, height bits, scale bits)` of the last real paint.
    painted_key: Option<(u64, u32, u32, u32)>,
    static_regions: Vec<widgets::Region>,
    /// Bumped when the floating chrome content changes: interaction, values, visible readouts.
    chrome_gen: u64,
    /// `(chrome_gen, width bits, height bits, scale bits)` of the baked chrome image.
    chrome_key: Option<(u64, u32, u32, u32)>,
    chrome_img: Vec<(Arc<Image>, Rect)>,
    chrome_baked: Option<gfx::BakedChrome>,
    chrome_live: bool,
    chrome_bound: R,
    chrome_regions: Vec<widgets::Region>,
    last_chrome_readout: [u32; 4],
    last_graph_gen: u64,
    last_dyn: [[u32; 3]; NUM_BANDS],
    last_in_peak: u32,
    last_out_peak: u32,
    last_clipped: bool,
    tick_count: u64,
    last_values_gen: u64,
    last_remote_gen: u64,
    last_registry_gen: u32,
    last_theme_gen: u64,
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
            dirty: DamageTracker::new(),
            static_gen: 1,
            painted_key: None,
            static_regions: Vec::new(),
            chrome_gen: 1,
            chrome_key: None,
            chrome_img: Vec::new(),
            chrome_baked: None,
            chrome_live: false,
            chrome_bound: (0.0, 0.0, 0.0, 0.0),
            chrome_regions: Vec::new(),
            last_chrome_readout: [0; 4],
            last_graph_gen: 0,
            last_dyn: [[0; 3]; NUM_BANDS],
            last_in_peak: 0,
            last_out_peak: 0,
            last_clipped: false,
            tick_count: 0,
            last_values_gen: 0,
            last_remote_gen: 0,
            last_registry_gen: u32::MAX,
            last_theme_gen: 0,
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

    /// The used bands the editor marks as selected.
    pub fn selected_bands(&self) -> Vec<usize> {
        (0..NUM_BANDS).filter(|&i| controller::is_band_used(&self.values, i) && self.graph.is_selected(i)).collect()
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
        self.repaint_all();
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
        self.repaint_all();
    }

    fn select_band(&mut self, b: usize) {
        self.graph.select_only(b.min(NUM_BANDS - 1));
        self.selection_changed();
    }

    /// Shows band `b` where the user picked none, as a new editor does: Shift+click then starts a
    /// selection without it.
    fn show_band(&mut self, b: usize) {
        self.select_band(b);
        self.graph.clear_selection();
    }

    fn selection_changed(&mut self) {
        if self.listen {
            if let Some(sh) = &self.ctl {
                sh.set_detector_audition(true, self.graph.selected as i32);
            }
        }
        self.repaint_all();
    }

    fn set_tab(&mut self, t: Tab) {
        self.tab = t;
        self.inspector_open = true;
        self.repaint_all();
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
                graph::Event::Selected => self.selection_changed(),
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

    fn repaint_all(&mut self) {
        self.static_gen = self.static_gen.wrapping_add(1);
        self.chrome_gen = self.chrome_gen.wrapping_add(1);
        self.chrome_live = false;
        self.dirty.add_all();
    }

    fn mark_plot(&mut self) {
        let l = self.layout();
        self.dirty.add(DamageRect::from_tuple(l.plot).expanded(20.0));
    }

    fn mark_chrome(&mut self) {
        let b = self.chrome_bound;
        if b.2 > 0.0 && b.3 > 0.0 {
            self.dirty.add(DamageRect::from_tuple(gfx::expanded(b, 2.0)));
        }
    }

    fn mark_rail(&mut self, rail: R) {
        // Two points covers the 1px stroke and its antialiasing, and stops short of the curve glow.
        self.dirty.add(DamageRect::from_tuple(gfx::expanded(rail, 2.0)));
    }

    /// A damage rectangle covers the spectrum, the curves, or something drawn on top of them.
    /// The plot's own damage is expanded for glow; this test uses the plot itself, so a meter
    /// rail beside it does not rebuild the spectrum.
    fn hits_plot(&self, rects: &[DamageRect]) -> bool {
        let hot = DamageRect::from_tuple(self.layout().plot);
        rects.iter().any(|r| r.touches(&hot))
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
        self.repaint_all();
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
            self.repaint_all();
        }
    }

    fn tick(&mut self, dt: f32) {
        self.tick_count += 1;
        let Some(sh) = self.ctl.clone() else { return };
        let mut structural = false;
        let theme_gen = theme::generation();
        if theme_gen != self.last_theme_gen {
            self.last_theme_gen = theme_gen;
            structural = true;
        }
        if self.editing_other() {
            let now = sh.all_values();
            if now != self.values {
                self.values = now;
                structural = true;
            }
        } else {
            // A state load (session, preset, A/B) shows up as a new generation of the shared values.
            let vg = sh.values_generation.load(Ordering::Acquire);
            if vg != self.last_values_gen {
                self.last_values_gen = vg;
                self.values = sh.all_values();
                structural = true;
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
                        structural = true;
                    }
                }
            }
        }
        self.pump_links();
        self.graph.refresh(&self.values);
        self.graph.step_motion(dt);
        let source = sh.spectrum_source.load(Ordering::Relaxed);
        self.analyzer.monitor_mode = sh.monitor_mode.load(Ordering::Relaxed);
        let rate = settings::analyzer_refresh_hz();
        let every = (60 / rate.max(15)).max(1) as u64;
        let mut plot = self.graph.moving;
        if self.tick_count.is_multiple_of(every) || self.tick_count.is_multiple_of(2) {
            plot |= self.analyzer.tick(&sh, source, sh.base_sample_rate.load(), sh.display_tilt.load(), settings::spectrum_centre_hz());
        }
        if sh.last_audio_ms.load(Ordering::Relaxed) == 0 || self.tick_count.is_multiple_of(15) {
            // No audio yet (or an idle host): the graph comes from the parameters.
            self.idle_graph();
        }
        let graph_gen = sh.graph_generation.load(Ordering::Acquire);
        if graph_gen != self.last_graph_gen {
            self.last_graph_gen = graph_gen;
            structural = true;
            plot = true;
        }
        for i in 0..NUM_BANDS {
            let now = [
                sh.dyn_gain_db[i].load().to_bits(),
                sh.dyn_envelope_db[i].load().to_bits(),
                sh.dyn_threshold_db[i].load().to_bits(),
            ];
            if now != self.last_dyn[i] {
                self.last_dyn[i] = now;
                plot = true;
            }
        }
        let in_before = self.in_meter.display_key();
        self.in_meter.update([sh.input_peak[0].load(), sh.input_peak[1].load()], [sh.input_rms[0].load(), sh.input_rms[1].load()]);
        let in_peak = sh.input_max_peak.load().to_bits();
        let in_dirty = in_before != self.in_meter.display_key() || in_peak != self.last_in_peak;
        self.last_in_peak = in_peak;
        let out_before = self.out_meter.display_key();
        self.out_meter.update([sh.meter_peak[0].load(), sh.meter_peak[1].load()], [sh.meter_rms[0].load(), sh.meter_rms[1].load()]);
        let out_peak = sh.meter_max_peak.load().to_bits();
        let clipped = sh.meter_clipped.load(Ordering::Relaxed);
        let out_dirty = out_before != self.out_meter.display_key() || out_peak != self.last_out_peak || clipped != self.last_clipped;
        self.last_out_peak = out_peak;
        self.last_clipped = clipped;
        let (tr, tn, ra) = (sh.split_transient_meter.load(), sh.split_tonal_meter.load(), sh.split_ratio_meter.load());
        let split_before = self.split_meter;
        self.split_meter[0] += (tr - self.split_meter[0]) * 0.35;
        self.split_meter[1] += (tn - self.split_meter[1]) * 0.35;
        self.split_meter[2] += (ra - self.split_meter[2]) * 0.25;
        if self.tab == Tab::Split && split_before.map(f32::to_bits) != self.split_meter.map(f32::to_bits) {
            plot = true;
        }
        let other = sh.controller().other_slot_split();
        sh.other_slot_split.store(other, Ordering::Relaxed);
        if registry::generation() != self.last_registry_gen {
            self.last_registry_gen = registry::generation();
            self.refresh_badge();
            structural = true;
        }
        let mut chrome_moved = false;
        if self.tab == Tab::Dyn {
            let b = self.graph.selected;
            let (e, t, gg) = self.sh().map(|s| (s.dyn_envelope_db[b].load(), s.dyn_threshold_db[b].load(), s.dyn_gain_db[b].load())).unwrap_or((-100.0, -24.0, 0.0));
            let q = |v: f32| fmt::round_to_int(v) as u32;
            let now = [q(e), q(t), q(gg), 0];
            if now != self.last_chrome_readout {
                self.last_chrome_readout = now;
                chrome_moved = true;
            }
        } else if self.tab == Tab::Split && self.inspector_open {
            let now = [self.split_meter[0].to_bits(), self.split_meter[1].to_bits(), self.split_meter[2].to_bits(), 0];
            if now != self.last_chrome_readout {
                self.last_chrome_readout = now;
                chrome_moved = true;
            }
        } else {
            self.last_chrome_readout = [0; 4];
        }
        if structural {
            self.repaint_all();
        }
        let freeze = self.settings_open;
        if plot && !freeze {
            self.mark_plot();
        }
        if chrome_moved && !freeze {
            self.chrome_gen = self.chrome_gen.wrapping_add(1);
            self.chrome_live = true;
            self.mark_chrome();
        }
        if (in_dirty || out_dirty) && !freeze {
            let l = self.layout();
            if in_dirty {
                self.mark_rail(l.input_rail);
            }
            if out_dirty {
                self.mark_rail(l.output_rail);
            }
        }
    }

    fn damage(&mut self) -> Option<Vec<DamageRect>> {
        let s = self.gui_scale;
        self.dirty.pending().map(|rs| rs.iter().map(|r| DamageRect::new(r.x * s, r.y * s, r.w * s, r.h * s)).collect())
    }

    fn render(&mut self, scale: f32) -> Frame<'_> {
        let scale = scale * self.gui_scale;
        gfx::set_raster_scale(scale);
        let pending = self.dirty.pending().map(|d| d.to_vec());
        let key = (self.static_gen, self.width.to_bits(), self.height.to_bits(), scale.to_bits());
        let chrome_key = (self.chrome_gen, self.width.to_bits(), self.height.to_bits(), scale.to_bits());
        let chrome_changed = self.chrome_key != Some(chrome_key);
        let skip = self.painted_key == Some(key) && !chrome_changed && pending.as_ref().is_some_and(|r| r.is_empty());
        let frame = if skip {
            self.dirty.clear();
            if self.graph.moving && !self.settings_open {
                self.mark_plot();
            }
            self.canvas.frame_damaged(scale, self.static_gen, |_| {}, |_| {}, Some(&[]))
        } else {
            let static_fresh = self.painted_key != Some(key);
            let mut static_scene = Scene::new();
            let static_regions = if static_fresh { self.paint_static(&mut static_scene) } else { Vec::new() };
            let plot_live = static_fresh || pending.as_ref().is_none_or(|rs| self.hits_plot(rs));
            if chrome_changed {
                let mut updated = false;
                if self.chrome_live && self.chrome_baked.as_ref().is_some_and(|b| b.matches(scale)) {
                    let rects = self.chrome_live_rects();
                    if !rects.is_empty() {
                        let mut chrome_scene = Scene::new();
                        let regions = self.paint_chrome(&mut chrome_scene);
                        self.chrome_regions = regions;
                        if let Some(baked) = self.chrome_baked.as_mut() {
                            self.chrome_img = baked.update(&chrome_scene, scale, &rects);
                            self.chrome_bound = baked.bounds();
                        }
                        updated = true;
                    }
                }
                if !updated {
                    let mut chrome_scene = Scene::new();
                    let regions = self.paint_chrome(&mut chrome_scene);
                    self.chrome_regions = regions;
                    match gfx::BakedChrome::bake(&chrome_scene, scale, (0.0, 0.0, self.width, self.height)) {
                        Some(baked) => {
                            self.chrome_bound = baked.bounds();
                            self.chrome_img = baked.images();
                            self.chrome_baked = Some(baked);
                        }
                        None => {
                            self.chrome_bound = (0.0, 0.0, 0.0, 0.0);
                            self.chrome_img = Vec::new();
                            self.chrome_baked = None;
                        }
                    }
                }
                self.chrome_key = Some(chrome_key);
                self.chrome_live = false;
            }
            let chrome_touch = chrome_changed || (!self.chrome_img.is_empty() && {
                let hot = DamageRect::from_tuple(gfx::expanded(self.chrome_bound, 50.0));
                pending.as_ref().is_none_or(|rs| rs.iter().any(|r| r.touches(&hot)))
            });
            let mut dynamic_scene = Scene::new();
            let dyn_regions = self.paint_dynamic(&mut dynamic_scene, true, plot_live);
            if chrome_touch {
                for (img, dest) in &self.chrome_img {
                    dynamic_scene.image(img, *dest, 1.0);
                }
            }
            if static_fresh {
                self.static_regions = static_regions.clone();
            }
            if static_fresh || plot_live || chrome_changed || pending.is_none() {
                let mut regions = self.static_regions.clone();
                regions.extend(dyn_regions);
                if plot_live || chrome_changed || pending.is_none() {
                    regions.extend(self.chrome_regions.clone());
                }
                self.regions = regions;
            }
            let damage = if pending.is_none() { None } else { pending.as_deref() };
            let moving = self.graph.moving;
            self.dirty.clear();
            if moving && !self.settings_open {
                self.mark_plot();
            }
            self.painted_key = Some(key);
            path_raster::lift_solid_clips(&mut dynamic_scene, scale);
            self.canvas.frame_damaged(
                scale,
                self.static_gen,
                |dl| { dl.append(static_scene); },
                |dl| { dl.append(dynamic_scene); },
                damage,
            )
        };
        gfx::set_raster_scale(0.0);
        frame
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
        if handled {
            self.repaint_all();
        }
        handled
    }

    fn mouse_down(&mut self, x: f32, y: f32, clicks: u32) {
        let (x, y) = self.logical(x, y);
        self.on_mouse_down(x, y, clicks, false);
        self.handle_events();
        self.repaint_all();
    }

    fn right_mouse_down(&mut self, x: f32, y: f32) -> bool {
        let (x, y) = self.logical(x, y);
        self.on_mouse_down(x, y, 1, true);
        self.handle_events();
        self.repaint_all();
        true
    }

    fn mouse_move(&mut self, x: f32, y: f32) {
        let (x, y) = self.logical(x, y);
        self.on_mouse_move(x, y);
        self.handle_events();
        self.repaint_all();
    }

    fn mouse_up(&mut self, x: f32, y: f32) {
        let (x, y) = self.logical(x, y);
        self.on_mouse_up(x, y);
        self.handle_events();
        self.repaint_all();
    }

    fn wheel(&mut self, x: f32, y: f32, dy: f32) {
        let (x, y) = self.logical(x, y);
        self.on_wheel(x, y, dy);
        self.repaint_all();
    }

    fn take_text_edit(&mut self) -> Option<TextEdit> {
        self.text_request.take()
    }

    fn text_edit_commit(&mut self, text: &str) -> bool {
        let purpose = self.text_for.take();
        self.on_text(purpose, text);
        self.repaint_all();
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
        self.repaint_all();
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
        self.repaint_all();
        true
    }
}
