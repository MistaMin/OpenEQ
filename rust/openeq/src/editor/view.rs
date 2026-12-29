//! Layout and painting of the window (the JUCE editor's resized() and paint()), in logical points.

use super::actions::*;
use super::gfx::{self, take_bottom, take_left, take_right, take_top, Align, R};
use super::theme::{self, alpha, brighter};
use super::widgets::{Hit, Kind, Meter, Region, Ui};
use super::{graph, panels, spectrum, OpenEqEditor};
use crate::engine::build_idle_graph;
use crate::params::{g, hp_out};
use crate::registry;
use openplugin::dri::goodlookindri::color::Color as C;
use openplugin::dri::goodlookindri::scene::{Point, Scene};
use std::sync::atomic::Ordering;

pub struct Layout {
    pub topbar: R,
    pub engine_btn: R,
    pub input_rail: R,
    pub output_rail: R,
    pub graph_bounds: R,
    pub hud: R,
    pub keys: Option<R>,
    pub plot: R,
    pub inspector: R,
    pub engine_popover: Option<R>,
    pub io_popover: Option<R>,
}

pub const BAR_H: f32 = 42.0;
/// The top bar's centre group left of the Engine key: Undo | Redo, A | B, Preset, MODE, 8 apart.
const CENTRE_LEAD: f32 = 92.0 + 56.0 + 76.0 + 164.0 + 4.0 * 8.0;
/// The right group: MON 48, polarity 30, BYPASS 62, Full 44, Settings 62, 6 apart.
const RIGHT_W: f32 = 48.0 + 30.0 + 62.0 + 44.0 + 62.0 + 4.0 * 6.0;

/// A slice of the vertical chassis gradient: the edge colours are sampled from the full-window
/// gradient, so splitting the background around opaque regions keeps the same colours per pixel.
fn chassis_rect(s: &mut Scene, x: f32, y: f32, w: f32, h: f32, top: C, bottom: C, full_h: f32) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let at = |y: f32| theme::lerp(top, bottom, (y / full_h).clamp(0.0, 1.0));
    s.fill_rect(gfx::rect((x, y, w, h)), at(y), at(y + h), true);
}

/// The part of a filled circle that falls inside horizontal band `y0..y1`, as a short arc polygon.
/// The background's three vignette circles are almost entirely covered by opaque chrome; only the
/// 4px bands above and below the scope show them, so rasterising just those intersections is cheap.
fn ellipse_band(s: &mut Scene, cx: f32, cy: f32, r: f32, y0: f32, y1: f32, color: C) {
    let (lo, hi) = (y0.min(y1).max(cy - r), y0.max(y1).min(cy + r));
    if hi <= lo {
        return;
    }
    let r2 = r * r;
    let half = |y: f32| (r2 - (y - cy) * (y - cy)).max(0.0).sqrt();
    if half(lo) <= 0.0 && half(hi) <= 0.0 {
        return;
    }
    let n = ((hi - lo).ceil() as usize).clamp(2, 8);
    let mut pts = Vec::with_capacity(2 * (n + 1));
    for k in 0..=n {
        let y = lo + (hi - lo) * k as f32 / n as f32;
        pts.push(Point::new(cx + half(y), y));
    }
    for k in (0..=n).rev() {
        let y = lo + (hi - lo) * k as f32 / n as f32;
        pts.push(Point::new(cx - half(y), y));
    }
    s.fill_poly(pts, color, color);
}

/// The small area outside a rounded corner inside its corner square, filled with the chassis
/// colour. Used when the scope interior comes from the framebuffer's clear colour.
fn corner_cut(s: &mut Scene, gb: R, rad: f32, dx: f32, dy: f32, color: C) {
    use std::f32::consts::{PI, TAU};
    let corner = (
        if dx < 0.0 { gb.0 } else { gb.0 + gb.2 },
        if dy < 0.0 { gb.1 } else { gb.1 + gb.3 },
    );
    let (cx, cy) = (corner.0 - dx * rad, corner.1 - dy * rad);
    let start = 0.0f32.atan2(dx);
    let mut end = dy.atan2(0.0);
    while end - start > PI {
        end -= TAU;
    }
    while end - start < -PI {
        end += TAU;
    }
    let mut pts = Vec::with_capacity(8);
    pts.push(Point::new(corner.0, corner.1));
    for k in 0..=4 {
        let a = start + (end - start) * k as f32 / 4.0;
        pts.push(Point::new(cx + rad * a.cos(), cy + rad * a.sin()));
    }
    s.fill_poly(pts, color, color);
}

impl OpenEqEditor {
    /// 0 in the narrowest window (1100 points), 1 in the widest (1900): the badge and Engine widen.
    fn bar_t(&self) -> f32 {
        ((self.width - 1100.0) / 800.0).clamp(0.0, 1.0)
    }

    /// The top bar's left group: title, version, track colour and the instance badge.
    fn bar_left(&self) -> [R; 4] {
        let mut b = gfx::reduced((0.0, 0.0, self.width, BAR_H), 12.0, 7.0);
        let title = take_left(&mut b, 58.0);
        take_left(&mut b, 6.0);
        let version = take_left(&mut b, gfx::text_width(crate::VERSION_LABEL, 8.5).ceil() + 2.0);
        take_left(&mut b, 8.0);
        let swatch = gfx::centred(take_left(&mut b, 6.0), 6.0, 14.0);
        take_left(&mut b, 6.0);
        [title, version, swatch, take_left(&mut b, 124.0 + 44.0 * self.bar_t())]
    }

    pub(super) fn layout(&self) -> Layout {
        let mut b: R = (0.0, 0.0, self.width, self.height);
        let topbar = take_top(&mut b, BAR_H);
        let input_rail = gfx::reduced(take_left(&mut b, 34.0), 2.0, 4.0);
        let output_rail = gfx::reduced(take_right(&mut b, 40.0), 2.0, 4.0);
        let graph_bounds = gfx::reduced(b, 4.0, 4.0);
        // The centre group sits midway between the left and right groups.
        let badge = self.bar_left()[3];
        let (left_end, right_start) = (badge.0 + badge.2, self.width - 12.0 - RIGHT_W);
        let engine_w = 86.0 + 10.0 * self.bar_t();
        let cx = left_end + ((right_start - left_end - CENTRE_LEAD - engine_w) * 0.5).max(0.0);
        let engine_btn = (cx + CENTRE_LEAD, 7.0, engine_w, 28.0);
        let mut area = gfx::reduced(graph_bounds, 4.0, 4.0);
        let mut hud_row = take_top(&mut area, 26.0);
        let hud = take_right(&mut hud_row, 318.0);
        let keys = self.keys_visible.then(|| take_bottom(&mut area, 32.0));
        // One open height for every tab, so switching tabs never moves the graph's view.
        let (w, h) = if self.inspector_open { ((graph_bounds.2 - 24.0).clamp(640.0, 880.0), 236.0) } else { ((graph_bounds.2 - 24.0).min(620.0), 32.0) };
        let inspector = match self.inspector_moved {
            None => {
                let by = graph_bounds.1 + graph_bounds.3 - if self.keys_visible { 40.0 } else { 8.0 };
                (graph_bounds.0 + (graph_bounds.2 - w) * 0.5, by - h, w, h)
            }
            Some((x, y)) => (x.clamp(4.0, (self.width - w - 4.0).max(4.0)), y.clamp(44.0, (self.height - h - 4.0).max(44.0)), w, h),
        };
        let engine_popover = self.engine_open.then(|| (engine_btn.0.clamp(8.0, (self.width - 364.0).max(8.0)), 46.0, 356.0, 274.0));
        let io_popover = self.io_open.then(|| {
            let y = (48.0 + (graph_bounds.3 - 368.0) * 0.5).max(48.0);
            ((output_rail.0 - 304.0).max(8.0), y.min(self.height - 372.0).max(48.0), 296.0, 368.0)
        });
        Layout { topbar, engine_btn, input_rail, output_rail, graph_bounds, hud, keys, plot: area, inspector, engine_popover, io_popover }
    }

