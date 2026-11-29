//! Layout and painting of the window (the JUCE editor's resized() and paint()), in logical points.

use super::actions::*;
use super::gfx::{self, take_bottom, take_left, take_right, take_top, Align, R};
use super::theme::{self, alpha, brighter};
use super::widgets::{Hit, Kind, Ui};
use super::{graph, panels, spectrum, OpenEqEditor, Tab};
use crate::engine::build_idle_graph;
use crate::params::g;
use crate::registry;
use openplugin::dri::goodlookindri::color::Color as C;
use openplugin::dri::goodlookindri::scene::Scene;
use std::sync::atomic::Ordering;

pub struct Layout {
    pub row1: R,
    pub row2: R,
    pub input: R,
    pub output: R,
    pub graph_bounds: R,
    pub hud: R,
    pub keys: Option<R>,
    pub plot: R,
    pub inspector: R,
}

impl OpenEqEditor {
    pub(super) fn layout(&self) -> Layout {
        let mut b: R = (0.0, 0.0, self.width, self.height);
        let mut top = take_top(&mut b, 68.0);
        let row1 = gfx::reduced(take_top(&mut top, 36.0), 8.0, 2.0);
        let row2 = gfx::reduced(top, 8.0, 2.0);
        let output = gfx::reduced(take_right(&mut b, 140.0), 4.0, 4.0);
        let input = gfx::reduced(take_left(&mut b, 112.0), 4.0, 4.0);
        let graph_bounds = gfx::reduced(b, 6.0, 6.0);
        let mut area = gfx::reduced(graph_bounds, 4.0, 4.0);
        let mut hud_row = take_top(&mut area, 24.0);
        let hud = take_right(&mut hud_row, 380.0);
        let keys = self.keys_visible.then(|| take_bottom(&mut area, 34.0));
        let (cw, ch) = (480.0, 28.0);
        let (ow, oh) = (840.0, if self.tab == Tab::Dyn { 252.0 } else { 196.0 });
        let (w, h) = if self.inspector_open { (ow, oh) } else { (cw, ch) };
        let inspector = match self.inspector_moved {
            None => {
                let cx = graph_bounds.0 + graph_bounds.2 * 0.5;
                let by = graph_bounds.1 + graph_bounds.3 - if self.keys_visible { 38.0 } else { 6.0 };
                (cx - w * 0.5, by - h, w, h)
            }
            Some((x, y)) => {
                let m = 4.0;
                (x.clamp(m, (self.width - w - m).max(m)), y.clamp(m, (self.height - h - m).max(m)), w, h)
            }
        };
        Layout { row1, row2, input, output, graph_bounds, hud, keys, plot: area, inspector }
    }

    pub(super) fn idle_graph(&mut self) {
        let Some(sh) = self.ctl.clone() else { return };
        let ran = sh.graph_generation.load(Ordering::Acquire) > 0 && sh.last_audio_ms.load(Ordering::Relaxed) > 0;
        if !ran {
            let sr = sh.base_sample_rate.load() as f64;
            sh.graph.publish(build_idle_graph(&self.values, if sr > 0.0 { sr } else { 44100.0 }));
        }
    }

    pub(super) fn refresh_badge(&mut self) {
        let id = self.ctl_id;
        let snap = registry::snapshot();
        let e = snap.iter().find(|e| e.id == id);
        let name = e.map(|e| e.name.clone()).unwrap_or_else(|| "OpenEQ".into());
        self.badge = (if self.editing_other() { format!("EDITING {name}") } else { name }, e.and_then(|e| e.track_colour));
    }

