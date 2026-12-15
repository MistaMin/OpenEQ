//! The editor's controls (RotaryKnob, SmallToggle, CycleButton, SectionPanel and LevelMeter in the
//! first editor), drawn flat in the theme's palette, and the hit regions the editor dispatches mouse
//! actions to. Painting registers each control's region, so a frame's layout is also its hit map.

use super::fmt;
use super::gfx::{self, Align, R};
use super::theme::{self, alpha, brighter, darker, lerp, Palette};
use crate::params::PARAMS;
use openplugin::dri::goodlookindri::color::Color as C;
use openplugin::dri::goodlookindri::scene::{Point, Scene};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Frequency,
    Gain,
    Q,
    Level,
    TimeMs,
    SideDb,
    Pan,
    Slope,
    Attenuation,
    Ratio,
    WholeDb,
    Db,
    /// Suppressor attack: 0..1 to 1 ms .. 500 ms.
    SpecAttack,
    /// Suppressor release: 0..1 to 20 ms .. 2 s.
    SpecRelease,
    /// Suppressor width in octaves, ALL at the top.
    SpecWidth,
    /// Suppressor focus: signed percent.
    Focus,
}

fn spec_time(seconds: f32) -> String {
    if seconds >= 1.0 {
        format!("{:.1} s", seconds)
    } else {
        format!("{} ms", fmt::round_to_int(seconds * 1000.0))
    }
}

pub fn format(kind: Kind, v: f32) -> String {
    match kind {
        Kind::Frequency => fmt::frequency(v),
        Kind::Gain | Kind::Db => fmt::gain_db(v),
        Kind::Q => fmt::q_factor(v),
        Kind::Level => fmt::percent(v),
        Kind::TimeMs => fmt::time_ms(v),
        Kind::SideDb => fmt::side_db(v),
        Kind::Pan => fmt::pan(v),
        Kind::Slope => fmt::slope(v),
        Kind::Attenuation => fmt::percent(v * 100.0),
        Kind::Ratio => fmt::ratio(v),
        Kind::WholeDb => format!("{} dB", fmt::round_to_int(v)),
        Kind::SpecAttack => spec_time(0.001 * 500f32.powf(v)),
        Kind::SpecRelease => spec_time(0.02 * 100f32.powf(v)),
        Kind::SpecWidth => {
            if v >= 9.95 {
                "ALL".into()
            } else {
                format!("{:.1} oct", v)
            }
        }
        Kind::Focus => format!("{}{}%", if v > 0.005 { "+" } else { "" }, fmt::round_to_int(v * 100.0)),
    }
}

/// applyTypedValue: the knob's typed entry rules.
pub fn parse(kind: Kind, text: &str) -> Option<f32> {
    let digits = text.chars().any(|c| c.is_ascii_digit());
    match kind {
        Kind::Frequency => fmt::parse_frequency(text),
        Kind::Gain => fmt::parse_gain_db(text),
        Kind::Slope => {
            if !digits {
                return None;
            }
            let v = fmt::float_value(text);
            Some(if v > 1.0 { fmt::slope_norm_for_label_db(v) } else { v })
        }
        Kind::Attenuation => {
            if !digits {
                return None;
            }
            let v = fmt::float_value(text);
            Some(if v > 1.0 || text.contains('%') { v * 0.01 } else { v })
        }
        _ => digits.then(|| fmt::float_value(text)),
    }
}

/// The per-control speed settings: frequency 0, gain 1, Q 2.
pub fn speed_control(kind: Kind) -> i32 {
    match kind {
        Kind::Frequency => 0,
        Kind::Gain => 1,
        Kind::Q => 2,
        _ => -1,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    Knob { param: usize, kind: Kind, label: String },
    Toggle { param: usize },
    /// A toggle whose click the editor handles itself.
    Action(i32),
    /// A choice key: opens the choice menu of `param` (`grouped` for the filter-type families).
    Cycle { param: usize, grouped: bool, tag: i32 },
    Button(i32),
}

#[derive(Clone, Debug)]
pub struct Region {
    pub rect: R,
    pub hit: Hit,
    pub enabled: bool,
    pub tip: String,
}

const WHITE: C = C(0xffffffff);

/// Points on a circle from angle `a0` to `a1` (radians, clockwise from 12 o'clock), into `out`.
fn arc_into(cx: f32, cy: f32, r: f32, a0: f32, a1: f32, out: &mut Vec<Point>) {
    let n = (((a1 - a0).abs() / 0.12).ceil() as usize).max(2);
    out.clear();
    for k in 0..=n {
        let a = a0 + (a1 - a0) * k as f32 / n as f32;
        out.push(Point::new(cx + a.sin() * r, cy - a.cos() * r));
    }
}

/// What a frame needs to draw controls: the palette, the parameter values and the pointer.
pub struct Ui<'a> {
    pub p: Palette,
    pub values: &'a [f32],
    pub regions: Vec<Region>,
    pub hover: Option<(f32, f32)>,
    pub pressed: Option<Hit>,
    arc: Vec<Point>,
}