    pub(super) fn idle_graph(&mut self) {
        let Some(sh) = self.ctl.clone() else { return };
        let ran = sh.graph_generation.load(Ordering::Acquire) > 0 && sh.last_audio_ms.load(Ordering::Relaxed) > 0;
        if !ran {
            let sr = sh.base_sample_rate.load() as f64;
            sh.publish_idle_graph(build_idle_graph(&self.values, if sr > 0.0 { sr } else { 44100.0 }));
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

    /// Full paint for tests that read hit regions. The frame path uses the static, dynamic and
    /// chrome passes separately.
    #[cfg(test)]
    pub(super) fn paint(&mut self, s: &mut Scene) {
        let static_regions = self.paint_static(s);
        let mut dyn_regions = self.paint_dynamic(s, true, true);
        let chrome_regions = self.paint_chrome(s);
        dyn_regions.extend(chrome_regions);
        self.static_regions = static_regions.clone();
        let mut regions = static_regions;
        regions.extend(dyn_regions);
        self.regions = regions;
    }

    /// The chassis and the chrome that only changes on interaction: top bar, HUD and keys.
    #[allow(clippy::too_many_lines)]
    pub(super) fn paint_static(&mut self, s: &mut Scene) -> Vec<Region> {
        let values = self.values.clone();
        let mut ui = Ui::new(&values, self.hover, self.pressed.clone());
        let p = ui.p;
        let l = self.layout();
        let full: R = (0.0, 0.0, self.width, self.height);
        let gb = l.graph_bounds;
        let (cx, cy) = (self.width * 0.5, self.height * 0.5);
        let outer_r = self.width * 0.72 * 0.82;
        let outer_covers = outer_r >= (cx * cx + cy * cy).sqrt() + 1.0;
        // On normal window sizes the outermost vignette circle covers every pixel, so fold its
        // black alpha into the chassis colours; the opaque scope/top bar hide the middle of the
        // other two, leaving only the 4px bands above and below the scope to draw.
        if outer_covers && self.width >= 900.0 && self.height >= 500.0 {
            let outer = alpha(C(0xff000000), 0.05 + 0.1 * 2.0 * 0.3);
            let keep = 1.0 - outer.alpha_f();
            let dim = |c: C| theme::lerp(C(0xff000000), c, keep);
            let (ct, cb) = (dim(p.chassis_top), dim(p.chassis_bottom));
            // The scope interior is the framebuffer's clear colour, so only the strips outside the
            // scope (and the four rounded corner cut-offs) need the chassis gradient.
            self.canvas.set_background(p.scope_fill.0 & 0x00ff_ffff);
            chassis_rect(s, 0.0, BAR_H, self.width, (gb.1 - BAR_H).max(0.0), ct, cb, self.height);
            chassis_rect(s, 0.0, gb.1 + gb.3, self.width, (self.height - gb.1 - gb.3).max(0.0), ct, cb, self.height);
            chassis_rect(s, 0.0, gb.1, gb.0, gb.3, ct, cb, self.height);
            chassis_rect(s, gb.0 + gb.2, gb.1, (self.width - gb.0 - gb.2).max(0.0), gb.3, ct, cb, self.height);
            let at_y = |y: f32| theme::lerp(ct, cb, (y / self.height).clamp(0.0, 1.0));
            for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let y = if dy < 0.0 { gb.1 } else { gb.1 + gb.3 };
                corner_cut(s, gb, 6.0, dx, dy, at_y(y));
            }
            for i in 0..2 {
                let rr = self.width * 0.72 * (0.42 + 0.2 * i as f32);
                let col = alpha(C(0xff000000), 0.05 + 0.1 * i as f32 * 0.3);
                ellipse_band(s, cx, cy, rr, BAR_H, gb.1, col);
                ellipse_band(s, cx, cy, rr, gb.1 + gb.3, self.height, col);
            }
            // The rim shows only below the opaque top bar (and the bottom row).
            let rim = alpha(p.chassis_rim, 0.5);
            gfx::fill(s, (0.0, self.height - 1.0, self.width, 1.0), rim);
            gfx::fill(s, (0.0, BAR_H, 1.0, (self.height - BAR_H - 1.0).max(0.0)), rim);
            gfx::fill(s, (self.width - 1.0, BAR_H, 1.0, (self.height - BAR_H - 1.0).max(0.0)), rim);
        } else {
            s.fill_rect(gfx::rect(full), p.chassis_top, p.chassis_bottom, true);
            for i in 0..3 {
                let rr = self.width * 0.72 * (0.42 + 0.2 * i as f32);
                s.fill_ellipse_solid(gfx::rect(gfx::circle_r(cx, cy, rr)), alpha(C(0xff000000), 0.05 + 0.1 * i as f32 * 0.3));
            }
            gfx::stroke_round(s, full, 0.0, p.chassis_rim, 1.0);
            gfx::fill_round(s, gb, 6.0, p.scope_fill);
        }
        self.paint_top_bar(s, &mut ui, &l);
        s.fill_round(gfx::rect((gb.0, gb.1, gb.2, 34.0)), 6.0, alpha(p.scope_inner, 0.45), alpha(p.scope_inner, 0.0), true);
        s.glow_round(gfx::rect(gfx::reduced(gb, gb.2 * 0.25, gb.3 * 0.25)), 6.0, alpha(p.signal_glow, 0.10), gb.3 * 0.4, Default::default());
        gfx::stroke_ring(s, gb, 6.0, p.scope_border, 1.0);
        gfx::stroke_ring(s, gfx::reduced(gb, 1.5, 1.5), 5.0, C(0x2affffff), 0.75);
        let source = self.sh().map(|sh| sh.spectrum_source.load(Ordering::Relaxed)).unwrap_or(0);
        if source >= 3 {
            gfx::fill_round(s, l.plot, 4.0, p.graph_background);
        }
        if let Some(sh) = self.ctl.clone() {
            let snap = sh.graph.read();
            let mut graph = std::mem::take(&mut self.graph);
            graph.rect = l.plot;
            gfx::set_curve_clip(l.plot, 4.0);
            graph.paint_response_fill(s, &super::actions::ReadCtx { ed: self }, &snap);
            gfx::clear_curve_clip();
            self.graph = graph;
        }
        let notice = self.restriction_notice();
        if !notice.is_empty() {
            let r = (gb.0 + 10.0, gb.1 + 8.0, (gfx::text_width(&notice, 10.5) + 22.0).min(gb.2 - 350.0).max(0.0), 22.0);
            gfx::fill_round(s, r, 11.0, p.popover_bg);
            gfx::stroke_round(s, r, 11.0, alpha(p.warn, 0.7), 1.0);
            gfx::text(s, gfx::reduced(r, 11.0, 0.0), &notice, 10.5, p.menu_text, Align::Left);
        }
        self.paint_hud(s, &mut ui, l.hud);
        if let Some(k) = l.keys {
            self.paint_keys(s, k);
        }
        self.paint_input_static(s, &mut ui, l.input_rail);
        self.paint_output_static(s, &mut ui, l.output_rail);
        ui.regions
    }

    /// The live part of the frame: meter rails, the plot (analyzer and graph), and the chrome blit.
    pub(super) fn paint_dynamic(&mut self, s: &mut Scene, meters: bool, plot: bool) -> Vec<Region> {
        let l = self.layout();
        if meters {
            self.paint_meters(s, &l);
        }
        if plot {
            let plot = l.plot;
            if let Some(sh) = self.ctl.clone() {
                super::path_raster::set_solid_clip(gfx::rect(plot), 4.0);
                let source = sh.spectrum_source.load(Ordering::Relaxed);
                gfx::set_curve_clip(plot, 4.0);
                self.analyzer.paint(s, plot, &sh, source, sh.base_sample_rate.load(), sh.display_tilt.load(), crate::settings::spectrum_centre_hz());
                self.graph.rect = plot;
                let snap = sh.graph.read();
                // The graph paints with its own state; the context only reads.
                let mut graph = std::mem::take(&mut self.graph);
                graph.paint(s, &super::actions::ReadCtx { ed: self }, &snap);
                self.graph = graph;
                gfx::clear_curve_clip();
                super::path_raster::clear_solid_clip();
            }
        }
        Vec::new()
    }

    /// Floating chrome over the graph: notice, inspector, popovers, modals and the menu. The caller
    /// bakes it into one premultiplied alpha image.
    #[allow(clippy::too_many_lines)]
    pub(super) fn paint_chrome(&mut self, s: &mut Scene) -> Vec<Region> {
        let values = self.values.clone();
        let mut ui = Ui::new(&values, self.hover, self.pressed.clone());
        let l = self.layout();
        let full: R = (0.0, 0.0, self.width, self.height);
        panels::paint_inspector(self, s, &mut ui, l.inspector);
        if let Some(r) = l.engine_popover {
            paint_engine_popover(s, &mut ui, r);
        }
        if let Some(r) = l.io_popover {
            paint_io_popover(s, &mut ui, r);
        }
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
        ui.regions
    }

    /// One 42-point row: title, version, track colour and instance left; Undo | Redo, A | B, Preset,
    /// MODE and Engine in the centre; monitor, polarity, bypass, window size and settings right.
    fn paint_top_bar(&self, s: &mut Scene, ui: &mut Ui, l: &Layout) {
        let p = ui.p;
        let tb = l.topbar;
        s.fill_rect(gfx::rect(tb), p.bar_top, p.bar_bottom, true);
        gfx::hline(s, tb.1 + tb.3 - 1.0, tb.0, tb.0 + tb.2, p.border_subtle);

        let [title, version, swatch, badge] = self.bar_left();
        // Drawn twice, half a point apart: the bundled face has no bold.
        gfx::text(s, title, "OpenEQ", 16.0, p.bar_text, Align::Left);
        gfx::text(s, (title.0 + 0.5, title.1, title.2, title.3), "OpenEQ", 16.0, p.bar_text, Align::Left);
        gfx::text(s, (version.0, version.1 + 2.5, version.2, version.3), crate::VERSION_LABEL, 8.5, p.bar_text_dim, Align::Left);
        if let Some(col) = self.badge.1 {
            gfx::fill_round(s, swatch, 2.0, C(0xff00_0000 | (col >> 8)));
            gfx::stroke_round(s, swatch, 2.0, alpha(C(0xff000000), 0.5), 0.75);
        }
        let other = self.editing_other();
        let tip = if other { "This window is editing another instance. Click to switch." } else { "Instances in this session, by track name. Choose one to edit it in this window." };
        let name = if gfx::text_width(&self.badge.0, 12.0) > badge.2 - 26.0 { goodlookindri_shell::text::ellipsize(&self.badge.0, 12.0, badge.2 - 26.0) } else { self.badge.0.clone() };
        ui.bar_button(s, badge, &name, other, B_INST, tip);
        caret(s, badge, if other { C(0xffffffff) } else { p.bar_text_dim });

        let mut c = (l.engine_btn.0 - CENTRE_LEAD, l.engine_btn.1, CENTRE_LEAD, l.engine_btn.3);
        let (can_undo, can_redo, slot) = self.sh().map(|sh| {
            let c = sh.controller();
            (c.can_undo(), c.can_redo(), c.ab_slot)
        }).unwrap_or((false, false, 0));
        segmented(s, ui, take_left(&mut c, 92.0), &[("Undo", false, can_undo, B_UNDO, "Undo the last edit (Cmd-Z)"), ("Redo", false, can_redo, B_REDO, "Redo the last undone edit (Cmd-Shift-Z)")]);
        take_left(&mut c, 8.0);
        segmented(s, ui, take_left(&mut c, 56.0), &[("A", slot == 0, true, B_A, "Hear slot A"), ("B", slot == 1, true, B_B, "Hear slot B")]);
        take_left(&mut c, 8.0);
        bar_key(s, ui, take_left(&mut c, 76.0), "Preset", false, p.accent_primary, None, true, B_PRESET, "Factory presets. User files live in the OpenEQ Presets folder.");
        take_left(&mut c, 8.0);
        ui.inline_choice(s, take_left(&mut c, 164.0), g::PROCESSING_MODE, "MODE", false, true, 0, "Zero Latency, Linear Phase, Analog, Mix or Analog ZL");
        let busy = (self.v(g::OVERSAMPLE2X) > 0.5 || self.v(g::ULTRA_PRECISION) > 0.5).then_some(p.accent_primary);
        bar_key(s, ui, l.engine_btn, "Engine", self.engine_open, p.accent_primary, busy, true, B_ENGINE, "DSP engine: oversampling, precision, linear-phase quality, FIR window and offline render. The dot shows 2x or 117-bit is on. Key: E");

        let mut r = gfx::reduced(tb, 12.0, 7.0);
        bar_key(s, ui, take_right(&mut r, 62.0), "Settings", self.settings_open, p.accent_primary, None, false, B_SETTINGS, "Global settings: wheel direction, knob speed, floating controller, refresh rate, favourites.");
        take_right(&mut r, 6.0);
        bar_key(s, ui, take_right(&mut r, 44.0), if self.full { "Win" } else { "Full" }, false, p.accent_primary, None, false, B_FULL, "Fill the display, or return to the previous size. Hosts may not allow plugin windows to resize.");
        take_right(&mut r, 6.0);
        ui.toggle(s, take_right(&mut r, 62.0), g::BYPASS, "BYPASS", p.danger, true, "Bypass the whole plugin");
        take_right(&mut r, 6.0);
        ui.toggle(s, take_right(&mut r, 30.0), g::POLARITY, "\u{00D8}", p.accent_primary, true, "Invert wet output polarity");
        take_right(&mut r, 6.0);
        let mode = self.sh().map(|sh| sh.monitor_mode.load(Ordering::Relaxed)).unwrap_or(0);
        bar_key(s, ui, take_right(&mut r, 48.0), &format!("MON {}", graph::monitor_label(mode)), mode != 0, p.warn, None, false, B_MONITOR, "Monitor: LR, left, right, mid or side. Temporary, not saved.");
    }

    /// The graph's keys, in one strip at its top right.
    fn paint_hud(&self, s: &mut Scene, ui: &mut Ui, hud: R) {
        const SOURCES: [&str; 6] = ["POST", "PRE", "SIDE", "WATER", "SPECTRO", "SPEC 3D"];
        let p = ui.p;
        let mut h = hud;
        let strip = take_right(&mut h, 72.0 + 54.0 + 42.0 + 48.0 + 46.0 + 4.0 * 4.0 + 6.0);
        gfx::fill_round(s, strip, 6.0, p.popover_bg);
        gfx::stroke_round(s, strip, 6.0, p.border_subtle, 1.0);
        let mut k = gfx::reduced(strip, 3.0, 2.0);
        let source = self.sh().map(|sh| sh.spectrum_source.load(Ordering::Relaxed)).unwrap_or(0);
        let acc = p.accent_primary;
        bar_key(s, ui, take_left(&mut k, 72.0), SOURCES[source.clamp(0, 5) as usize], false, acc, None, true, B_SOURCE, "Analyzer view: post, pre, external sidechain, 3D waterfall, spectrogram or 3D spectrogram. The wheel steps through them. Not saved.");
        take_left(&mut k, 4.0);
        bar_key(s, ui, take_left(&mut k, 54.0), &format!("\u{00B1}{} dB", graph::range_db() as i32), false, acc, None, false, B_RANGE, "Graph range: 12, 18 or 30 dB. Global, and not saved.");
        take_left(&mut k, 4.0);
        bar_key(s, ui, take_left(&mut k, 42.0), "FFT", false, acc, None, false, B_FFT, "Analyzer resolution, speed and range. Global, and not saved.");
        take_left(&mut k, 4.0);
        bar_key(s, ui, take_left(&mut k, 48.0), "Grab", self.graph.grab_armed, acc, None, false, B_GRAB, "Freeze the spectrum, then drag on empty graph space to place a bell on the nearest peak. The grab is not saved.");
        take_left(&mut k, 4.0);
        bar_key(s, ui, take_left(&mut k, 46.0), "Keys", self.keys_visible, acc, None, false, B_KEYS, "Show a piano keyboard. Click a key to set the selected band's frequency to that note. Key: K");
    }

    fn paint_input_static(&self, s: &mut Scene, ui: &mut Ui, r: R) {
        let p = ui.p;
        let (_, trim) = rail(s, ui, r, "IN", 36.0, B_INPUT_CLEAR, "Click to restart the highest input peak");
        ui.mini_value_pill(s, trim, g::INPUT_GAIN, "TRIM", Kind::Gain, p.output, true, "Input trim (-24 dB to +24 dB). Drag or double-click.");
    }

    fn paint_output_static(&self, s: &mut Scene, ui: &mut Ui, r: R) {
        let p = ui.p;
        let (_, mut foot) = rail(s, ui, r, "OUT", 64.0, B_OUTPUT_CLEAR, "Click to clear the clip light");
        ui.mini_value_pill(s, take_top(&mut foot, 32.0), g::OUTPUT_GAIN, "OUT", Kind::Gain, p.output, true, "Master output gain (-24 dB to +24 dB). Drag or double-click.");
        take_top(&mut foot, 4.0);
        let v = |i: usize| self.v(i);
        let custom = v(g::INPUT_GAIN).abs() > 0.001
            || v(g::OUTPUT_GAIN).abs() > 0.001
            || v(g::AUTO_GAIN) > 0.5
            || (v(g::GAIN_SCALE) - 100.0).abs() > 0.1
            || (v(g::STEREO_WIDTH) - 100.0).abs() > 0.1
            || v(g::OUTPUT_PAN).abs() > 0.1
            || v(g::SIDE_GAIN).abs() > 0.1
            || v(g::DRIVE) > 0.001
            || panels::harmonics_on(v, hp_out(0));
        bar_key(s, ui, foot, "I/O", self.io_open || custom, p.accent_primary, None, false, B_IO, "Master I/O: trim, output, auto gain, scale, width, pan, side, drive and harmonics. Lit while any of them is in use. Key: I");
    }

    fn paint_meters(&self, s: &mut Scene, l: &Layout) {
        let p = theme::get();
        for (rail_rect, foot, meter, maxp, over) in [
            (l.input_rail, 36.0, &self.in_meter, self.sh().map(|sh| sh.input_max_peak.load()).unwrap_or(0.0), false),
            (l.output_rail, 64.0, &self.out_meter, self.sh().map(|sh| sh.meter_max_peak.load()).unwrap_or(0.0), self.sh().is_some_and(|sh| sh.meter_clipped.load(Ordering::Relaxed))),
        ] {
            let m = meter_area(rail_rect, foot);
            meter.paint(s, &p, m, maxp, over);
        }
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
                let x1 = note_x(n as f32 - 0.5);
                let x2 = note_x(n as f32 + 11.5);
                gfx::vline(s, x1.round(), r.1, r.1 + r.3, C(0x3335c6f0));
                let label = format!("C{}", n / 12 - 1);
                if x2 - x1 >= gfx::text_width(&label, 8.5) {
                    gfx::text(s, (x1, r.1 + r.3 - 14.0, x2 - x1, 12.0), &label, 8.5, C(0xff1b2226), Align::Left);
                }
            }
        }
        gfx::hline(s, r.1, r.0, r.0 + r.2, C(0x55000000));
        let _ = brighter;
    }

    /// The logical regions of the dock whose text or meter moves on live audio ticks.
    pub(super) fn chrome_live_rects(&self) -> Vec<R> {
        let l = self.layout();
        let ir = l.inspector;
        let body = panels::inspector_body(ir);
        let mut rects = Vec::new();
        if self.tab == super::Tab::Dyn {
            let hy = if self.inspector_open { ir.1 + panels::BAND_STRIP_H } else { ir.1 };
            rects.push((ir.0 + ir.2 * 0.34, hy, ir.2 * 0.66, panels::HEADER_H));
            if self.inspector_open {
                rects.push((body.0, body.1, body.2, 28.0));
            }
        } else if self.tab == super::Tab::Split && self.inspector_open {
            rects.push((body.0 + body.2 * 0.56, body.1, body.2 * 0.44, body.3));
        } else {
            rects.push((ir.0, ir.1, ir.2, ir.3));
        }
        rects
    }
}