    pub(super) fn restriction_notice(&self) -> String {
        let Some(sh) = self.sh() else { return String::new() };
        let mut notes = Vec::new();
        if self.v(g::PROCESSING_MODE) as i32 != 0 {
            if sh.lp_omits_dynamics.load(Ordering::Relaxed) {
                notes.push("Linear-phase modes leave dynamic bands out");
            }
            if sh.lp_omits_all_pass.load(Ordering::Relaxed) {
                notes.push("Linear phase leaves all-pass bands out");
            }
        }
        if sh.monitor_mode.load(Ordering::Relaxed) != 0 {
            notes.push("Monitor is temporary and is not saved");
        }
        if sh.audition_band.load(Ordering::Relaxed) >= 0 {
            notes.push("Frequency audition is temporary and is not saved");
        }
        if sh.detector_audition_band.load(Ordering::Relaxed) >= 0 {
            notes.push("Detector listen is temporary and is not saved");
        }
        if self.v(g::SPECTRAL_AMOUNT) > 1.0e-4 {
            notes.push("Resonance suppressor is on and adds latency");
        }
        if sh.lp_omits_split.load(Ordering::Relaxed) {
            notes.push("Split needs Zero Latency mode. The linear-phase modes use the band gain alone");
        }
        notes.join(". ")
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn paint(&mut self, s: &mut Scene) {
        let values = self.values.clone();
        let mut ui = Ui::new(&values, self.hover, self.pressed.clone());
        let p = ui.p;
        let l = self.layout();
        let full: R = (0.0, 0.0, self.width, self.height);
        s.fill_rect(gfx::rect(full), p.chassis_top, p.chassis_bottom, true);
        let (cx, cy) = (self.width * 0.5, self.height * 0.5);
        for i in 0..3 {
            let rr = self.width * 0.72 * (0.42 + 0.2 * i as f32);
            s.fill_ellipse_solid(gfx::rect(gfx::circle_r(cx, cy, rr)), alpha(C(0xff000000), 0.05 + 0.1 * i as f32 * 0.3));
        }
        gfx::stroke_round(s, full, 0.0, p.chassis_rim, 1.0);
        let bar = gfx::reduced((0.0, 0.0, self.width, 70.0), 1.0, 1.0);
        gfx::gradient_round(s, bar, 4.0, p.bar_top, p.bar_bottom);
        gfx::stroke_round(s, bar, 4.0, p.panel_edge, 1.0);
        gfx::hline(s, bar.1 + 1.0, bar.0 + 4.0, bar.0 + bar.2 - 4.0, C(0x2effffff));

        // Row 1: title, version, instance badge; master keys right; undo, A/B, preset in the centre.
        let mut r1 = l.row1;
        gfx::text(s, (r1.0, r1.1, 90.0, 28.0), "OpenEQ", 22.0, p.bar_text, Align::Left);
        take_left(&mut r1, 90.0);
        gfx::text(s, gfx::centred(take_left(&mut r1, 58.0), 58.0, 16.0), crate::VERSION_LABEL, 8.5, p.bar_text_dim, Align::Left);
        take_left(&mut r1, 4.0);
        let swatch = gfx::centred(take_left(&mut r1, 10.0), 8.0, 16.0);
        if let Some(col) = self.badge.1 {
            let argb = 0xff00_0000 | (col >> 8);
            gfx::fill_round(s, swatch, 2.0, C(argb));
            gfx::stroke_round(s, swatch, 2.0, alpha(C(0xff000000), 0.5), 0.75);
        }
        take_left(&mut r1, 2.0);
        let inst = gfx::reduced(take_left(&mut r1, 170.0), 0.0, 2.0);
        let badge = self.badge.0.clone();
        ui.bar_button(s, inst, &badge, self.editing_other(), B_INST, if self.editing_other() { "This window is editing another instance. Click to switch." } else { "Instances in this session, by track name. Choose one to edit it in this window." });
        ui.bar_button(s, gfx::reduced(take_right(&mut r1, 68.0), 2.0, 2.0), "Settings", false, B_SETTINGS, "Global settings: wheel direction, knob speed, floating controller, refresh rate, favourites.");
        ui.bar_button(s, gfx::reduced(take_right(&mut r1, 48.0), 2.0, 2.0), if self.full { "Window" } else { "Full" }, false, B_FULL, "Fill the display, or return to the previous size. Hosts may not allow plugin windows to resize.");
        let bypass = gfx::reduced(take_right(&mut r1, 78.0), 4.0, 2.0);
        ui.pill(s, bypass, "BYPASS", self.v(g::BYPASS) > 0.5, p.output, true, Hit::Toggle { param: g::BYPASS }, "Bypass the whole plugin");
        let pol = gfx::reduced(take_right(&mut r1, 86.0), 2.0, 2.0);
        ui.pill(s, pol, "\u{00D8} INVERT", self.v(g::POLARITY) > 0.5, p.output, true, Hit::Toggle { param: g::POLARITY }, "Invert the wet output polarity. Dry bypass is unchanged.");
        let mon = gfx::reduced(take_right(&mut r1, 84.0), 2.0, 2.0);
        let mut mr = mon;
        gfx::text(s, take_top(&mut mr, 11.0), "MONITOR", 8.0, p.bar_text_dim, Align::Centre);
        let mode = self.sh().map(|sh| sh.monitor_mode.load(Ordering::Relaxed)).unwrap_or(0);
        ui.bar_button(s, gfx::reduced(mr, 4.0, 0.0), graph::monitor_label(mode), mode != 0, B_MONITOR, "Monitor: LR, left, right, mid or side. Temporary, not saved.");
        let cw = r1.2.min(360.0);
        let mut centre = (r1.0 + (r1.2 - cw) * 0.5, r1.1, cw, r1.3);
        let can_undo = self.sh().map(|sh| sh.controller().can_undo()).unwrap_or(false);
        let _ = can_undo;
        ui.bar_button(s, gfx::reduced(take_left(&mut centre, 56.0), 2.0, 2.0), "Undo", false, B_UNDO, "Undo the last graph edit");
        ui.bar_button(s, gfx::reduced(take_left(&mut centre, 56.0), 2.0, 2.0), "Redo", false, B_REDO, "Redo the last graph edit");
        take_left(&mut centre, 6.0);
        let slot = self.sh().map(|sh| sh.controller().ab_slot).unwrap_or(0);
        ui.bar_button(s, gfx::reduced(take_left(&mut centre, 30.0), 1.0, 2.0), "A", slot == 0, B_A, "Hear slot A");
        ui.bar_button(s, gfx::reduced(take_left(&mut centre, 30.0), 1.0, 2.0), "B", slot == 1, B_B, "Hear slot B");
        take_left(&mut centre, 6.0);
        ui.bar_button(s, gfx::reduced(centre, 2.0, 2.0), "Preset", false, B_PRESET, "Factory presets. User files live in the OpenEQ Presets folder.");

        // Row 2: engine and mode.
        let mut r2 = l.row2;
        ui.cycle(s, gfx::reduced(take_left(&mut r2, 176.0), 2.0, 2.0), g::PROCESSING_MODE, "MODE", true, false, true, 0, "Zero Latency, Linear Phase, Analog, Mix or Analog ZL");
        take_left(&mut r2, 10.0);
        ui.cycle(s, gfx::reduced(take_left(&mut r2, 156.0), 2.0, 2.0), g::LINEAR_PHASE_QUALITY, "QUALITY", true, false, true, 0, "Linear-phase FIR length");
        take_left(&mut r2, 10.0);
        ui.cycle(s, gfx::reduced(take_left(&mut r2, 124.0), 2.0, 2.0), g::MIX_CROSSOVER, "XOVER", true, false, true, 0, "Mix mode: the frequency where minimum phase hands over to linear phase");
        let os = gfx::reduced(take_right(&mut r2, 112.0), 2.0, 2.0);
        ui.pill(s, os, "2x OVERSAMPLE", self.v(g::OVERSAMPLE2X) > 0.5, p.bar_key_on, true, Hit::Toggle { param: g::OVERSAMPLE2X }, "2x oversampling: the processing runs at twice the rate. Reports its latency. Costs more CPU.");
        take_right(&mut r2, 6.0);
        let ul = gfx::reduced(take_right(&mut r2, 84.0), 2.0, 2.0);
        ui.pill(s, ul, "117-BIT", self.v(g::ULTRA_PRECISION) > 0.5, p.bar_key_on, true, Hit::Toggle { param: g::ULTRA_PRECISION }, "117-bit ultra-high precision: double-double filter state. Costs more CPU. Saved with the session.");

        // Scope.
        let gb = l.graph_bounds;
        gfx::fill_round(s, gb, 6.0, p.scope_fill);
        s.fill_round(gfx::rect((gb.0, gb.1, gb.2, 34.0)), 6.0, alpha(p.scope_inner, 0.45), alpha(p.scope_inner, 0.0), true);
        s.glow_round(gfx::rect(gfx::reduced(gb, gb.2 * 0.25, gb.3 * 0.25)), 6.0, alpha(p.signal_glow, 0.10), gb.3 * 0.4, Default::default());
        gfx::stroke_round(s, gb, 6.0, p.scope_border, 1.0);
        gfx::stroke_round(s, gfx::reduced(gb, 1.5, 1.5), 5.0, C(0x2affffff), 0.75);

        // Columns.
        self.paint_input(s, &mut ui, l.input);
        self.paint_output(s, &mut ui, l.output);

        // Analyzer and graph.
        let plot = l.plot;
        if let Some(sh) = self.ctl.clone() {
            s.clip_round(gfx::rect(plot), 4.0);
            let source = sh.spectrum_source.load(Ordering::Relaxed);
            self.analyzer.paint(s, plot, &sh, source, sh.base_sample_rate.load(), sh.display_tilt.load(), crate::settings::spectrum_centre_hz());
            self.graph.rect = plot;
            let snap = sh.graph.read();
            // The graph paints with its own state; the context only reads.
            let mut graph = std::mem::take(&mut self.graph);
            graph.paint(s, &super::actions::ReadCtx { ed: self }, &snap);
            self.graph = graph;
            s.pop_clip();
            let notice = self.restriction_notice();
            let ink = if p.light && source < 3 { p.scope_ink } else { C(0xffffffff) };
            gfx::text(s, (gb.0 + 12.0, gb.1 + 6.0, gb.2 - 360.0, 16.0), &notice, 11.0, ink, Align::Left);
        }

        // HUD keys on the graph.
        let mut hud = l.hud;
        let source = self.sh().map(|sh| sh.spectrum_source.load(Ordering::Relaxed)).unwrap_or(0);
        const SOURCES: [&str; 6] = ["POST", "PRE", "SIDE", "WATER", "SPECTRO", "SPEC 3D"];
        ui.button(s, gfx::reduced(take_right(&mut hud, 70.0), 2.0, 2.0), SOURCES[source.clamp(0, 5) as usize], false, B_SOURCE, "Analyzer view: post, pre, external sidechain, 3D waterfall, spectrogram, or 3D spectrogram. Not saved.");
        ui.button(s, gfx::reduced(take_right(&mut hud, 56.0), 2.0, 2.0), &format!("{} dB", graph::range_db() as i32), false, B_RANGE, "Graph range: 12, 18, or 30 dB. Global, and not saved.");
        ui.button(s, gfx::reduced(take_right(&mut hud, 50.0), 2.0, 2.0), "FFT", false, B_FFT, "Analyzer resolution, speed, and range. Global, and not saved.");
        ui.button(s, gfx::reduced(take_right(&mut hud, 50.0), 2.0, 2.0), "Keys", self.keys_visible, B_KEYS, "Show a piano keyboard. Click a key to set the selected band's frequency to that note.");
        ui.button(s, gfx::reduced(take_right(&mut hud, 54.0), 2.0, 2.0), "Grab", self.graph.grab_armed, B_GRAB, "Freeze the spectrum, then drag on empty graph space to place a bell on the nearest peak. The grab is not saved.");
        ui.button(s, gfx::reduced(take_right(&mut hud, 50.0), 2.0, 2.0), "List", self.tab == Tab::List, B_LIST, "Show or hide the band list. Drag cards to reorder, double-click a value to edit it.");

        if let Some(k) = l.keys {
            self.paint_keys(s, k);
        }

        panels::paint_inspector(self, s, &mut ui, l.inspector);

        if self.settings_open {
            panels::paint_settings(self, s, &mut ui, full);
        }
        if let Some((title, body)) = self.alert.clone() {
            let w = 420.0f32;
            let lines = goodlookindri_shell::text::wrap(&body, 12.0, w - 32.0);
            let h = 86.0 + lines.len() as f32 * 16.0;
            let r = ((self.width - w) * 0.5, (self.height - h) * 0.5, w, h);
            gfx::fill(s, full, alpha(C(0xff000000), 0.35));
            gfx::fill_round(s, r, 6.0, C(0xff1b2125));
            gfx::stroke_round(s, r, 6.0, C(0xff3a454c), 1.0);
            gfx::text(s, (r.0 + 16.0, r.1 + 10.0, w - 32.0, 20.0), &title, 13.0, C(0xffffffff), Align::Left);
            for (i, line) in lines.iter().enumerate() {
                gfx::text(s, (r.0 + 16.0, r.1 + 38.0 + i as f32 * 16.0, w - 32.0, 16.0), line, 12.0, C(0xffd0d6da), Align::Left);
            }
            ui.button(s, (r.0 + w - 86.0, r.1 + h - 34.0, 70.0, 24.0), "OK", true, B_ALERT_OK, "");
        }
        if let Some(m) = &self.menu {
            m.paint(s);
        }
        self.regions = ui.regions;
    }

    fn paint_column_frame(s: &mut Scene, p: &theme::Palette, r: R, title: &str) {
        let b = gfx::reduced(r, 2.0, 2.0);
        gfx::fill_round(s, (b.0, b.1 + 1.0, b.2, b.3), 6.0, alpha(C(0xff000000), 0.40));
        gfx::gradient_round(s, b, 6.0, p.panel_top, p.panel_bottom);
        gfx::stroke_round(s, b, 6.0, p.panel_edge, 1.0);
        gfx::text(s, (b.0, b.1, b.2, 24.0), title, 11.0, p.text_bright, Align::Centre);
        gfx::hline(s, r.1 + 25.0, b.0 + 6.0, b.0 + b.2 - 6.0, alpha(p.panel_edge, 0.6));
    }

    fn paint_input(&mut self, s: &mut Scene, ui: &mut Ui, r: R) {
        let p = ui.p;
        Self::paint_column_frame(s, &p, r, "INPUT");
        let mut b = gfx::reduced(r, 6.0, 6.0);
        take_top(&mut b, 24.0);
        let meter = gfx::reduced(take_left(&mut b, super::widgets::METER_WIDTH), 2.0, 4.0);
        take_left(&mut b, 4.0);
        let kh = b.3.min(132.0);
        let knob = take_top(&mut b, kh);
        let maxp = self.sh().map(|sh| sh.input_max_peak.load()).unwrap_or(0.0);
        self.in_meter.paint(s, &p, meter, maxp, maxp >= 0.999);
        ui.add_button_region(super::widgets::Meter::readout_area(meter), B_INPUT_CLEAR, "Click to restart the highest input peak");
        ui.add_button_region((r.0, r.1, r.2, 34.0), B_INPUT_CLEAR, "");
        ui.knob(s, knob, g::INPUT_GAIN, "TRIM", Kind::Gain, p.output, true, "Input trim, applied before the EQ and the analyzer (-24 dB to +24 dB)");
    }

    fn paint_output(&mut self, s: &mut Scene, ui: &mut Ui, r: R) {
        let p = ui.p;
        Self::paint_column_frame(s, &p, r, "OUTPUT");
        let mut b = gfx::reduced(r, 6.0, 6.0);
        take_top(&mut b, 24.0);
        let meter = gfx::reduced(take_left(&mut b, super::widgets::METER_WIDTH), 2.0, 4.0);
        take_left(&mut b, 4.0);
        let (caption_h, auto_h) = (13.0, 22.0);
        let knob_h = ((b.3 - 3.0 * caption_h - auto_h - 8.0) / 6.0).max(40.0);
        let place = |b: &mut R| gfx::reduced(take_top(b, knob_h), 0.0, 1.0);
        let caption = |s: &mut Scene, area: R, label: &str| {
            gfx::text(s, area, label, 8.5, p.text_dim, Align::Left);
            let tw = gfx::text_width(label, 8.5) + 6.0;
            gfx::hline(s, (area.1 + area.3 * 0.5).round(), area.0 + tw, area.0 + area.2, alpha(p.panel_edge, 0.7));
        };
        let c0 = take_top(&mut b, caption_h);
        caption(s, c0, "LEVEL");
        let k = place(&mut b);
        ui.knob(s, k, g::OUTPUT_GAIN, "OUTPUT", Kind::Gain, C(0xff35c6f0), true, "Output gain");
        let a = take_top(&mut b, auto_h);
        ui.toggle(s, a, g::AUTO_GAIN, "AUTO", p.output, true, "Auto gain: compensates the level change of the EQ curve");
        take_top(&mut b, 2.0);
        let k = place(&mut b);
        ui.knob(s, k, g::GAIN_SCALE, "SCALE", Kind::Level, C(0xff38bdf8), true, "Gain scale: multiplies every band's gain");
        take_top(&mut b, 3.0);
        let c1 = take_top(&mut b, caption_h);
        caption(s, c1, "STEREO");
        let k = place(&mut b);
        ui.knob(s, k, g::STEREO_WIDTH, "WIDTH", Kind::Level, C(0xffa78bfa), true, "Stereo width");
        let k = place(&mut b);
        ui.knob(s, k, g::OUTPUT_PAN, "PAN", Kind::Pan, C(0xff34d399), true, "Output balance");
        let k = place(&mut b);
        ui.knob(s, k, g::SIDE_GAIN, "SIDE", Kind::SideDb, C(0xffec4899), true, "Side level");
        take_top(&mut b, 3.0);
        let c2 = take_top(&mut b, caption_h);
        caption(s, c2, "COLOUR");
        let k = place(&mut b);
        ui.knob(s, k, g::DRIVE, "DRIVE", Kind::Attenuation, C(0xfff59e0b), true, "Drive: an odd tanh colour at 2x. Zero is a bypass.");
        let (maxp, clipped) = self.sh().map(|sh| (sh.meter_max_peak.load(), sh.meter_clipped.load(Ordering::Relaxed))).unwrap_or((0.0, false));
        self.out_meter.paint(s, &p, meter, maxp, clipped);
        ui.add_button_region(super::widgets::Meter::readout_area(meter), B_OUTPUT_CLEAR, "Click to clear the clip light");
        ui.add_button_region((r.0, r.1, r.2, 34.0), B_OUTPUT_CLEAR, "");
    }

    fn paint_keys(&self, s: &mut Scene, r: R) {
        let w = r.2;
        let note_x = |n: f32| r.0 + spectrum::frequency_to_x(440.0 * 2f32.powf((n - 69.0) / 12.0), w);
        gfx::fill(s, r, C(0xffd6dbe0));
        let black_h = r.3 * 0.60;
        let hovered = self.hover.and_then(|(x, y)| gfx::inside(r, x, y).then(|| key_note_at(r, x, y)));
        if let Some(n) = hovered.filter(|n| !is_black(*n)) {
            let (x1, x2) = (note_x(n as f32 - 0.5), note_x(n as f32 + 0.5));
            gfx::fill(s, (x1, r.1, x2 - x1, r.3), C(0x6635c6f0));
        }
        for n in KEY_MIN..=KEY_MAX {
            if !is_black(n) {
                gfx::vline(s, note_x(n as f32 + 0.5).round(), r.1 + black_h, r.1 + r.3, C(0x44000000));
            }
        }
        for n in KEY_MIN..=KEY_MAX {
            if is_black(n) {
                let (x1, x2) = (note_x(n as f32 - 0.5), note_x(n as f32 + 0.5));
                let hot = hovered == Some(n);
                gfx::fill(s, (x1, r.1, (x2 - x1).max(1.0), black_h), if hot { C(0xff1d9fc6) } else { C(0xff1b2226) });
            }
            if n % 12 == 0 {
                let (x1, x2) = (note_x(n as f32 - 0.5), note_x(n as f32 + 0.5));
                gfx::vline(s, x1.round(), r.1, r.1 + r.3, C(0x3335c6f0));
                gfx::text(s, (x1 - 2.0, r.1 + r.3 - 14.0, x2 - x1 + 4.0, 12.0), &format!("C{}", n / 12 - 1), 8.5, C(0xff1b2226), Align::Centre);
            }
        }
        gfx::hline(s, r.1, r.0, r.0 + r.2, C(0x55000000));
        let _ = brighter;
    }
}

pub const KEY_MIN: i32 = 16;
pub const KEY_MAX: i32 = 135;

pub fn is_black(n: i32) -> bool {
    matches!(n.rem_euclid(12), 1 | 3 | 6 | 8 | 10)
}

/// The key under a point of the keyboard strip `r`.
pub fn key_note_at(r: R, x: f32, y: f32) -> i32 {
    let w = r.2;
    let note_x = |n: f32| r.0 + spectrum::frequency_to_x(440.0 * 2f32.powf((n - 69.0) / 12.0), w);
    if y - r.1 <= r.3 * 0.60 {
        for n in KEY_MIN..=KEY_MAX {
            if is_black(n) && x >= note_x(n as f32 - 0.5) && x <= note_x(n as f32 + 0.5) {
                return n;
            }
        }
    }
    let (lo, hi) = (20f32.log10(), 20000f32.log10());
    let t = ((x - r.0) / w).clamp(0.0, 1.0);
    let f = 10f32.powf(lo + t * (hi - lo));
    (69.0 + 12.0 * (f / 440.0).log2()).round().clamp(KEY_MIN as f32, KEY_MAX as f32) as i32
}

pub fn note_frequency(n: i32) -> f32 {
    440.0 * 2f32.powf((n as f32 - 69.0) / 12.0)
}

impl Ui<'_> {
    pub fn add_button_region(&mut self, rect: R, id: i32, tip: &str) {
        self.regions.push(super::widgets::Region { rect, hit: Hit::Button(id), enabled: true, tip: tip.to_string() });
    }
}