impl<'a> Ui<'a> {
    pub fn new(values: &'a [f32], hover: Option<(f32, f32)>, pressed: Option<Hit>) -> Self {
        Self { p: theme::get(), values, regions: Vec::new(), hover, pressed, arc: Vec::with_capacity(48) }
    }

    fn hot(&self, r: R) -> bool {
        self.hover.is_some_and(|(x, y)| gfx::inside(r, x, y))
    }

    /// The knob of `param` is being dragged.
    fn turning(&self, param: usize) -> bool {
        matches!(&self.pressed, Some(Hit::Knob { param: q, .. }) if *q == param)
    }

    /// Hover feedback: toward white on the dark themes, toward black on the light one.
    fn lift(&self, c: C, amount: f32) -> C {
        if self.p.light {
            darker(c, amount)
        } else {
            brighter(c, amount)
        }
    }

    /// An accent as small text: `accent_text`, deepened once more on the light theme, where that alone reads faint.
    fn accent_ink(&self, accent: C) -> C {
        let ink = theme::accent_text(accent, 0.1);
        if self.p.light {
            darker(ink, 0.35)
        } else {
            ink
        }
    }

    fn add(&mut self, rect: R, hit: Hit, enabled: bool, tip: &str) {
        self.regions.push(Region { rect, hit, enabled, tip: tip.to_string() });
    }

    /// A rotary knob in a cell: title on top, the arc dial, the value pill below.
    #[allow(clippy::too_many_arguments)]
    pub fn knob(&mut self, s: &mut Scene, cell: R, param: usize, label: &str, kind: Kind, accent: C, enabled: bool, tip: &str) {
        self.dial(s, cell, param, label, kind, accent, enabled, tip, (13.0, 10.0, 16.0, 10.5));
    }

    /// `knob` with a smaller title and value pill, for tight cells.
    #[allow(clippy::too_many_arguments)]
    pub fn compact_knob(&mut self, s: &mut Scene, cell: R, param: usize, label: &str, kind: Kind, accent: C, enabled: bool, tip: &str) {
        self.dial(s, cell, param, label, kind, accent, enabled, tip, (12.0, 9.0, 14.0, 9.5));
    }

