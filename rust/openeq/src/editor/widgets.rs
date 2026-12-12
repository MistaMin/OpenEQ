//! The editor's controls, drawn as the JUCE build drew them (RotaryKnob, SmallToggle, CycleButton,
//! SectionPanel, LevelMeter), and the hit regions the editor dispatches mouse actions to. Painting
//! registers each control's region, so a frame's layout is also its hit map.

use super::fmt;
use super::gfx::{self, Align, R};
use super::theme::{self, alpha, brighter, darker, lerp, mul_alpha, Palette};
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

/// What a frame needs to draw controls: the palette, the parameter values and the pointer.
pub struct Ui<'a> {
    pub p: Palette,
    pub values: &'a [f32],
    pub regions: Vec<Region>,
    pub hover: Option<(f32, f32)>,
    pub pressed: Option<Hit>,
}

impl<'a> Ui<'a> {
    pub fn new(values: &'a [f32], hover: Option<(f32, f32)>, pressed: Option<Hit>) -> Self {
        Self { p: theme::get(), values, regions: Vec::new(), hover, pressed }
    }

    fn hot(&self, r: R) -> bool {
        self.hover.is_some_and(|(x, y)| gfx::inside(r, x, y))
    }

    fn add(&mut self, rect: R, hit: Hit, enabled: bool, tip: &str) {
        self.regions.push(Region { rect, hit, enabled, tip: tip.to_string() });
    }

    /// A rotary knob in a cell: title on top, the knob, the value pill below.
    #[allow(clippy::too_many_arguments)]
    pub fn knob(&mut self, s: &mut Scene, cell: R, param: usize, label: &str, kind: Kind, accent: C, enabled: bool, tip: &str) {
        let v = self.values.get(param).copied().unwrap_or(0.0);
        let info = &PARAMS[param];
        let prop = info.to_normalized(v).clamp(0.0, 1.0);
        let lit = enabled;
        let mut b = cell;
        let title = gfx::take_top(&mut b, 14.0);
        let value_area = gfx::take_bottom(&mut b, 18.0);
        let knob_area = gfx::reduced(b, 0.0, 2.0);
        gfx::text(s, title, label, 10.0, self.p.label, Align::Centre);
        let diameter = knob_area.2.min(knob_area.3) - 2.0;
        let pressed = self.pressed.as_ref().is_some_and(|h| matches!(h, Hit::Knob { param: q, .. } if *q == param));
        let hot = lit && (self.hot(cell) || pressed);
        if diameter >= 8.0 {
            let r = diameter * 0.5;
            let (cx, cy) = (knob_area.0 + knob_area.2 * 0.5, knob_area.1 + knob_area.3 * 0.5);
            let start = std::f32::consts::PI * 1.25;
            let end = std::f32::consts::PI * 2.75;
            let angle = start + prop * (end - start);
            let bipolar = info.min < 0.0 && (info.min + info.max).abs() < 1.0e-6;
            let origin = if bipolar { start + info.to_normalized(0.0) * (end - start) } else { start };
            let acc = if lit { accent } else { self.p.text_dim };
            let ring_w = (r * 0.17).clamp(3.0, 6.0);
            let ring_r = r - ring_w * 0.5 - 1.0;
            let arc = |a0: f32, a1: f32| -> Vec<Point> {
                let n = (((a1 - a0).abs() / 0.06) as usize).max(2);
                (0..=n).map(|k| {
                    let a = a0 + (a1 - a0) * k as f32 / n as f32;
                    Point::new(cx + a.sin() * ring_r, cy - a.cos() * ring_r)
                }).collect()
            };
            let track = arc(start, end);
            gfx::polyline(s, &track, C(0xff070a0c), ring_w + 2.0);
            gfx::polyline(s, &track, alpha(C(0xffffffff), 0.09), ring_w);
            if (angle - origin).abs() > 0.01 {
                let a = arc(origin.min(angle), origin.max(angle));
                if lit {
                    gfx::polyline(s, &a, alpha(acc, 0.10), ring_w + 8.0);
                    gfx::polyline(s, &a, alpha(acc, 0.16), ring_w + 4.0);
                }
                gfx::polyline(s, &a, alpha(brighter(acc, 0.1), if lit { 0.95 } else { 0.55 }), ring_w);
            }
            if bipolar {
                let (inner, outer) = (ring_r - ring_w * 0.5 - 1.0, ring_r + ring_w * 0.5 + 1.0);
                gfx::line(s, cx + origin.sin() * inner, cy - origin.cos() * inner, cx + origin.sin() * outer, cy - origin.cos() * outer, alpha(C(0xffffffff), 0.55), 1.2);
            }
            let face_r = ring_r - ring_w * 0.5 - 4.0;
            if face_r > 3.0 {
                gfx::ellipse(s, gfx::circle_r(cx, cy + 2.0, face_r), alpha(C(0xff000000), 0.45));
                s.fill_ellipse(gfx::rect(gfx::circle_r(cx, cy, face_r)), C(0xff2a3238), C(0xff12171a));
                gfx::stroke_ellipse(s, gfx::circle_r(cx, cy, face_r - 0.5), alpha(C(0xffffffff), 0.14), 1.0);
                let (p1, p2) = (face_r * 0.48, face_r * 0.86);
                let pw = (face_r * 0.14).clamp(2.0, 3.5);
                let (x1, y1, x2, y2) = (cx + angle.sin() * p1, cy - angle.cos() * p1, cx + angle.sin() * p2, cy - angle.cos() * p2);
                if lit {
                    gfx::line(s, x1, y1, x2, y2, alpha(acc, 0.35), pw + 3.0);
                }
                gfx::line(s, x1, y1, x2, y2, if lit { lerp(acc, C(0xffffffff), 0.65) } else { self.p.text_dim }, pw);
            }
        }
        let plate_w = 76f32.min((value_area.2 - 2.0).max(24.0));
        let ro = gfx::centred(value_area, plate_w, 16.0);
        gfx::fill_round(s, ro, 8.0, mul_alpha(self.p.readout_fill, 0.75));
        gfx::stroke_round(s, ro, 8.0, if hot { alpha(accent, 0.8) } else { mul_alpha(self.p.readout_edge, 0.6) }, 1.0);
        let ink = if lit {
            if hot { lerp(accent, C(0xffffffff), 0.6) } else { self.p.readout_text }
        } else {
            self.p.readout_text_dim
        };
        gfx::text(s, ro, &format(kind, v), if plate_w < 48.0 { 9.0 } else { 10.5 }, ink, Align::Centre);
        self.add(knob_area, Hit::Knob { param, kind, label: label.to_string() }, enabled, tip);
    }