/// A key on the top bar, the graph strip or a rail: lit in `accent`, `dot` for a setting in use and
/// a caret for a key that opens a menu or a popover.
#[allow(clippy::too_many_arguments)]
fn bar_key(s: &mut Scene, ui: &mut Ui, r: R, label: &str, lit: bool, accent: C, dot: Option<C>, caret: bool, id: i32, tip: &str) {
    let room = r.2 - if caret { 26.0 } else { 10.0 };
    let shown = if gfx::text_width(label, 9.5) > room { goodlookindri_shell::text::ellipsize(label, 9.5, room) } else { label.to_string() };
    ui.tab_pill(s, r, &shown, lit, dot, accent, id, tip);
    if !lit && ui.hover.is_some_and(|(x, y)| gfx::inside(r, x, y)) {
        gfx::stroke_round(s, r, 4.0, alpha(accent, 0.6), 1.0);
    }
    if caret {
        self::caret(s, r, if lit { ui.p.text_bright } else { ui.p.text_dim });
    }
}

/// The down caret of a key that opens a menu or a popover (the bundled face has no small triangle).
fn caret(s: &mut Scene, r: R, ink: C) {
    let (x, y) = (r.0 + r.2 - 10.0, r.1 + r.3 * 0.5);
    s.fill_poly(vec![Point::new(x - 3.0, y - 1.5), Point::new(x + 3.0, y - 1.5), Point::new(x, y + 2.0)], ink, ink);
}