    /// The knob of both sizes. `metrics`: title row height, title size, value pill height, value size.
    #[allow(clippy::too_many_arguments)]
    fn dial(&mut self, s: &mut Scene, cell: R, param: usize, label: &str, kind: Kind, accent: C, enabled: bool, tip: &str, metrics: (f32, f32, f32, f32)) {
        let (title_h, title_px, pill_h, value_px) = metrics;
        let v = self.values.get(param).copied().unwrap_or(0.0);
        let info = &PARAMS[param];
        let prop = info.to_normalized(v).clamp(0.0, 1.0);
        let hot = enabled && (self.hot(cell) || self.turning(param));
        let acc = if enabled { theme::accent_text(accent, 0.1) } else { alpha(self.p.text_dim, 0.6) };
        let mut b = cell;
        let title = gfx::take_top(&mut b, title_h);
        let value_area = gfx::take_bottom(&mut b, pill_h + 2.0);
        gfx::fit_text(s, title, label, title_px, 8.0, if enabled { self.p.label } else { self.p.text_dim }, Align::Centre);
        let area = gfx::reduced(b, 0.0, 2.0);
        let r = area.2.min(area.3) * 0.5;
        if r >= 6.0 {
            let (cx, cy) = (area.0 + area.2 * 0.5, area.1 + area.3 * 0.5);
            let (start, end) = (std::f32::consts::PI * 1.25, std::f32::consts::PI * 2.75);
            let angle = start + prop * (end - start);
            let bipolar = info.min < 0.0 && (info.min + info.max).abs() < 1.0e-6;
            let origin = if bipolar { start + info.to_normalized(0.0) * (end - start) } else { start };
            let ring_w = (r * 0.16).clamp(2.5, 5.0);
            let ring_r = r - ring_w * 0.5 - 1.0;
            // The track is a well with a hairline edge; the value arc fills it.
            arc_into(cx, cy, ring_r, start, end, &mut self.arc);
            gfx::polyline(s, &self.arc, self.p.border_subtle, ring_w + 2.0);
            gfx::polyline(s, &self.arc, self.p.well_fill, ring_w);
            if (angle - origin).abs() > 0.01 {
                arc_into(cx, cy, ring_r, origin.min(angle), origin.max(angle), &mut self.arc);
                if enabled && !self.p.light {
                    gfx::polyline(s, &self.arc, alpha(acc, if hot { 0.22 } else { 0.12 }), ring_w + 4.0);
                }
                gfx::polyline(s, &self.arc, acc, ring_w);
            }
            if bipolar {
                let (inner, outer) = (ring_r - ring_w * 0.5 - 1.0, ring_r + ring_w * 0.5 + 2.0);
                gfx::line(s, cx + origin.sin() * inner, cy - origin.cos() * inner, cx + origin.sin() * outer, cy - origin.cos() * outer, self.p.text_dim, 1.0);
            }
            let face_r = ring_r - ring_w * 0.5 - 3.0;
            if face_r > 3.0 {
                s.fill_ellipse(gfx::rect(gfx::circle_r(cx, cy, face_r)), self.p.body_hi, self.p.body_lo);
                gfx::stroke_ellipse(s, gfx::circle_r(cx, cy, face_r - 0.5), if hot { acc } else { self.p.border_strong }, 1.0);
                let (p1, p2) = (face_r * 0.42, face_r * 0.84);
                let ink = if enabled { self.p.pointer } else { self.p.knob_text_inactive };
                gfx::line(s, cx + angle.sin() * p1, cy - angle.cos() * p1, cx + angle.sin() * p2, cy - angle.cos() * p2, ink, (face_r * 0.13).clamp(1.5, 2.5));
            }
        }
        let ro = gfx::centred(value_area, (value_area.2 - 2.0).clamp(24.0, 76.0), pill_h);
        gfx::plate(s, ro, pill_h * 0.5, self.p.readout_fill, if hot { acc } else { self.p.readout_edge }, 1.0);
        gfx::fit_text(s, gfx::reduced(ro, 5.0, 0.0), &format(kind, v), value_px, 8.0, if enabled { self.p.readout_text } else { self.p.readout_text_dim }, Align::Centre);
        self.add(cell, Hit::Knob { param, kind, label: label.to_string() }, enabled, tip);
    }

    /// A pill toggle (SmallToggle): a soft accent fill and a crisp accent edge when on.
    #[allow(clippy::too_many_arguments)]
    pub fn pill(&mut self, s: &mut Scene, r: R, label: &str, on: bool, accent: C, enabled: bool, hit: Hit, tip: &str) {
        let b = gfx::centred(r, r.2 - 6.0, (r.3 - 4.0).min(34.0));
        let hot = enabled && self.hot(r);
        let (fill, edge, ink) = if on && enabled {
            (lerp(self.p.surface, accent, if hot { 0.38 } else { 0.30 }), theme::accent_text(accent, 0.0), self.p.text_bright)
        } else if enabled {
            (if hot { self.lift(self.p.surface, 0.08) } else { self.p.surface }, if hot { self.p.border_strong } else { self.p.border_subtle }, self.p.text_std)
        } else {
            (self.p.button_inactive_top, self.p.border_subtle, self.p.button_text_inactive)
        };
        gfx::plate(s, b, 4.0, fill, edge, 1.0);
        gfx::fit_text(s, gfx::reduced(b, 3.0, 0.0), label, 10.0, 8.0, ink, Align::Centre);
        self.add(r, hit, enabled, tip);
    }

    pub fn toggle(&mut self, s: &mut Scene, r: R, param: usize, label: &str, accent: C, enabled: bool, tip: &str) {
        let on = self.values.get(param).copied().unwrap_or(0.0) > 0.5;
        self.pill(s, r, label, on, accent, enabled, Hit::Toggle { param }, tip);
    }

    /// A choice key: label (as wide as its text), the current choice and a caret.
    #[allow(clippy::too_many_arguments)]
    pub fn inline_choice(&mut self, s: &mut Scene, r: R, param: usize, label: &str, grouped: bool, enabled: bool, tag: i32, tip: &str) {
        self.choice(s, r, param, label, None, grouped, enabled, tag, tip);
    }