    /// A pill toggle (SmallToggle).
    #[allow(clippy::too_many_arguments)]
    pub fn pill(&mut self, s: &mut Scene, r: R, label: &str, on: bool, accent: C, enabled: bool, hit: Hit, tip: &str) {
        let h = (r.3 - 4.0).min(34.0);
        let b = gfx::centred(r, r.2 - 6.0, h);
        let on = on && enabled;
        let mut base = if on { darker(accent, 0.18) } else { self.p.button_inactive_top };
        if self.hot(r) && !on {
            base = brighter(base, 0.08);
        }
        if !on {
            gfx::fill_round(s, (b.0, b.1 + 1.0, b.2, b.3), 4.0, alpha(C(0xff000000), 0.4));
        }
        gfx::fill_round(s, b, 4.0, base);
        if on {
            for i in [2.0f32, 4.0, 6.0] {
                gfx::fill_round(s, gfx::expanded(b, i * 0.5), 4.0 + i * 0.5, alpha(accent, 0.10 - i * 0.012));
            }
            gfx::stroke_round(s, b, 4.0, brighter(accent, 0.25), 1.0);
        } else {
            gfx::hline(s, b.1 + 1.0, b.0 + 3.0, b.0 + b.2 - 3.0, alpha(C(0xffffffff), 0.06));
            gfx::stroke_round(s, b, 4.0, self.p.button_outline, 1.0);
        }
        let ink = if on {
            C(0xffffffff)
        } else if enabled {
            self.p.text_std
        } else {
            self.p.button_text_inactive
        };
        gfx::text(s, b, label, 10.0, ink, Align::Centre);
        self.add(r, hit, enabled, tip);
    }

    pub fn toggle(&mut self, s: &mut Scene, r: R, param: usize, label: &str, accent: C, enabled: bool, tip: &str) {
        let on = self.values.get(param).copied().unwrap_or(0.0) > 0.5;
        self.pill(s, r, label, on, accent, enabled, Hit::Toggle { param }, tip);
    }