/// Keys joined in one control (Undo | Redo, A | B): label, lit, enabled, id and tip of each.
fn segmented(s: &mut Scene, ui: &mut Ui, r: R, keys: &[(&str, bool, bool, i32, &str)]) {
    let p = ui.p;
    gfx::fill_round(s, r, 4.0, p.surface);
    let w = r.2 / keys.len() as f32;
    for (i, &(label, lit, enabled, id, tip)) in keys.iter().enumerate() {
        let k = (r.0 + w * i as f32, r.1, w, r.3);
        let hot = enabled && ui.hover.is_some_and(|(x, y)| gfx::inside(k, x, y));
        if lit || hot {
            gfx::fill_round(s, gfx::reduced(k, 2.0, 2.0), 3.0, alpha(p.accent_primary, if lit { 0.28 } else { 0.12 }));
        }
        if i > 0 {
            gfx::vline(s, k.0, r.1 + 6.0, r.1 + r.3 - 6.0, p.border_subtle);
        }
        let ink = if lit { p.text_bright } else if enabled { p.text_std } else { alpha(p.text_dim, 0.55) };
        gfx::text(s, k, label, 10.0, ink, Align::Centre);
        ui.add_button_region(k, id, tip);
    }
    gfx::stroke_round(s, r, 4.0, p.border_subtle, 1.0);
}