    /// The choice key: label, the current choice and a caret. `label_w`: the label's width, measured when `None`.
    #[allow(clippy::too_many_arguments)]
    fn choice(&mut self, s: &mut Scene, r: R, param: usize, label: &str, label_w: Option<f32>, grouped: bool, enabled: bool, tag: i32, tip: &str) {
        let v = self.values.get(param).copied().unwrap_or(0.0);
        let text = PARAMS[param].choices.get(v as usize).copied().unwrap_or("");
        let mut b = r;
        if !label.is_empty() {
            let lr = gfx::take_left(&mut b, label_w.unwrap_or_else(|| gfx::text_width(label, 9.5) + 6.0));
            gfx::fit_text(s, (lr.0, lr.1, lr.2 - 4.0, lr.3), label, 9.5, 8.0, self.p.text_dim, Align::Left);
        }
        let k = gfx::reduced(b, 1.5, 1.5);
        let hot = enabled && self.hot(k);
        gfx::plate(s, k, 4.0, self.p.surface, if hot { self.p.border_strong } else { self.p.border_subtle }, 1.0);
        gfx::fit_text(s, (k.0 + 8.0, k.1, k.2 - 24.0, k.3), text, 10.0, 8.0, if enabled { self.p.text_bright } else { self.p.button_text_inactive }, Align::Left);
        let (cx, cy) = (r.0 + r.2 - 10.0, k.1 + k.3 * 0.5);
        let caret = if !enabled { self.p.button_text_inactive } else if hot { self.p.text_bright } else { self.p.text_dim };
        s.fill_poly(vec![Point::new(cx - 3.0, cy - 1.5), Point::new(cx + 3.0, cy - 1.5), Point::new(cx, cy + 2.0)], caret, caret);
        self.add(k, Hit::Cycle { param, grouped, tag }, enabled, tip);
    }

    /// A text key on the graph or a panel (juce::TextButton).
    pub fn button(&mut self, s: &mut Scene, r: R, label: &str, on: bool, id: i32, tip: &str) {
        let back = if self.hot(r) { self.lift(self.p.surface, 0.08) } else { self.p.surface };
        gfx::key(s, r, label, on, back, self.p.bar_key_on, self.p.text_bright, WHITE);
        self.add(r, Hit::Button(id), true, tip);
    }

    /// A key on the top bar, in the theme's bar colours.
    pub fn bar_button(&mut self, s: &mut Scene, r: R, label: &str, on: bool, id: i32, tip: &str) {
        let back = if self.hot(r) { self.lift(self.p.bar_key, 0.08) } else { self.p.bar_key };
        gfx::key(s, r, label, on, back, self.p.bar_key_on, self.p.bar_key_text, WHITE);
        self.add(r, Hit::Button(id), true, tip);
    }

    /// A section card (SectionPanel): a 24px header with an accent bar, the title and an optional badge.
    pub fn section(&mut self, s: &mut Scene, r: R, title: &str, accent: C, sub: &str) {
        gfx::panel(s, &self.p, r);
        gfx::fill_round(s, (r.0 + 8.0, r.1 + 6.0, 2.5, 12.0), 1.25, theme::accent_text(accent, 0.0));
        let title = title.to_uppercase();
        let tw = gfx::text_width(&title, 10.0).min(r.2 - 24.0);
        gfx::fit_text(s, (r.0 + 16.0, r.1, tw, 24.0), &title, 10.0, 10.0, self.p.text_bright, Align::Left);
        let room = r.2 - tw - 32.0;
        if !sub.is_empty() && room > 24.0 {
            let badge = (r.0 + 24.0 + tw, r.1 + 5.0, (gfx::text_width(sub, 8.5) + 12.0).min(room), 14.0);
            gfx::fill_round(s, badge, 7.0, alpha(accent, 0.16));
            gfx::fit_text(s, gfx::reduced(badge, 6.0, 0.0), sub, 8.5, 8.0, self.accent_ink(accent), Align::Centre);
        }
        gfx::hline(s, (r.1 + 24.0).round(), r.0 + 1.0, r.0 + r.2 - 1.0, self.p.border_subtle);
    }

    pub fn card(&mut self, s: &mut Scene, r: R, title: &str, accent: C, badge: &str) {
        self.section(s, r, title, accent, badge);
    }