    /// A choice key with its label (CycleButton): label left when `horizontal`, else above.
    #[allow(clippy::too_many_arguments)]
    pub fn cycle(&mut self, s: &mut Scene, r: R, param: usize, label: &str, horizontal: bool, grouped: bool, enabled: bool, tag: i32, tip: &str) {
        let v = self.values.get(param).copied().unwrap_or(0.0);
        let info = &PARAMS[param];
        let text = info.choices.get(v as usize).copied().unwrap_or("");
        let mut b = r;
        if !label.is_empty() {
            if horizontal {
                let lr = gfx::take_left(&mut b, 56.0);
                gfx::text(s, lr, label, 10.0, self.p.label, Align::Left);
            } else {
                let lr = gfx::take_left(&mut b, 62.0);
                gfx::text(s, lr, label, 9.5, self.p.label, Align::Left);
            }
        }
        let k = gfx::reduced(b, 1.5, 1.5);
        let mut base = self.p.button_top;
        if self.hot(k) && enabled {
            base = brighter(base, 0.08);
        }
        gfx::gradient_round(s, k, 4.0, base, self.p.button_bottom);
        gfx::hline(s, k.1 + 1.0, k.0 + 3.0, k.0 + k.2 - 3.0, alpha(C(0xffffffff), 0.08));
        gfx::stroke_round(s, k, 4.0, self.p.button_outline, 1.0);
        gfx::text(s, k, text, 10.0, if enabled { self.p.button_text } else { self.p.button_text_inactive }, Align::Centre);
        self.add(k, Hit::Cycle { param, grouped, tag }, enabled, tip);
    }

    /// A text key on the graph or a panel (juce::TextButton).
    pub fn button(&mut self, s: &mut Scene, r: R, label: &str, on: bool, id: i32, tip: &str) {
        let hot = self.hot(r);
        let back = if hot { C(0xff2c363c) } else { C(0xff232b30) };
        gfx::key(s, r, label, on, back, C(0xff1d9fc6), C(0xffe6edf0), C(0xffffffff));
        self.add(r, Hit::Button(id), true, tip);
    }

    /// A key on the top bar, in the theme's bar colours.
    pub fn bar_button(&mut self, s: &mut Scene, r: R, label: &str, on: bool, id: i32, tip: &str) {
        let back = if self.hot(r) { brighter(self.p.bar_key, 0.08) } else { self.p.bar_key };
        gfx::key(s, r, label, on, back, self.p.bar_key_on, self.p.bar_key_text, C(0xffffffff));
        self.add(r, Hit::Button(id), true, tip);
    }

    /// A section card with an accent bar and title (SectionPanel).
    pub fn section(&mut self, s: &mut Scene, r: R, title: &str, accent: C, sub: &str) {
        gfx::panel(s, &self.p, r);
        gfx::fill_round(s, (r.0 + 10.0, r.1 + 9.0, 3.0, 12.0), 1.5, accent);
        gfx::text(s, (r.0 + 18.0, r.1 + 4.0, r.2 - 28.0, 22.0), title, 11.0, self.p.text_bright, Align::Left);
        if !sub.is_empty() {
            let tw = gfx::text_width(title, 11.0);
            gfx::ellipse(s, (r.0 + 26.0 + tw, r.1 + 13.0, 4.0, 4.0), accent);
            gfx::text(s, (r.0 + 34.0 + tw, r.1 + 4.0, r.2 - tw - 44.0, 22.0), sub, 9.5, theme::accent_text(accent, 0.2), Align::Left);
        }
        gfx::hline(s, r.1 + 27.0, r.0 + 10.0, r.0 + r.2 - 10.0, alpha(accent, 0.2));
    }

    #[allow(clippy::too_many_arguments, dead_code)]
    pub fn compact_knob(&mut self, s: &mut Scene, cell: R, param: usize, label: &str, kind: Kind, accent: C, enabled: bool, tip: &str) {
        self.knob(s, cell, param, label, kind, accent, enabled, tip);
    }

    #[allow(clippy::too_many_arguments, dead_code)]
    pub fn mini_value_pill(&mut self, s: &mut Scene, r: R, param: usize, label: &str, kind: Kind, accent: C, enabled: bool, tip: &str) {
        let v = self.values.get(param).copied().unwrap_or(0.0);
        gfx::fill_round(s, r, 4.0, self.p.surface);
        gfx::stroke_round(s, r, 4.0, if self.hot(r) && enabled { accent } else { self.p.border_subtle }, 1.0);
        gfx::text(s, (r.0, r.1 + 1.0, r.2, 10.0), label, 7.5, self.p.text_dim, Align::Centre);
        gfx::text(s, (r.0, r.1 + 11.0, r.2, (r.3 - 12.0).max(10.0)), &format(kind, v), 9.0, if enabled { self.p.readout_text } else { self.p.readout_text_dim }, Align::Centre);
        self.add(r, Hit::Knob { param, kind, label: label.to_string() }, enabled, tip);
    }