/// The meter part of a slim edge rail.
fn meter_area(r: R, foot: f32) -> R {
    let mut b = r;
    take_top(&mut b, 16.0);
    take_bottom(&mut b, foot);
    let m = gfx::reduced(b, 0.0, 2.0);
    (m.0 + ((m.2 - 26.0) * 0.5).max(0.0), m.1, m.2.min(26.0), m.3)
}

/// A slim edge rail: frame, title (a click clears the peak hold, as does the meter's readout) and
/// the meter between the title and `foot` points of controls. Returns the meter and the foot.
fn rail(s: &mut Scene, ui: &mut Ui, r: R, title: &str, foot: f32, clear: i32, tip: &str) -> (R, R) {
    let p = ui.p;
    gfx::fill_round(s, r, 4.0, p.surface_alt);
    gfx::stroke_ring(s, r, 4.0, p.border_subtle, 1.0);
    let mut b = r;
    let head = take_top(&mut b, 16.0);
    gfx::text(s, head, title, 8.5, p.text_dim, Align::Centre);
    ui.add_button_region(head, clear, tip);
    let foot = gfx::reduced(take_bottom(&mut b, foot), 2.0, 2.0);
    let m = gfx::reduced(b, 0.0, 2.0);
    // The meter's readout and two bars take 26 points; the caller clips its dB scale away.
    let meter = (m.0 + ((m.2 - 26.0) * 0.5).max(0.0), m.1, m.2.min(26.0), m.3);
    ui.add_button_region(Meter::readout_area(meter), clear, tip);
    (meter, foot)
}

/// A popover card. Its first region covers all of it, so no click on it reaches the graph below.
/// Returns the body under the title row.
fn popover(s: &mut Scene, ui: &mut Ui, r: R, title: &str, close: i32) -> R {
    ui.add_button_region(r, B_POPOVER_BG, "");
    let p = ui.p;
    s.shadow_round(gfx::rect(r), 8.0, 12.0, alpha(C(0xff000000), 0.5));
    // Opaque: the themes' popover colour lets the graph's keys show through a little.
    gfx::fill_round(s, r, 8.0, C(p.popover_bg.0 | 0xff00_0000));
    gfx::stroke_round(s, r, 8.0, p.border_strong, 1.0);
    let mut b = gfx::reduced(r, 10.0, 6.0);
    let mut head = take_top(&mut b, 26.0);
    let x = gfx::centred(take_right(&mut head, 26.0), 22.0, 22.0);
    gfx::text(s, head, title, 11.0, p.text_bright, Align::Left);
    let hot = ui.hover.is_some_and(|(hx, hy)| gfx::inside(x, hx, hy));
    if hot {
        gfx::fill_round(s, x, 11.0, alpha(p.text_bright, 0.12));
    }
    gfx::text(s, x, "\u{00D7}", 14.0, if hot { p.text_bright } else { p.text_dim }, Align::Centre);
    ui.add_button_region(x, close, "Close (Esc)");
    take_top(&mut b, 4.0);
    b
}