    /// A value on a slim rail: a micro label over the value, with a knob's drag, wheel and typed entry.
    #[allow(clippy::too_many_arguments)]
    pub fn mini_value_pill(&mut self, s: &mut Scene, r: R, param: usize, label: &str, kind: Kind, accent: C, enabled: bool, tip: &str) {
        let value = format(kind, self.values.get(param).copied().unwrap_or(0.0));
        let hot = enabled && (self.hot(r) || self.turning(param));
        // Lit while the value reads differently from the default.
        let changed = enabled && value != format(kind, PARAMS[param].default);
        gfx::plate(s, r, 4.0, self.p.surface, if changed || hot { theme::accent_text(accent, 0.1) } else { self.p.border_subtle }, 1.0);
        let lh = ((r.3 - 4.0) * 0.4).round();
        gfx::fit_text(s, (r.0 + 2.0, r.1 + 2.0, r.2 - 4.0, lh), &label.to_uppercase(), 8.0, 8.0, self.p.text_dim, Align::Centre);
        let value_ink = if !enabled {
            self.p.readout_text_dim
        } else if changed {
            self.accent_ink(accent)
        } else {
            self.p.readout_text
        };
        gfx::fit_text(s, (r.0 + 2.0, r.1 + 2.0 + lh, r.2 - 4.0, r.3 - 4.0 - lh), &value, 9.0, 8.0, value_ink, Align::Centre);
        self.add(r, Hit::Knob { param, kind, label: label.to_string() }, enabled, tip);
    }

    /// A dock tab. `dot` marks a tab whose feature is in use.
    #[allow(clippy::too_many_arguments)]
    pub fn tab_pill(&mut self, s: &mut Scene, r: R, label: &str, active: bool, dot: Option<C>, accent: C, id: i32, tip: &str) {
        let (fill, edge, ink) = if active {
            (alpha(accent, 0.22), alpha(theme::accent_text(accent, 0.0), 0.75), self.p.text_bright)
        } else if self.hot(r) {
            (self.p.surface, self.p.border_strong, self.p.text_bright)
        } else {
            (self.p.surface_alt, self.p.border_subtle, self.p.text_std)
        };
        gfx::plate(s, r, 4.0, fill, edge, 1.0);
        // The dot and the label are centred as one group, so the label never runs under the dot.
        let lead = if dot.is_some() { 9.0 } else { 0.0 };
        let tw = gfx::text_width(label, 10.0).min(r.2 - 8.0 - lead);
        let x = r.0 + (r.2 - lead - tw) * 0.5;
        if let Some(dc) = dot {
            let cy = r.1 + r.3 * 0.5;
            gfx::ellipse(s, gfx::circle_r(x + 2.5, cy, 4.5), alpha(dc, 0.28));
            gfx::ellipse(s, gfx::circle_r(x + 2.5, cy, 2.5), dc);
        }
        gfx::fit_text(s, (x + lead, r.1, tw, r.3), label, 10.0, 8.0, ink, Align::Left);
        self.add(r, Hit::Button(id), true, tip);
    }

    /// A band on the quick strip: its colour, number and a short label, with D and S pips for dynamics and split.
    #[allow(clippy::too_many_arguments)]
    pub fn band_chip(&mut self, s: &mut Scene, r: R, num: usize, label: &str, band_col: C, active: bool, selected: bool, has_dyn: bool, has_split: bool, id: i32, tip: &str) {
        let hot = self.hot(r);
        if selected {
            gfx::plate(s, r, 4.0, lerp(self.p.surface, band_col, 0.18), theme::accent_text(band_col, 0.0), 1.4);
        } else {
            gfx::plate(s, r, 4.0, if hot { self.lift(self.p.surface, 0.08) } else { self.p.surface }, if hot { self.p.border_strong } else { self.p.border_subtle }, 1.0);
        }
        // An inactive band keeps its place on the strip, dimmed.
        let dim = if active { 1.0 } else { 0.4 };
        gfx::fill_round(s, (r.0 + 4.0, r.1 + 4.0, 3.0, r.3 - 8.0), 1.5, alpha(band_col, dim));
        // The number first, then the pips, then the label in what is left: a run without room is left out.
        let mut b = (r.0 + 11.0, r.1, (r.2 - 15.0).max(0.0), r.3);
        let number = num.to_string();
        let nw = gfx::text_width(&number, 9.5);
        gfx::fit_text(s, gfx::take_left(&mut b, nw), &number, 9.5, 9.5, if active { self.p.text_bright } else { self.p.text_dim }, Align::Left);
        gfx::take_left(&mut b, 3.0);
        for (on, pip, col) in [(has_split, "S", self.p.split_trans), (has_dyn, "D", self.p.accent_primary)] {
            if on {
                gfx::fit_text(s, gfx::take_right(&mut b, 9.0), pip, 8.0, 8.0, alpha(self.accent_ink(col), dim), Align::Right);
            }
        }
        gfx::fit_text(s, b, label, 9.0, 8.0, if active { self.p.text_std } else { self.p.text_dim }, Align::Left);
        self.add(r, Hit::Button(id), true, tip);
    }
}