    #[allow(clippy::too_many_arguments, dead_code)]
    pub fn tab_pill(&mut self, s: &mut Scene, r: R, label: &str, active: bool, dot: Option<C>, accent: C, id: i32, tip: &str) {
        gfx::fill_round(s, r, 4.0, if active { alpha(accent, 0.25) } else { self.p.surface });
        if active {
            gfx::stroke_round(s, r, 4.0, alpha(accent, 0.7), 1.0);
        }
        if let Some(dc) = dot {
            gfx::ellipse(s, (r.0 + 5.0, r.1 + r.3 * 0.5 - 2.5, 5.0, 5.0), dc);
        }
        gfx::text(s, r, label, 9.5, if active { self.p.text_bright } else { self.p.text_std }, Align::Centre);
        self.add(r, Hit::Button(id), true, tip);
    }

    #[allow(clippy::too_many_arguments, dead_code)]
    pub fn band_chip(&mut self, s: &mut Scene, r: R, num: usize, label: &str, band_col: C, active: bool, selected: bool, has_dyn: bool, has_split: bool, id: i32, tip: &str) {
        let _ = (has_dyn, has_split);
        gfx::fill_round(s, r, 4.0, if selected { alpha(band_col, 0.22) } else { self.p.surface });
        gfx::stroke_round(s, r, 4.0, if selected { band_col } else { self.p.border_subtle }, if selected { 1.25 } else { 1.0 });
        gfx::text(s, r, &format!("{num} {label}"), 8.5, if active { self.p.text_bright } else { self.p.text_dim }, Align::Centre);
        self.add(r, Hit::Button(id), true, tip);
    }

    #[allow(dead_code)]
    pub fn card(&mut self, s: &mut Scene, r: R, title: &str, accent: C, badge: &str) {
        self.section(s, r, title, accent, badge);
    }

    #[allow(clippy::too_many_arguments, dead_code)]
    pub fn inline_choice(&mut self, s: &mut Scene, r: R, param: usize, label: &str, grouped: bool, enabled: bool, tag: i32, tip: &str) {
        self.cycle(s, r, param, label, true, grouped, enabled, tag, tip);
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

pub const METER_WIDTH: f32 = 48.0;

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

    pub fn readout_area(b: R) -> R {
        (b.0, b.1, b.2, 16.0)
    }

    pub fn paint(&self, s: &mut Scene, p: &Palette, b: R, max_peak: f32, over: bool) {
        let mut mb = b;
        let ro = gfx::take_top(&mut mb, 16.0);
        gfx::fill_round(s, ro, 3.0, if over { C(0xffd92626) } else { p.readout_fill });
        gfx::stroke_round(s, ro, 3.0, if over { alpha(C(0xffffffff), 0.7) } else { p.readout_edge }, 1.0);
        let mdb = g2db(max_peak, -100.0);
        let mut text = if mdb <= -99.0 { "-inf".to_string() } else { format!("{:.1}", mdb) };
        if over && mdb < -0.05 {
            text = "CLIP".into();
        } else if mdb > 0.0 {
            text = format!("+{text}");
        }
        gfx::text(s, ro, &text, 9.5, if over { C(0xffffffff) } else { p.readout_text }, Align::Centre);
        gfx::take_top(&mut mb, 4.0);
        let bottom = mb.1 + mb.3;
        let db_to_y = |db: f32| bottom - ((db.clamp(-60.0, 6.0) + 60.0) / 66.0) * mb.3;
        for ch in 0..2 {
            let bar = (mb.0 + 1.0 + 13.0 * ch as f32, mb.1, 11.0, mb.3);
            gfx::fill_round(s, bar, 2.0, C(0xff0a0e10));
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
                gfx::fill(s, (bar.0 + 2.0, y_rms, bar.2 - 4.0, bottom - y_rms), alpha(C(0xffffffff), 0.45));
            }
            let hdb = g2db(self.held[ch], -60.0);
            if hdb > -59.5 {
                gfx::fill(s, (bar.0, db_to_y(hdb) - 1.0, bar.2, 2.0), if hdb >= 0.0 { C(0xffff5a5a) } else { alpha(C(0xffffffff), 0.9) });
            }
            gfx::stroke_round(s, bar, 2.0, C(0x22ffffff), 0.75);
        }
        let tick_x = mb.0 + 27.0;
        for t in [6.0f32, 0.0, -6.0, -12.0, -18.0, -24.0, -36.0, -48.0] {
            let y = db_to_y(t);
            let col = if t >= 0.0 { C(0xffff6666) } else { C(0x66ffffff) };
            gfx::hline(s, y.round(), tick_x - 2.0, tick_x + 2.0, col);
            gfx::text(s, (tick_x + 3.0, y - 5.0, 16.0, 10.0), &(t as i32).to_string(), 8.0, col, Align::Left);
        }
    }
}