/// A choice key with its label above it, for the popovers' narrow columns.
fn labelled_choice(s: &mut Scene, ui: &mut Ui, r: R, param: usize, label: &str, tip: &str) {
    gfx::text(s, (r.0 + 2.0, r.1, r.2 - 2.0, 11.0), label, 8.5, ui.p.text_dim, Align::Left);
    ui.inline_choice(s, (r.0, r.1 + 12.0, r.2, r.3 - 12.0), param, "", false, true, 0, tip);
}

fn paint_engine_popover(s: &mut Scene, ui: &mut Ui, r: R) {
    let mut b = popover(s, ui, r, "DSP ENGINE", B_ENGINE);
    let acc = ui.p.accent_primary;
    // Precision and rate: single-row bar (no body below, so no card header divider).
    let c1 = take_top(&mut b, 34.0);
    gfx::panel(s, &ui.p, c1);
    gfx::fill_round(s, (c1.0 + 8.0, c1.1 + (c1.3 - 12.0) * 0.5, 2.5, 12.0), 1.25, super::theme::accent_text(acc, 0.0));
    gfx::fit_text(s, (c1.0 + 16.0, c1.1, (c1.2 - 170.0).max(0.0), c1.3), "PRECISION & RATE", 10.0, 9.0, ui.p.text_bright, Align::Left);
    let mut sw = (c1.0, c1.1 + 4.0, c1.2 - 6.0, c1.3 - 8.0);
    ui.toggle(s, take_right(&mut sw, 60.0), g::ULTRA_PRECISION, "117-BIT", acc, true, "117-bit ultra-high precision: double-double filter state. Costs more CPU. Saved with the session.");
    take_right(&mut sw, 2.0);
    ui.toggle(s, take_right(&mut sw, 92.0), g::OVERSAMPLE2X, "2x OVERSAMPLE", acc, true, "2x oversampling: the processing runs at twice the rate. Reports its latency. Costs more CPU.");
    take_top(&mut b, 6.0);
    let c2 = take_top(&mut b, 72.0);
    ui.card(s, c2, "PHASE & LINEAR PHASE", acc, "");
    let mut row = (c2.0 + 10.0, c2.1 + 32.0, c2.2 - 20.0, 35.0);
    let w = (row.2 - 16.0) / 3.0;
    labelled_choice(s, ui, take_left(&mut row, w), g::LINEAR_PHASE_QUALITY, "QUALITY", "Linear-phase FIR length");
    take_left(&mut row, 8.0);
    labelled_choice(s, ui, take_left(&mut row, w), g::MIX_CROSSOVER, "MIX XOVER", "Mix mode: the frequency where minimum phase hands over to linear phase");
    take_left(&mut row, 8.0);
    labelled_choice(s, ui, row, g::DIGITAL_PLUS, "DIGITAL+", "Digital+ steps: IIR phase refinement");
    take_top(&mut b, 6.0);
    // FIR window and offline render: four choices in two rows, the window tightness beside them.
    ui.card(s, b, "FIR WINDOW & OFFLINE RENDER", acc, "");
    let mut area = (b.0 + 10.0, b.1 + 32.0, b.2 - 20.0, b.3 - 38.0);
    let knob = take_right(&mut area, 84.0);
    take_right(&mut area, 8.0);
    let rh = (area.3 - 6.0) * 0.5;
    let mut top = take_top(&mut area, rh);
    take_top(&mut area, 6.0);
    let mut bottom = area;
    let wide = (top.2 - 8.0) * 0.58;
    labelled_choice(s, ui, take_left(&mut top, wide), g::WINDOW_SHAPE, "WINDOW", "Window shape of the linear-phase FIR");
    take_left(&mut top, 8.0);
    labelled_choice(s, ui, top, g::IMPULSE_PADDING, "PADDING", "Impulse padding of the linear-phase FIR");
    labelled_choice(s, ui, take_left(&mut bottom, wide), g::RENDER_QUALITY, "OFFLINE Q", "Render quality for offline bounces");
    take_left(&mut bottom, 8.0);
    labelled_choice(s, ui, bottom, g::RENDER_OVERSAMPLE, "OFFLINE OS", "Render oversampling for offline bounces");
    ui.compact_knob(s, knob, g::WINDOW_PARAMETER, "TIGHTNESS", Kind::Attenuation, acc, true, "Window tightness of the linear-phase FIR, 0 to 100%");
}

/// Knobs of a popover card in equal cells, a third of the card or less, centred as a group.
fn card_knobs(s: &mut Scene, ui: &mut Ui, card: R, knobs: &[(usize, &str, Kind, C, &str)]) {
    let cw = (card.2 - 20.0) / knobs.len().max(3) as f32;
    let x0 = card.0 + 10.0 + (card.2 - 20.0 - cw * knobs.len() as f32) * 0.5;
    for (i, &(param, label, kind, accent, tip)) in knobs.iter().enumerate() {
        ui.compact_knob(s, (x0 + cw * i as f32, card.1 + 30.0, cw, card.3 - 34.0), param, label, kind, accent, true, tip);
    }
}