/// Peak and RMS meter with a hold line and the highest-peak readout (LevelMeter).
#[derive(Default, Clone, Copy)]
pub struct Meter {
    peak: [f32; 2],
    rms: [f32; 2],
    held: [f32; 2],
    age: [i32; 2],
}

fn g2db(g: f32, floor: f32) -> f32 {
    if g > 0.0 {
        (20.0 * g.log10()).max(floor)
    } else {
        floor
    }
}

impl Meter {
    pub fn update(&mut self, pk: [f32; 2], rms: [f32; 2]) -> bool {
        let before = (self.peak, self.rms, self.held);
        for c in 0..2 {
            self.peak[c] = pk[c].max(self.peak[c] * 0.88);
            self.rms[c] = rms[c].max(self.rms[c] * 0.88);
            if pk[c] >= self.held[c] {
                self.held[c] = pk[c];
                self.age[c] = 0;
            } else {
                self.age[c] += 1;
                if self.age[c] > 45 {
                    self.held[c] *= 0.94;
                }
            }
        }
        before != (self.peak, self.rms, self.held)
    }

    /// What `paint` uses for the bars and the hold line. Levels below the scale clamp to one value,
    /// so two meters with the same key draw the same pixels.
    pub fn display_key(&self) -> [u32; 6] {
        let bar = |g: f32| g2db(g, -60.0).to_bits();
        let hold = |g: f32| {
            let h = g2db(g, -60.0);
            if h > -59.5 { h.to_bits() } else { 0 }
        };
        [bar(self.peak[0]), bar(self.peak[1]), bar(self.rms[0]), bar(self.rms[1]), hold(self.held[0]), hold(self.held[1])]
    }

    pub fn readout_area(b: R) -> R {
        (b.0, b.1, b.2, 16.0)
    }