fn paint_io_popover(s: &mut Scene, ui: &mut Ui, r: R) {
    let mut b = popover(s, ui, r, "MASTER I/O", B_IO);
    let out = ui.p.output;
    let (width, colour) = (C(0xffa78bfa), panels::HARM);
    let h = (b.3 - 12.0) / 3.0;
    let c = take_top(&mut b, h);
    ui.card(s, c, "LEVEL", out, "");
    ui.toggle(s, (c.0 + c.2 - 92.0, c.1 + 2.0, 84.0, 20.0), g::AUTO_GAIN, "AUTO GAIN", out, true, "Auto gain: compensates the level change of the EQ curve");
    card_knobs(s, ui, c, &[
        (g::INPUT_GAIN, "TRIM", Kind::Gain, out, "Input trim, applied before the EQ and the analyzer (-24 dB to +24 dB)"),
        (g::OUTPUT_GAIN, "OUTPUT", Kind::Gain, C(0xff35c6f0), "Output gain"),
        (g::GAIN_SCALE, "SCALE", Kind::Level, C(0xff38bdf8), "Gain scale: multiplies every band's gain"),
    ]);
    take_top(&mut b, 6.0);
    let c = take_top(&mut b, h);
    ui.card(s, c, "STEREO", width, "");
    card_knobs(s, ui, c, &[
        (g::STEREO_WIDTH, "WIDTH", Kind::Level, width, "Stereo width"),
        (g::OUTPUT_PAN, "PAN", Kind::Pan, C(0xff34d399), "Output balance"),
        (g::SIDE_GAIN, "SIDE", Kind::SideDb, C(0xffec4899), "Side level"),
    ]);
    take_top(&mut b, 6.0);
    ui.card(s, b, "COLOUR", colour, "drive, then harmonics");
    let tips = panels::HARMONICS.map(|n| format!("{} harmonic of the main output, after Drive. Any amount adds latency.", n.to_lowercase()));
    let harmonic = |k: usize| (hp_out(k), panels::HARMONICS[k], Kind::Level, colour, tips[k].as_str());
    let drive = (g::DRIVE, "DRIVE", Kind::Attenuation, colour, "Drive: an odd tanh colour at 16x. Zero is a bypass.");
    card_knobs(s, ui, b, &[drive, harmonic(0), harmonic(1), harmonic(2), harmonic(3)]);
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

#[cfg(test)]
mod tests {
    use super::*;
    use openplugin::dri::goodlookindri::scene::Cmd;

    #[test]
    fn ellipse_band_keeps_only_the_circle_intersection_in_the_band() {
        let mut s = Scene::new();
        ellipse_band(&mut s, 750.0, 430.0, 500.0, 42.0, 46.0, C(0xff000000));
        let pts = s
            .cmds
            .iter()
            .find_map(|c| match c {
                Cmd::FillPoly { pts, .. } => Some(pts),
                _ => None,
            })
            .expect("band polygon");
        assert!(pts.iter().all(|p| p.y >= 42.0 - 1e-4 && p.y <= 46.0 + 1e-4));
        for p in pts {
            let dx = p.x - 750.0;
            let dy = p.y - 430.0;
            assert!((dx * dx + dy * dy).sqrt() <= 500.0 + 1e-2, "{p:?} outside circle");
        }
        // The widest row is near y = 46, where the chord half-width is sqrt(500^2 - 384^2).
        let widest = pts.iter().map(|p| (p.x - 750.0).abs()).fold(0.0f32, f32::max);
        let expected = (500.0f32 * 500.0 - 384.0f32 * 384.0).sqrt();
        assert!((widest - expected).abs() < 1.0, "half width {widest}, expected {expected}");
    }

    #[test]
    fn piano_key_octave_labels_are_never_truncated() {
        let mut ed = OpenEqEditor::new(openplugin::core::editor::EditorHost::detached());
        ed.width = 1100.0;
        ed.height = 640.0;
        ed.keys_visible = true;
        let r = ed.layout().keys.expect("keys");
        let mut s = Scene::new();
        ed.paint_keys(&mut s, r);
        let labels: Vec<(&str, f32)> = s
            .cmds
            .iter()
            .filter_map(|c| match c {
                Cmd::Text { text, size, .. } => Some((text.as_str(), *size)),
                _ => None,
            })
            .collect();
        assert!(labels.iter().any(|(t, _)| t.starts_with('C')));
        for (label, size) in labels {
            assert!(size >= 8.0, "octave label {label:?} drawn at {size} pt");
            assert!(!label.contains("..."), "octave label truncated: {label:?}");
        }
    }

    #[test]
    fn chassis_rect_matches_the_full_window_gradient_edges() {
        let (top, bottom) = (C(0xff161b21), C(0xff0e1217));
        let mut s = Scene::new();
        chassis_rect(&mut s, 0.0, 100.0, 50.0, 200.0, top, bottom, 860.0);
        match &s.cmds[0] {
            Cmd::FillRect { rect, top: ct, bottom: cb, vertical } => {
                assert!(*vertical);
                assert_eq!((rect.y, rect.h), (100.0, 200.0));
                assert_eq!(*ct, theme::lerp(top, bottom, 100.0 / 860.0));
                assert_eq!(*cb, theme::lerp(top, bottom, 300.0 / 860.0));
            }
            other => panic!("unexpected command {other:?}"),
        }
    }

    /// Every page at each window size and theme, with five live bands: no text under 8 pt, none cut
    /// by its clip, and no seen text on a ring or on another seen text. Text under a later opaque
    /// panel is not seen. A Settings row past the sheet's scroll list is cut at its bottom edge by
    /// design, so that edge is not checked.
    #[test]
    fn text_is_whole_apart_and_readable() {
        use crate::editor::{DynView, Tab};
        use crate::params::{band as bk, bp, hp, NUM_HARMONICS};
        use goodlookindri_shell::text;
        use openplugin::core::{Editor, EditorHost};
        use openplugin::prelude::Plugin;
        // Settings rows that open a file dialog end in "...", which is their label, not a cut.
        const DIALOGS: [&str; 2] = ["Save current colours as a theme file...", "Load theme file (.opeq_theme)..."];
        // Command index, box, text, size and the clip it is drawn in.
        type Text = (usize, [f32; 4], String, f32, Option<[f32; 4]>);
        type Page = fn(&mut OpenEqEditor);
        let mut plugin = crate::OpenEQ::default();
        plugin.prepare(48_000.0, 512, 2);
        for (i, freq, gain) in [(0usize, 80.0, 4.0), (1, 250.0, -3.0), (2, 1000.0, 3.0), (3, 3200.0, -2.5), (4, 8000.0, 2.0)] {
            plugin.set_param_index(bp(i, bk::ACTIVE), 1.0);
            plugin.set_param_index(bp(i, bk::SHOWN), 1.0);
            plugin.set_param_index(bp(i, bk::FREQ), freq);
            plugin.set_param_index(bp(i, bk::GAIN), gain);
        }
        // The longest readouts, and every sign that harmonics are on.
        for k in 0..NUM_HARMONICS {
            plugin.set_param_index(hp(0, k), 100.0);
            plugin.set_param_index(hp_out(k), 100.0);
        }
        for block in 0..40 {
            let mut l: Vec<f32> = (0..512)
                .map(|i| {
                    let t = (block * 512 + i) as f32;
                    0.2 * (t * 0.05).sin() + 0.1 * (t * 0.31).sin()
                })
                .collect();
            let mut r = l.clone();
            let mut io: [&mut [f32]; 2] = [&mut l, &mut r];
            plugin.process(&mut io, 512);
        }
        let pages: [(&str, Page); 12] = [
            ("EQ", |_| {}),
            ("DYN", |e| (e.tab, e.dyn_view) = (Tab::Dyn, DynView::Main)),
            ("DETECTOR", |e| (e.tab, e.dyn_view) = (Tab::Dyn, DynView::Detector)),
            ("SPLIT", |e| e.tab = Tab::Split),
            ("SPEC", |e| e.tab = Tab::Spec),
            ("LIST", |e| e.tab = Tab::List),
            ("HARMONICS", |e| e.tab = Tab::Harm),
            ("HARMONICS CLOSED", |e| (e.tab, e.inspector_open) = (Tab::Harm, false)),
            ("ENGINE", |e| e.engine_open = true),
            ("I/O", |e| e.io_open = true),
            ("SETTINGS", |e| e.settings_open = true),
            ("KEYS", |e| (e.inspector_open, e.keys_visible) = (false, true)),
        ];
        let mut bad = Vec::new();
        for (w, h) in [(1100.0, 640.0), (1500.0, 860.0), (1900.0, 1200.0)] {
            let mut ed = OpenEqEditor::new(EditorHost::detached());
            ed.bind(plugin.editor_state());
            (ed.width, ed.height) = (w, h);
            for idx in 0..3 {
                theme::apply(idx);
                for (name, page) in pages {
                    (ed.tab, ed.dyn_view, ed.inspector_open, ed.keys_visible, ed.engine_open, ed.io_open, ed.settings_open) = (Tab::Eq, DynView::Main, true, false, false, false, false);
                    page(&mut ed);
                    for _ in 0..5 {
                        ed.tick(1.0 / 30.0);
                    }
                    let mut s = Scene::new();
                    ed.paint(&mut s);
                    let key = format!("{name} {w}x{h} theme {idx}");
                    let mut clips: Vec<[f32; 4]> = Vec::new();
                    let mut texts: Vec<Text> = Vec::new();
                    // Command index, centre, radius, half the stroke width and the sweep of every arc drawn.
                    let mut rings: Vec<(usize, f32, f32, f32, f32, f32, f32)> = Vec::new();
                    // Nearly opaque panels (the Settings scrim is 95%) by command index: what was drawn before one is hidden under it.
                    let mut covers: Vec<(usize, [f32; 4])> = Vec::new();
                    for (n, c) in s.cmds.iter().enumerate() {
                        match c {
                            Cmd::StrokeArc { center, radius, width, from, to, .. } => rings.push((n, center.x, center.y, *radius, width * 0.5, *from, *to)),
                            Cmd::ClipRound { rect, .. } => clips.push([rect.x, rect.y, rect.x + rect.w, rect.y + rect.h]),
                            Cmd::PopClip => {
                                clips.pop();
                            }
                            Cmd::FillRect { rect, top, bottom, .. } | Cmd::FillRoundRect { rect, top, bottom, .. } if top.alpha_f() >= 0.9 && bottom.alpha_f() >= 0.9 => {
                                covers.push((n, [rect.x, rect.y, rect.x + rect.w, rect.y + rect.h]));
                            }
                            Cmd::Text { at, text: t, size, center, .. } => {
                                let tw = text::width(t, *size);
                                let x0 = if *center { at.x - tw * 0.5 } else { at.x };
                                let (y0, y1) = (at.y - size * 0.36, at.y + size * 0.36);
                                let cl = clips.iter().fold(None::<[f32; 4]>, |a, k| Some(a.map_or(*k, |a| [a[0].max(k[0]), a[1].max(k[1]), a[2].min(k[2]), a[3].min(k[3])])));
                                if let Some(cl) = cl {
                                    let past_list = !ed.settings_open && y1 > cl[3] + 0.5;
                                    if x0 < cl[0] - 0.5 || x0 + tw > cl[2] + 0.5 || y0 < cl[1] - 0.5 || past_list {
                                        bad.push(format!("CLIPPED {key}: {t:?} size {size} at ({:.0},{:.0}) w {tw:.0} clip {cl:?}", at.x, at.y));
                                    }
                                }
                                if *size < 8.0 {
                                    bad.push(format!("SMALL {key}: {t:?} size {size}"));
                                }
                                if t.contains('…') || (t.contains("...") && !DIALOGS.contains(&t.as_str())) {
                                    bad.push(format!("TRUNCATED {key}: {t:?} size {size} at ({:.0},{:.0})", at.x, at.y));
                                }
                                texts.push((n, [x0, y0, x0 + tw, y1], t.clone(), *size, cl));
                            }
                            _ => {}
                        }
                    }
                    let inside = |r: [f32; 4], p: (f32, f32)| p.0 >= r[0] && p.0 <= r[2] && p.1 >= r[1] && p.1 <= r[3];
                    // A point of a text is seen unless its clip cuts it off or a later opaque panel covers it.
                    let hidden = |n: usize, p: (f32, f32)| covers.iter().any(|&(k, r)| k > n && inside(r, p));
                    let seen = |t: &Text, p: (f32, f32)| t.4.is_none_or(|c| inside(c, p)) && !hidden(t.0, p);
                    let grid = |b: [f32; 4]| (0..=8).flat_map(move |i| (0..=4).map(move |j| (b[0] + (b[2] - b[0]) * i as f32 / 8.0, b[1] + (b[3] - b[1]) * j as f32 / 4.0)));
                    // Text on a ring: a seen point of the text box within the stroke (plus 1 pt) and inside the sweep.
                    let tau = std::f32::consts::TAU;
                    for t in texts.iter().filter(|t| !t.2.trim().is_empty()) {
                        // shortcut: arcs are not cut by their ClipRound, so a clipped-away arc can flag text, upgrade when a page clips an arc.
                        let hit = rings.iter().any(|&(rn, cx, cy, r, hw, from, to)| {
                            grid(t.1).any(|p| {
                                let d = ((p.0 - cx).powi(2) + (p.1 - cy).powi(2)).sqrt();
                                let a = (p.1 - cy).atan2(p.0 - cx);
                                let (lo, hi) = (from.min(to), from.max(to));
                                let swept = hi - lo >= tau - 1e-3 || (0..3).any(|k| {
                                    let a = a + (k as f32 - 1.0) * tau;
                                    a >= lo && a <= hi
                                });
                                seen(t, p) && !hidden(rn, p) && (d - r).abs() <= hw + 1.0 && swept
                            })
                        });
                        if hit {
                            bad.push(format!("ON RING {key}: {:?} size {} at ({:.0},{:.0})", t.2, t.3, t.1[0], t.1[1]));
                        }
                    }
                    for (n, a) in texts.iter().enumerate() {
                        for b in &texts[n + 1..] {
                            let i = [a.1[0].max(b.1[0]), a.1[1].max(b.1[1]), a.1[2].min(b.1[2]), a.1[3].min(b.1[3])];
                            if i[0] < i[2] - 0.5 && i[1] < i[3] - 0.5 && a.2 != b.2 && !a.2.trim().is_empty() && !b.2.trim().is_empty() && grid(i).any(|p| seen(a, p) && seen(b, p)) {
                                bad.push(format!("OVERLAP {key}: {:?} ({}) and {:?} ({})", a.2, a.3, b.2, b.3));
                            }
                        }
                    }
                }
            }
        }
        theme::apply(0);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}