    /// Under 42 wide (a slim rail) the two bars are centred with the scale marked across them;
    /// wider, the scale and its numbers stand at their side.
    pub fn paint(&self, s: &mut Scene, p: &Palette, b: R, max_peak: f32, over: bool) {
        let mut mb = b;
        let ro = gfx::take_top(&mut mb, 16.0);
        gfx::plate(s, ro, 3.0, if over { darker(p.danger, 0.12) } else { p.readout_fill }, if over { alpha(WHITE, 0.7) } else { p.readout_edge }, 1.0);
        let mdb = g2db(max_peak, -100.0);
        // A whole number: -inf below the floor, and any value that rounds to zero reads "0".
        let mut text = if mdb <= -99.0 {
            "-inf".to_string()
        } else {
            let n = fmt::round_to_int(mdb);
            if n > 0 { format!("+{n}") } else { n.to_string() }
        };
        if over && mdb < -0.05 {
            text = "CLIP".into();
        }
        gfx::fit_text(s, gfx::reduced(ro, 2.0, 0.0), &text, 9.5, 8.5, if over { WHITE } else { p.readout_text }, Align::Centre);
        gfx::take_top(&mut mb, 4.0);
        let bottom = mb.1 + mb.3;
        let db_to_y = |db: f32| bottom - ((db.clamp(-60.0, 6.0) + 60.0) / 66.0) * mb.3;
        let slim = b.2 < 42.0;
        let bar_w = if slim { ((mb.2 - 4.0) * 0.5).floor().clamp(9.0, 11.0) } else { 11.0 };
        let x0 = if slim { mb.0 + ((mb.2 - 2.0 * bar_w - 2.0) * 0.5).round() } else { mb.0 + 1.0 };
        for ch in 0..2 {
            let bar = (x0 + (bar_w + 2.0) * ch as f32, mb.1, bar_w, mb.3);
            gfx::plate_ring(s, bar, 2.0, p.readout_fill, p.readout_edge, 1.0);
            s.clip_round(gfx::rect(gfx::reduced(bar, 1.0, 1.0)), 1.0);
            let y_pk = db_to_y(g2db(self.peak[ch], -60.0));
            let y_rms = db_to_y(g2db(self.rms[ch], -60.0));
            if y_pk < bottom {
                // green to yellow at 70%, orange at 85%, red at the top: drawn as stacked spans
                let stops = [(0.0, 0xff22c55e), (0.70, 0xffeab308), (0.85, 0xfff97316), (1.0, 0xffef4444)];
                for k in 0..3 {
                    let (t0, c0) = stops[k];
                    let (t1, c1) = stops[k + 1];
                    let (ya, yb) = (bottom - t1 * mb.3, bottom - t0 * mb.3);
                    let top = ya.max(y_pk);
                    if top < yb {
                        let col_top = lerp(C(c0), C(c1), (bottom - top - t0 * mb.3) / ((t1 - t0) * mb.3));
                        s.fill_rect(gfx::rect((bar.0, top, bar.2, yb - top)), col_top, C(c0), true);
                    }
                }
            }
            if y_rms < bottom {
                gfx::fill(s, (bar.0 + 2.0, y_rms, bar.2 - 4.0, bottom - y_rms), alpha(WHITE, 0.3));
            }
            if slim {
                // A light mark on the empty well, a dark notch where the bar covers it.
                for t in [0.0f32, -6.0, -12.0, -24.0, -48.0] {
                    let y = db_to_y(t).round();
                    let col = if y > y_pk {
                        alpha(p.readout_fill, 0.55)
                    } else if t >= 0.0 {
                        p.danger
                    } else {
                        alpha(p.readout_text, 0.22)
                    };
                    gfx::hline(s, y, bar.0, bar.0 + bar.2, col);
                }
            }
            let hdb = g2db(self.held[ch], -60.0);
            if hdb > -59.5 {
                gfx::fill(s, (bar.0, (db_to_y(hdb) - 1.0).round(), bar.2, 2.0), if hdb >= 0.0 { p.danger } else { p.readout_text });
            }
            s.pop_clip();
        }
        if !slim {
            let tick_x = mb.0 + 27.0;
            for t in [6.0f32, 0.0, -6.0, -12.0, -18.0, -24.0, -36.0, -48.0] {
                let y = db_to_y(t);
                let col = if t >= 0.0 { p.danger } else { p.text_dim };
                gfx::hline(s, y.round(), tick_x - 2.0, tick_x + 2.0, col);
                gfx::text(s, (tick_x + 3.0, y - 5.0, 16.0, 10.0), &(t as i32).to_string(), 8.0, col, Align::Left);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::{band as bk, bp, g};
    use openplugin::dri::goodlookindri::scene::Cmd;

    /// The horizontal extent and the string of every text run, left to right.
    fn runs(s: &Scene) -> Vec<(f32, f32, String)> {
        let mut v: Vec<_> = s
            .cmds
            .iter()
            .filter_map(|c| match c {
                Cmd::Text { at, text, size, center, .. } => {
                    let w = gfx::text_width(text, *size);
                    let x = if *center { at.x - w * 0.5 } else { at.x };
                    Some((x, x + w, text.clone()))
                }
                _ => None,
            })
            .collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v
    }

    /// No text run leaves `r` (half a point of slack for rounding).
    fn holds_text(s: &Scene, r: R) -> bool {
        runs(s).iter().all(|(x0, x1, _)| *x0 >= r.0 - 0.5 && *x1 <= r.0 + r.2 + 0.5)
    }

    fn defaults() -> Vec<f32> {
        PARAMS.iter().map(|p| p.default).collect()
    }

    #[test]
    fn knob_registers_its_cell_and_fits_narrow_cells() {
        let v = defaults();
        for w in [40.0, 60.0, 92.0] {
            let mut ui = Ui::new(&v, None, None);
            let mut s = Scene::new();
            let cell = (10.0, 20.0, w, 84.0);
            ui.compact_knob(&mut s, cell, bp(0, bk::SLOPE_N), "SEPARATION", Kind::Slope, WHITE, true, "tip");
            assert_eq!(ui.regions.len(), 1);
            assert_eq!(ui.regions[0].rect, cell);
            assert_eq!(ui.regions[0].hit, Hit::Knob { param: bp(0, bk::SLOPE_N), kind: Kind::Slope, label: "SEPARATION".into() });
            assert!(holds_text(&s, cell), "width {w}");
            // From 60 wide the title and the value are whole.
            assert!(w < 60.0 || runs(&s).iter().all(|(_, _, t)| !t.ends_with("...")), "width {w}");
        }
    }

    #[test]
    fn mini_value_pill_is_a_knob_region_and_lights_off_default() {
        let mut v = defaults();
        let r = (0.0, 0.0, 30.0, 28.0);
        let edge = |v: &[f32]| {
            let mut ui = Ui::new(v, None, None);
            let mut s = Scene::new();
            ui.mini_value_pill(&mut s, r, g::SIDE_GAIN, "Side", Kind::SideDb, WHITE, true, "");
            assert_eq!(ui.regions[0].rect, r);
            assert_eq!(ui.regions[0].hit, Hit::Knob { param: g::SIDE_GAIN, kind: Kind::SideDb, label: "Side".into() });
            assert!(holds_text(&s, r));
            assert!(runs(&s).iter().any(|(_, _, t)| t == "SIDE"));
            s.cmds.iter().find_map(|c| match c {
                Cmd::StrokeRoundRect { color, .. } => Some(*color),
                _ => None,
            })
        };
        let at_default = edge(&v);
        v[g::SIDE_GAIN] += 2.0;
        assert_ne!(at_default, edge(&v));
    }

    #[test]
    fn tab_and_chip_text_never_overlaps() {
        let v = defaults();
        for w in (30..=76).step_by(2) {
            let mut ui = Ui::new(&v, None, None);
            let mut s = Scene::new();
            let r = (5.0, 5.0, w as f32, 22.0);
            ui.tab_pill(&mut s, r, "SPLIT", true, Some(WHITE), WHITE, 7, "");
            let dot_right = s.cmds.iter().filter_map(|c| match c {
                Cmd::FillEllipse { rect, .. } => Some(rect.right()),
                _ => None,
            });
            let dot_right = dot_right.fold(f32::MIN, f32::max);
            assert!(runs(&s).iter().all(|(x0, _, _)| *x0 >= dot_right), "tab width {w}");
            assert!(holds_text(&s, r), "tab width {w}");
            assert_eq!(ui.regions[0].hit, Hit::Button(7));

            let mut s = Scene::new();
            ui.band_chip(&mut s, r, 32, "12.5k", WHITE, true, false, true, true, 9, "");
            let t = runs(&s);
            assert!(t.windows(2).all(|p| p[0].1 <= p[1].0 + 0.5), "chip width {w}: {t:?}");
            assert!(holds_text(&s, r), "chip width {w}");
        }
    }

    #[test]
    fn slim_meter_draws_no_scale_numbers() {
        let p = theme::get();
        let texts = |w: f32| {
            let mut s = Scene::new();
            Meter::default().paint(&mut s, &p, (0.0, 0.0, w, 200.0), 0.5, false);
            assert!(holds_text(&s, (0.0, 0.0, w.max(48.0), 200.0)));
            runs(&s).len()
        };
        assert_eq!(texts(26.0), 1);
        assert_eq!(texts(41.0), 1);
        assert_eq!(texts(44.0), 9);
    }

    #[test]
    fn meter_readout_is_whole_numbers() {
        let p = theme::get();
        let readout = |peak: f32, over: bool| {
            let mut s = Scene::new();
            Meter::default().paint(&mut s, &p, (0.0, 0.0, 26.0, 200.0), peak, over);
            let t: Vec<String> = runs(&s).into_iter().map(|(_, _, t)| t).collect();
            assert_eq!(t.len(), 1, "a slim meter draws only its readout");
            t[0].clone()
        };
        assert_eq!(readout(0.0, false), "-inf");
        assert_eq!(readout(0.5, false), "-6");
        assert_eq!(readout(0.98, false), "0");
        assert_eq!(readout(1.0, false), "0");
        assert_eq!(readout(1.12, false), "+1");
        assert_eq!(readout(0.5, true), "CLIP");
    }

    #[test]
    fn knob_arc_scratch_reuses_its_buffer() {
        let v = defaults();
        let mut ui = Ui::new(&v, None, None);
        let cell = (10.0, 20.0, 88.0, 112.0);
        let mut s = Scene::new();
        ui.knob(&mut s, cell, bp(0, bk::FREQ), "FREQ", Kind::Frequency, WHITE, true, "tip");
        let (ptr, cap) = (ui.arc.as_ptr(), ui.arc.capacity());
        let mut s2 = Scene::new();
        ui.knob(&mut s2, cell, bp(0, bk::GAIN), "GAIN", Kind::Gain, WHITE, true, "tip");
        assert_eq!((ui.arc.as_ptr(), ui.arc.capacity()), (ptr, cap));
        assert_eq!(ui.regions.len(), 2);
    }

}
