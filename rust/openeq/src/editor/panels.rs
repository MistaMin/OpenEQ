//! The floating inspector (FloatingInspector, BandControlPanel, DynamicsPanel, SplitGlobalPanel,
//! SpectralPanel, BandListStrip) and the settings sheet (SettingsPanel).

use super::actions::*;
use super::fmt;
use super::gfx::{self, take_left, take_right, take_top, Align, R};
use super::theme::{self, alpha, brighter};
use super::widgets::{Hit, Kind, Ui};
use super::{DynView, OpenEqEditor, Tab};
use crate::dsp::response_model::{self as rm, FilterType};
use crate::params::{band as bk, bp, g, FILTER_TYPES, NUM_BANDS, STEREO_MODES};
use crate::settings;
use openplugin::dri::goodlookindri::color::Color as C;
use openplugin::dri::goodlookindri::scene::{Point, Scene};

pub const HEADER_H: f32 = 28.0;

fn accent_for(ed: &OpenEqEditor, b: usize) -> C {
    theme::accent_for_stereo_mode(ed.v(bp(b, bk::STEREO)) as i32)
}

pub fn paint_inspector(ed: &mut OpenEqEditor, s: &mut Scene, ui: &mut Ui, r: R) {
    let b = ed.graph.selected;
    let dyn_on = ed.v(bp(b, bk::DYN_ON)) > 0.5;
    let split_on = ed.v(bp(b, bk::SPLIT_ON)) > 0.5;
    let accent = if split_on { ui.p.split_trans } else if dyn_on { C(0xff35c6f0) } else { ui.p.stereo };
    let open = ed.inspector_open;
    let lit = open || ui.hover.is_some_and(|(x, y)| gfx::inside((r.0, r.1, r.2, HEADER_H), x, y));
    gfx::fill_round(s, (r.0, r.1 + 2.5, r.2, r.3), 6.0, alpha(C(0xff000000), if open { 0.70 } else { 0.45 }));
    let (top, bot) = if open { (C(0xf2161c20), C(0xf60f1316)) } else { (C(0xea1a2126), C(0xee12171a)) };
    gfx::gradient_round(s, r, 5.0, top, bot);
    if open {
        gfx::hline(s, r.1 + HEADER_H, r.0 + 6.0, r.0 + r.2 - 6.0, C(0x35ffffff));
    }
    gfx::stroke_round(s, r, 5.0, if lit { alpha(accent, if open { 0.85 } else { 0.60 }) } else { C(0x35ffffff) }, if lit { 1.25 } else { 1.0 });
    for row in 0..3 {
        for col in 0..2 {
            gfx::ellipse(s, (r.0 + 7.0 + col as f32 * 3.5, r.1 + 8.5 + row as f32 * 4.2, 1.8, 1.8), C(0x80ffffff));
        }
    }
    gfx::fill_round(s, (r.0 + 15.5, r.1 + 5.0, 5.0, HEADER_H - 10.0), 2.0, alpha(accent, if lit { 0.35 } else { 0.20 }));
    gfx::fill_round(s, (r.0 + 16.8, r.1 + 6.2, 2.5, HEADER_H - 12.4), 1.2, if lit { brighter(accent, 0.2) } else { accent });
    gfx::text(s, (r.0 + 23.0, r.1, 56.0, HEADER_H), &format!("BAND {}", b + 1), 11.0, C(0xfff0f6fc), Align::Left);
    let btn_y = r.1 + 4.0;
    let tabs: [(Tab, &str, f32); 4] = [
        (Tab::Eq, "EQ", 34.0),
        (Tab::Dyn, if dyn_on { "DYN \u{2022}" } else { "DYN" }, if dyn_on { 48.0 } else { 40.0 }),
        (Tab::Split, if split_on { "SPLIT \u{2022}" } else { "SPLIT" }, if split_on { 54.0 } else { 46.0 }),
        (Tab::Spec, "RESO", 48.0),
    ];
    let mut x = r.0 + 84.0;
    let mut last = x;
    for (i, (t, label, w)) in tabs.iter().enumerate() {
        let br = (x, btn_y, *w, HEADER_H - 8.0);
        let on = ed.tab == *t;
        // updateButtonColours: each tab lights in its own colour; DYN and SPLIT text shows when in use.
        let (lit_fill, indicator) = match t {
            Tab::Split => (C(0x504ade80), split_on.then_some(C(0xff4ade80))),
            Tab::Spec => (C(0x50b58cff), None),
            Tab::Dyn => (C(0x5035c6f0), dyn_on.then_some(C(0xff35c6f0))),
            _ => (C(0x5035c6f0), None),
        };
        gfx::fill_round(s, br, 4.0, if on { lit_fill } else { C(0x18ffffff) });
        gfx::text(s, br, label, 9.5, if on { C(0xffffffff) } else { indicator.unwrap_or(C(0xff9aa0a6)) }, Align::Centre);
        ui.add_button_region(br, B_TAB0 + i as i32, "");
        x += w + 4.0;
        last = x;
    }
    let sum_x = last + 4.0;
    let sum_w = (r.0 + r.2 - sum_x - 28.0).max(40.0);
    let summary = summary(ed);
    if !summary.is_empty() && sum_w > 30.0 {
        let sb = (sum_x, r.1 + 4.5, sum_w, HEADER_H - 9.0);
        gfx::fill_round(s, sb, 3.0, C(0xff0a0e11));
        gfx::stroke_round(s, sb, 3.0, if lit { alpha(accent, 0.40) } else { C(0x25ffffff) }, 0.8);
        gfx::text(s, gfx::reduced(sb, 4.0, 0.0), &summary, 8.8, if lit { brighter(accent, 0.3) } else { C(0xff9aa0a6) }, Align::Centre);
    }
    let (chx, chy) = (r.0 + r.2 - 13.0, r.1 + HEADER_H * 0.5);
    let chev = if open {
        vec![Point::new(chx - 4.0, chy - 2.0), Point::new(chx, chy + 2.5), Point::new(chx + 4.0, chy - 2.0)]
    } else {
        vec![Point::new(chx - 4.0, chy + 2.0), Point::new(chx, chy - 2.5), Point::new(chx + 4.0, chy + 2.0)]
    };
    gfx::polyline(s, &chev, if lit { brighter(accent, 0.3) } else { C(0xffcccccc) }, 1.75);
    // The header (outside its keys) moves the inspector, and a click on it opens or closes it.
    ui.regions.insert(0, super::widgets::Region { rect: (r.0, r.1, r.2, HEADER_H), hit: Hit::Button(B_INSPECTOR_HEADER), enabled: true, tip: "Drag to move. Click to open or close. Keys: C or Space toggles, M moves, R resets.".into() });
    if !open {
        return;
    }
    let body = gfx::reduced((r.0, r.1 + HEADER_H, r.2, r.3 - HEADER_H), 4.0, 4.0);
    match ed.tab {
        Tab::Eq => paint_eq(ed, s, ui, body),
        Tab::Dyn => paint_dyn(ed, s, ui, body),
        Tab::Split => paint_split(ed, s, ui, body),
        Tab::Spec => paint_spec(ed, s, ui, body),
        Tab::List => paint_list(ed, s, ui, body),
    }
}

fn summary(ed: &OpenEqEditor) -> String {
    let b = ed.graph.selected;
    match ed.tab {
        Tab::Dyn => {
            let sh = ed.sh();
            let (e, t, gg) = sh.map(|sh| (sh.dyn_envelope_db[b].load(), sh.dyn_threshold_db[b].load(), sh.dyn_gain_db[b].load())).unwrap_or((-100.0, -24.0, 0.0));
            format!("E {:.1}  T {:.1}  G {:.1}", e, t, gg)
        }
        Tab::Split => format!("TRANSIENT {}   TONAL {}", fmt::gain_db(ed.v(bp(b, bk::SPLIT_TRANS))), fmt::gain_db(ed.v(bp(b, bk::SPLIT_TAIL)))),
        Tab::Spec => {
            let amount = ed.v(g::SPECTRAL_AMOUNT);
            if amount > 1.0e-4 {
                format!("DEPTH {}%  SHARP {}%", fmt::round_to_int(amount * 100.0), fmt::round_to_int(ed.v(g::SPECTRAL_SHARP) * 100.0))
            } else {
                "SUPPRESSOR OFF".into()
            }
        }
        _ => {
            let t = FILTER_TYPES.get(ed.v(bp(b, bk::TYPE)) as usize).copied().unwrap_or("Bell");
            format!("{}  {}  Q {}  {}", fmt::frequency(ed.v(bp(b, bk::FREQ))), fmt::gain_db(ed.v(bp(b, bk::GAIN))), fmt::q_factor(ed.v(bp(b, bk::Q))), t)
        }
    }
}

/// Knobs spread evenly over a card's row (the panels' `row` helper).
fn knob_row(ui: &mut Ui, s: &mut Scene, card: R, top: f32, knobs: &[(usize, &str, Kind, C, bool, &str)]) {
    let area = (card.0 + 12.0, card.1 + top, card.2 - 24.0, card.3 - top - 8.0);
    let cw = area.2 / knobs.len() as f32;
    for (i, (param, label, kind, accent, enabled, tip)) in knobs.iter().enumerate() {
        let cell = (area.0 + cw * i as f32, area.1, cw, area.3);
        let w = 92f32.min(cell.2 - 8.0);
        let h = 112f32.min(cell.3);
        ui.knob(s, gfx::centred(cell, w, h), *param, label, *kind, *accent, *enabled, tip);
    }
}

fn header_switch(card: R, w: f32) -> R {
    (card.0 + card.2 - w - 8.0, card.1 + 2.0, w, 28.0)
}

fn paint_eq(ed: &OpenEqEditor, s: &mut Scene, ui: &mut Ui, body: R) {
    let b = ed.graph.selected;
    let accent = accent_for(ed, b);
    let stereo = (ed.v(bp(b, bk::STEREO)) as i32).clamp(0, 5);
    let ty = FilterType::from_index(ed.v(bp(b, bk::TYPE)) as i32);
    let band_on = ed.v(bp(b, bk::ACTIVE)) >= 0.5;
    let mut area = gfx::reduced(body, 6.0, 4.0);
    let band_w = (area.2 * 0.27).round().clamp(200.0, 236.0);
    let card = take_left(&mut area, band_w);
    take_left(&mut area, 8.0);
    let knobs = area;
    ui.section(s, card, &format!("BAND {}", b + 1), accent, STEREO_MODES[stereo as usize]);
    let mut ba = gfx::reduced(card, 8.0, 0.0);
    take_top(&mut ba, 29.0);
    let mut r1 = take_top(&mut ba, 22.0);
    ui.button(s, take_left(&mut r1, 22.0), "<", false, B_PREV_BAND, "Previous band");
    take_left(&mut r1, 3.0);
    ui.button(s, take_left(&mut r1, 22.0), ">", false, B_NEXT_BAND, "Next band");
    take_left(&mut r1, 8.0);
    ui.toggle(s, take_left(&mut r1, 42.0), bp(b, bk::ACTIVE), "On", accent, true, "Enable selected band");
    take_left(&mut r1, 4.0);
    ui.toggle(s, take_left(&mut r1, 42.0), bp(b, bk::SOLO), "Solo", C(0xfff59e0b), band_on, "Solo selected band");
    take_left(&mut r1, 4.0);
    let dyn_r = take_left(&mut r1, 28.0);
    ui.pill(s, dyn_r, "D", ed.v(bp(b, bk::DYN_ON)) > 0.5, C(0xff38bdf8), band_on && rm::supports_dynamics(ty), Hit::Action(A_DYN_D), "Dynamic EQ for the selected band. Switches inspector to Dynamics.");
    take_top(&mut ba, 5.0);
    ui.cycle(s, take_top(&mut ba, 26.0), bp(b, bk::TYPE), "TYPE", true, true, band_on, CYCLE_TYPE, "Filter type, grouped by family");
    take_top(&mut ba, 6.0);
    ui.cycle(s, take_top(&mut ba, 26.0), bp(b, bk::STEREO), "STEREO", true, false, band_on, 0, "Stereo placement");
    ui.section(s, knobs, "PARAMETRIC EQUALIZER", accent, "");
    let pan_matters = band_on && (stereo == 0 || stereo == 5);
    let atten = rm::slope_is_attenuation(ty);
    let mode = ed.v(g::PROCESSING_MODE) as i32;
    knob_row(ui, s, knobs, 30.0, &[
        (bp(b, bk::FREQ), "FREQ", Kind::Frequency, accent, band_on, "Frequency. Double-click to reset, drag the readout or type a value"),
        (bp(b, bk::GAIN), "GAIN", Kind::Gain, accent, band_on && rm::uses_gain(ty), "Gain of the band in dB"),
        (bp(b, bk::Q), "Q", Kind::Q, accent, band_on && rm::uses_q(ty), "Q: how narrow the band is"),
        (bp(b, bk::SLOPE_N), if atten { "ATTEN" } else { "SLOPE" }, if atten { Kind::Attenuation } else { Kind::Slope }, accent, band_on && rm::uses_slope(ty), "Slope: the filter order. Bells and notches run 12 to 96 dB/oct; cuts and band pass start at off."),
        (bp(b, bk::PAN), "PAN", Kind::Pan, accent, pan_matters, "Stereo: left and right balance. Mid Side: how much of the band reaches the mid and side."),
        (bp(b, bk::PHASE), "PHASE", Kind::Attenuation, accent, band_on && mode != 0, "Free phase (kernel modes): 0 linear, +1 minimum phase, -1 inverse phase for this band"),
    ]);
}

fn paint_dyn(ed: &OpenEqEditor, s: &mut Scene, ui: &mut Ui, body: R) {
    let b = ed.graph.selected;
    let accent = accent_for(ed, b);
    let ty = FilterType::from_index(ed.v(bp(b, bk::TYPE)) as i32);
    let band_on = ed.v(bp(b, bk::ACTIVE)) >= 0.5;
    let dyn_on = ed.v(bp(b, bk::DYN_ON)) >= 0.5;
    let supports = rm::supports_dynamics(ty);
    let live = band_on && dyn_on && supports;
    let below = ed.v(bp(b, bk::DYN_BELOW_ON)) >= 0.5;
    let above = ed.v(bp(b, bk::DYN_ABOVE_ON)) >= 0.5;
    let linked = ed.v(bp(b, bk::DYN_DET_LINK)) > 0.5;
    let rel_free = ed.v(bp(b, bk::DYN_REL_FREE)) > 0.5;
    let mut area = gfx::reduced(body, 4.0, 2.0);
    let mut nav = take_top(&mut area, 28.0);
    let custom = ed.v(bp(b, bk::DYN_SRC)) as i32 != 0 || !linked;
    for (i, (v, label, w)) in [(DynView::Level, "Level", 80.0), (DynView::Timing, "Timing", 80.0), (DynView::Detector, if custom { "Detector *" } else { "Detector" }, 90.0)].iter().enumerate() {
        let r = gfx::reduced(take_left(&mut nav, *w), 1.0, 2.0);
        let on = ed.dyn_view == *v;
        gfx::fill_round(s, r, 4.0, if on { C(0x5035c6f0) } else { C(0x18ffffff) });
        gfx::text(s, r, label, 11.0, if on { C(0xffffffff) } else { C(0xff9aa0a6) }, Align::Centre);
        ui.add_button_region(r, B_DYN_VIEW0 + i as i32, "");
    }
    ui.toggle(s, take_right(&mut nav, 104.0), bp(b, bk::DYN_ON), "DYNAMICS", accent, band_on && supports, "Enable dynamic processing for the selected band.");
    take_top(&mut area, 6.0);
    let gap = 10.0;
    if ed.dyn_view == DynView::Level {
        let cw = (area.2 - gap * 2.0) / 3.0;
        let thresh = take_left(&mut area, cw);
        take_left(&mut area, gap);
        let bl = take_left(&mut area, cw);
        take_left(&mut area, gap);
        let ab = area;
        ui.section(s, thresh, "Threshold & Curve", accent, "");
        ui.section(s, bl, "Below threshold", accent, "");
        ui.section(s, ab, "Above threshold", accent, "");
        ui.toggle(s, header_switch(bl, 52.0), bp(b, bk::DYN_BELOW_ON), "ON", accent, live, "Apply the Below panel: gain change below the threshold");
        ui.toggle(s, header_switch(ab, 52.0), bp(b, bk::DYN_ABOVE_ON), "ON", accent, live, "Apply the Above panel: gain change above the threshold");
        knob_row(ui, s, thresh, 40.0, &[
            (bp(b, bk::DYN_THRESH), "THRESH", Kind::Db, accent, live, "Shared threshold for the Below and Above panels."),
            (bp(b, bk::DYN_KNEE), "KNEE", Kind::Db, accent, live, "Soft knee width in dB. Zero is a hard threshold."),
            (bp(b, bk::DYN_TRANS), "ONSETS", Kind::Level, accent, live, "Transient weight. Zero uses the normal envelope. Higher values follow attacks faster."),
        ]);
        knob_row(ui, s, bl, 40.0, &[
            (bp(b, bk::DYN_BELOW_RANGE), "RANGE", Kind::Db, accent, live && below, "Largest gain change below the threshold. The sign sets the direction."),
            (bp(b, bk::DYN_BELOW_RATIO), "RATIO", Kind::Ratio, accent, live && below, "Below threshold expansion/compression ratio. 1:1 is unexpanded, 2:1, 4:1 etc."),
        ]);
        knob_row(ui, s, ab, 40.0, &[
            (bp(b, bk::DYN_ABOVE_RANGE), "RANGE", Kind::Db, accent, live && above, "Largest gain change above the threshold. The sign sets the direction."),
            (bp(b, bk::DYN_ABOVE_RATIO), "RATIO", Kind::Ratio, accent, live && above, "Above threshold compression ratio. 1:1 is uncompressed, 2:1, 4:1, inf:1 is limiting."),
        ]);
    } else {
        let hw = (area.2 - gap) / 2.0;
        let left = take_left(&mut area, hw);
        take_left(&mut area, gap);
        let right = area;
        if ed.dyn_view == DynView::Timing {
            ui.section(s, left, "Envelope", accent, "");
            ui.section(s, right, "Transient / Delay", accent, "");
            ui.toggle(s, header_switch(left, 64.0), bp(b, bk::DYN_AUTO), "AUTO", accent, live, "Automatic timing and threshold: 8 ms attack, 140 ms release, threshold 8 dB above the broadband level.");
            ui.toggle(s, header_switch(right, 76.0), g::LOOKAHEAD_ON, "GLOBAL", accent, live, "Global lookahead. The audio runs 20 ms late, and dynamic bands detect ahead by GLOBAL MS.");
            knob_row(ui, s, left, 40.0, &[
                (bp(b, bk::DYN_ATK), "ATTACK", Kind::TimeMs, accent, live, "Attack time"),
                (bp(b, bk::DYN_REL), "RELEASE", Kind::TimeMs, accent, live, "Release time"),
            ]);
            knob_row(ui, s, right, 40.0, &[
                (bp(b, bk::DYN_AHEAD), "BAND AHEAD", Kind::TimeMs, accent, live, "Lookahead up to 20 ms. Any amount uses a fixed 20 ms delay."),
                (g::LOOKAHEAD_MS, "GLOBAL MS", Kind::TimeMs, accent, live, "Global lookahead time, 0 to 20 ms. Used while GLOBAL is on."),
            ]);
        } else {
            ui.section(s, left, "Detector Filter", accent, "");
            ui.section(s, right, "Relative EQ", accent, "");
            ui.pill(s, header_switch(left, 64.0), "LISTEN", ed.listen, accent, live, Hit::Action(A_LISTEN), "Hear the detector band-pass. This is temporary and is not saved.");
            ui.toggle(s, (left.0 + left.2 - 140.0, left.1 + 2.0, 64.0, 28.0), bp(b, bk::DYN_DET_LINK), "LINK", accent, live, "Detector follows this band's frequency and Q. Turn off to use the detect FREQ and Q.");
            ui.toggle(s, header_switch(right, 64.0), bp(b, bk::DYN_REL_FREE), "FREE", accent, live, "Free relative: compare against a band-pass at the relative FREQ and Q instead of the whole signal.");
            ui.cycle(s, (left.0 + 12.0, left.1 + 38.0, left.2 - 24.0, 26.0), bp(b, bk::DYN_SRC), "Source", true, false, live, 0, "Detect channel: Follow the band's stereo placement, a fixed channel, or the sidechain");
            ui.cycle(s, (right.0 + 12.0, right.1 + 38.0, right.2 - 24.0, 26.0), bp(b, bk::DYN_REL_SRC), "Source", true, false, live, 0, "Relative channel: energy, a fixed channel, or the sidechain");
            knob_row(ui, s, left, 70.0, &[
                (bp(b, bk::DYN_DET_FREQ), "FREQ", Kind::Frequency, accent, live && !linked, "Detector frequency"),
                (bp(b, bk::DYN_DET_Q), "Q", Kind::Q, accent, live && !linked, "Detector Q"),
            ]);
            knob_row(ui, s, right, 70.0, &[
                (bp(b, bk::DYN_BLEND), "REL", Kind::Level, accent, live, "Relative detection. Zero compares against nothing; 100% uses only the level relative to the reference."),
                (bp(b, bk::DYN_REL_FREQ), "FREQ", Kind::Frequency, accent, live && rel_free, "Relative frequency"),
                (bp(b, bk::DYN_REL_Q), "Q", Kind::Q, accent, live && rel_free, "Relative Q"),
            ]);
        }
    }
}

fn paint_split(ed: &OpenEqEditor, s: &mut Scene, ui: &mut Ui, body: R) {
    let b = ed.graph.selected;
    let p = ui.p;
    let accent = accent_for(ed, b);
    let stereo = (ed.v(bp(b, bk::STEREO)) as i32).clamp(0, 5);
    let mut area = gfx::reduced(body, 4.0, 2.0);
    let gap = 8.0;
    let gw = ((area.2 - gap) * 0.588).round();
    let global = take_left(&mut area, gw);
    take_left(&mut area, gap);
    let band = area;
    ui.section(s, global, "GLOBAL SPLIT ENGINE", p.stereo, "Transient / Tonal Engine");
    // Items: source + solo keys (120), three knobs (84 each), the balance meter (108).
    let mut items = gfx::reduced((global.0, global.1 + 30.0, global.2, global.3 - 34.0), 10.0, 0.0);
    let stack = take_left(&mut items, 120.0);
    let solo = (ed.v(g::SPLIT_SOLO) as i32).clamp(0, 2);
    let (h, total) = (24.0, 58.0);
    let mut st = (stack.0, stack.1 + ((stack.3 - total) * 0.5).max(0.0), stack.2, total);
    ui.cycle(s, take_top(&mut st, h), g::SPLIT_SOURCE, "SOURCE", true, false, true, 0, "Split source preset: scales the separation decision for the material");
    take_top(&mut st, 10.0);
    let mut row = take_top(&mut st, h);
    let half = row.2 * 0.5;
    ui.pill(s, take_left(&mut row, half), "SOLO T", solo == 1, p.split_trans, true, Hit::Action(A_SOLO_T), "Hear only the transient stream");
    ui.pill(s, row, "SOLO S", solo == 2, p.split_tonal, true, Hit::Action(A_SOLO_S), "Hear only the tonal stream");
    for (param, label, kind, tip) in [(g::SPLIT_SEPARATION, "SEPARATION", Kind::Attenuation, "How strong a case a bin needs to count as transient"), (g::SPLIT_DECAY, "DECAY", Kind::Attenuation, "How long a bin stays in the transient stream after its onset"), (g::SPLIT_SMOOTHING_MS, "SMOOTH", Kind::TimeMs, "Slows the mask, mostly on the way out of the transient stream")] {
        let cell = take_left(&mut items, 84.0);
        ui.knob(s, gfx::centred(cell, 80.0, cell.3.min(118.0)), param, label, kind, p.stereo, true, tip);
    }
    let meter = gfx::reduced(take_left(&mut items, 108.0), 2.0, 2.0);
    paint_split_meter(s, &p, meter, ed.split_meter);
    ui.section(s, band, &format!("BAND {} SPLIT", b + 1), accent, STEREO_MODES[stereo as usize]);
    let mut bi = gfx::reduced((band.0, band.1 + 30.0, band.2, band.3 - 34.0), 10.0, 0.0);
    let t = take_left(&mut bi, 62.0);
    ui.toggle(s, gfx::centred(t, 58.0, 30.0), bp(b, bk::SPLIT_ON), "SPLIT ON", accent, true, "Split this band into a transient and a tonal gain");
    for (param, label, kind, col) in [(bp(b, bk::SPLIT_TRANS), "TRANSIENT", Kind::Gain, p.split_trans), (bp(b, bk::SPLIT_TAIL), "TONAL", Kind::Gain, p.split_tonal), (bp(b, bk::PHASE), "PHASE", Kind::Attenuation, p.stereo)] {
        let cell = take_left(&mut bi, 84.0);
        ui.knob(s, gfx::centred(cell, 80.0, cell.3.min(118.0)), param, label, kind, col, true, "");
    }
}

fn paint_split_meter(s: &mut Scene, p: &theme::Palette, b: R, m: [f32; 3]) {
    gfx::fill_round(s, b, 4.0, C(0xff14191d));
    gfx::stroke_round(s, b, 4.0, C(0xff283138), 1.0);
    let start = b.1 + ((b.3 - 58.0) * 0.5).max(2.0);
    gfx::text(s, (b.0, start, b.2, 11.0), "SPLIT BALANCE", 8.5, C(0xff8faab3), Align::Centre);
    let (bar_h, label_w) = (9.0, 34.0);
    let bar_x = b.0 + label_w + 6.0;
    let bar_w = (b.2 - label_w - 14.0).max(10.0);
    for (i, (label, col, v)) in [("TRANS", p.split_trans, m[0]), ("TONAL", p.split_tonal, m[1])].iter().enumerate() {
        let y = start + 14.0 + 13.0 * i as f32;
        gfx::text(s, (b.0 + 6.0, y - 1.0, label_w, bar_h), label, 8.0, *col, Align::Left);
        gfx::fill_round(s, (bar_x, y, bar_w, bar_h), 2.0, C(0xff1c2328));
        let fw = bar_w * v.clamp(0.0, 1.0);
        if fw > 1.0 {
            gfx::fill_round(s, (bar_x, y, fw, bar_h), 2.0, *col);
        }
    }
    let y = start + 41.0;
    gfx::text(s, (b.0 + 6.0, y - 2.0, label_w, 10.0), "RATIO", 7.5, C(0xff8faab3), Align::Left);
    s.fill_round(gfx::rect((bar_x, y, bar_w, 6.0)), 3.0, alpha(p.split_trans, 0.45), alpha(p.split_tonal, 0.45), false);
    gfx::vline(s, bar_x + bar_w * 0.5, y - 1.0, y + 7.0, alpha(C(0xffffffff), 0.4));
    let nx = bar_x + bar_w * (1.0 - m[2].clamp(0.0, 1.0));
    gfx::ellipse(s, (nx - 3.5, y - 0.5, 7.0, 7.0), C(0xffffffff));
    gfx::stroke_ellipse(s, (nx - 3.5, y - 0.5, 7.0, 7.0), C(0xff121619), 1.2);
}

fn paint_spec(ed: &OpenEqEditor, s: &mut Scene, ui: &mut Ui, body: R) {
    let b = ed.graph.selected;
    let p = ui.p;
    let acc = C(0xffb58cff);
    gfx::fill_round(s, body, 5.0, p.panel_bottom);
    gfx::text(s, (body.0 + 12.0, body.1 + 4.0, 200.0, 18.0), "RESONANCE SUPPRESSOR", 12.0, p.text_bright, Align::Left);
    let active = ed.v(g::SPECTRAL_AMOUNT) > 1.0e-4;
    gfx::text(s, (body.0 + 214.0, body.1 + 5.0, (body.2 - 214.0 - 270.0).max(10.0), 16.0), if active { "ON / ADDS LATENCY" } else { "OFF / RAISE DEPTH TO SWITCH ON" }, 9.0, if active { acc } else { p.text_std }, Align::Left);
    gfx::hline(s, body.1 + 27.0, body.0 + 12.0, body.0 + body.2 - 12.0, alpha(acc, 0.2));
    let mut area = gfx::reduced(body, 10.0, 6.0);
    let mut header = take_top(&mut area, 26.0);
    ui.toggle(s, gfx::reduced(take_right(&mut header, 62.0), 0.0, 1.0), g::SPECTRAL_DELTA, "DELTA", acc, true, "Hear only what is being removed");
    take_right(&mut header, 6.0);
    ui.toggle(s, gfx::reduced(take_right(&mut header, 62.0), 0.0, 1.0), g::SPECTRAL_HARD, "HARD", acc, true, "No ceiling on the cuts");
    take_right(&mut header, 6.0);
    ui.toggle(s, gfx::reduced(take_right(&mut header, 48.0), 0.0, 1.0), g::SPECTRAL_SIDECHAIN, "SC", acc, true, "Detect from the sidechain input");
    take_right(&mut header, 6.0);
    ui.toggle(s, gfx::reduced(take_right(&mut header, 52.0), 0.0, 1.0), g::SPECTRAL_M_S, "M/S", acc, true, "Detect and cut in mid and side");
    let knobs: [(usize, String, Kind); 11] = [
        (g::SPECTRAL_AMOUNT, "DEPTH".into(), Kind::Attenuation),
        (g::SPECTRAL_SHARP, "SHARP".into(), Kind::Attenuation),
        (g::SPECTRAL_SELECT, "SELECT".into(), Kind::Attenuation),
        (g::SPECTRAL_ATTACK, "ATTACK".into(), Kind::SpecAttack),
        (g::SPECTRAL_RELEASE, "RELEASE".into(), Kind::SpecRelease),
        (g::SPECTRAL_THRESH, "FLOOR".into(), Kind::WholeDb),
        (g::SPECTRAL_FREQ, "FREQ".into(), Kind::Frequency),
        (g::SPECTRAL_OCT, "WIDTH".into(), Kind::SpecWidth),
        (g::SPECTRAL_LINK, "LINK".into(), Kind::Attenuation),
        (g::SPECTRAL_MIX, "MIX".into(), Kind::Attenuation),
        (bp(b, bk::SUPPRESS), format!("FOCUS B{}", b + 1), Kind::Focus),
    ];
    let cw = area.2 / knobs.len() as f32;
    for (i, (param, label, kind)) in knobs.iter().enumerate() {
        let cell = (area.0 + cw * i as f32, area.1, cw, area.3);
        ui.knob(s, gfx::centred(cell, 80f32.min(cell.2 - 2.0), 118f32.min(cell.3)), *param, label, *kind, acc, true, "");
    }
}

pub const CARD_W: f32 = 104.0;
pub const CARD_GAP: f32 = 6.0;

pub fn used_bands(ed: &OpenEqEditor) -> Vec<usize> {
    (0..NUM_BANDS).filter(|&i| ed.v(bp(i, bk::ACTIVE)) > 0.5 || ed.v(bp(i, bk::SHOWN)) > 0.5).collect()
}

pub fn card_rect(body: R, k: usize, scroll: f32) -> R {
    (body.0 + 8.0 + k as f32 * (CARD_W + CARD_GAP) - scroll, body.1 + 8.0, CARD_W, body.3 - 16.0)
}

fn paint_list(ed: &OpenEqEditor, s: &mut Scene, ui: &mut Ui, body: R) {
    gfx::fill(s, body, C(0xff0d1114));
    let used = used_bands(ed);
    s.clip_round(gfx::rect(body), 0.0);
    for (k, &i) in used.iter().enumerate() {
        let r = card_rect(body, k, ed.list_scroll);
        let col = theme::band_colour(i);
        let active = ed.v(bp(i, bk::ACTIVE)) > 0.5;
        let ty = FilterType::from_index(ed.v(bp(i, bk::TYPE)) as i32);
        let stereo = (ed.v(bp(i, bk::STEREO)) as i32).clamp(0, 5);
        gfx::fill_round(s, r, 5.0, alpha(C(0xff1a2226), if active { 1.0 } else { 0.55 }));
        gfx::fill_round(s, (r.0, r.1, r.2, 18.0), 5.0, alpha(col, if active { 0.85 } else { 0.35 }));
        gfx::fill(s, (r.0, r.1 + 12.0, r.2, 6.0), alpha(col, if active { 0.85 } else { 0.35 }));
        let selected = i == ed.graph.selected;
        let drop = ed.list_drop == Some(k);
        gfx::stroke_round(s, r, 5.0, if selected { C(0xffffffff) } else if drop { col } else { alpha(C(0xff000000), 0.4) }, if selected || drop { 1.6 } else { 1.0 });
        gfx::text(s, (r.0 + 6.0, r.1, r.2 - 32.0, 18.0), &format!("{}  {}", i + 1, FILTER_TYPES[ty as usize]), 10.0, C(0xff000000), Align::Left);
        let power = (r.0 + r.2 - 18.0, r.1 + 3.0, 14.0, 14.0);
        gfx::ellipse(s, gfx::reduced(power, 3.0, 3.0), if active { C(0xffffd060) } else { alpha(C(0xffffffff), 0.25) });
        gfx::text(s, (r.0 + r.2 - 30.0, r.1 + r.3 - 16.0, 26.0, 12.0), ["", "M", "S", "L", "R", "MS"][stereo as usize], 9.0, col, Align::Right);
        let gm = rm::uses_gain(ty);
        let qm = rm::uses_q(ty);
        let sm = rm::uses_slope(ty);
        let sn = ed.v(bp(i, bk::SLOPE_N));
        let rows = [
            ("F", format!("{} Hz", fmt::frequency(ed.v(bp(i, bk::FREQ)))), true),
            ("G", if gm { format!("{} dB", fmt::gain_db(ed.v(bp(i, bk::GAIN)))) } else { "--".into() }, gm),
            ("Q", if qm { fmt::q_factor(ed.v(bp(i, bk::Q))) } else { "--".into() }, qm),
            ("S", if !sm { "--".into() } else if rm::slope_is_attenuation(ty) { format!("Att {}", fmt::percent(sn * 100.0)) } else { fmt::slope(sn) }, sm),
        ];
        for (ri, (k1, v1, en)) in rows.iter().enumerate() {
            let y = r.1 + 24.0 + ri as f32 * 16.0;
            gfx::text(s, (r.0 + 6.0, y, 10.0, 14.0), k1, 9.5, alpha(C(0xffffffff), if *en { 0.55 } else { 0.22 }), Align::Left);
            gfx::text(s, (r.0 + 18.0, y, r.2 - 22.0, 14.0), v1, 10.0, alpha(C(0xffffffff), if *en { 0.92 } else { 0.3 }), Align::Left);
        }
    }
    s.pop_clip();
    if used.is_empty() {
        gfx::text(s, gfx::reduced(body, 12.0, 0.0), "Double-click here to add a band", 12.0, C(0xff8a949b), Align::Left);
    }
    ui.add_button_region(body, B_LIST_AREA, "Band list: click to select, drag to reorder, double-click to edit, right-click for the band menu");
}

/// The settings sheet: one line per setting.
#[derive(Clone, Copy)]
pub enum Row {
    Toggle(&'static str, &'static str, bool),
    Combo(&'static str, &'static str, &'static [&'static str], i32),
    Slider(&'static str, &'static str, f32, f32, &'static str, f32),
    Button(&'static str, i32),
    Header(&'static str),
}

pub const MODIFIERS: [&str; 5] = ["None", "Shift", "Ctrl", "Alt", "Command"];
pub const MOD_FLAGS: [i32; 5] = [0, 1, 2, 4, 8];

pub fn flags_to_index(f: i32) -> i32 {
    MOD_FLAGS.iter().position(|&x| x == f).unwrap_or(0) as i32
}

pub fn settings_rows() -> Vec<Row> {
    use settings::*;
    vec![
        Row::Toggle("Reverse mouse wheel direction on knobs and the graph", "reverseWheel", reverse_wheel()),
        Row::Combo("Fine-tune modifier", "fineTuneModifier", &MODIFIERS, flags_to_index(fine_tune_modifier())),
        Row::Combo("Wheel invert modifier (reverses the wheel)", "wheelInvertModifier", &MODIFIERS, flags_to_index(wheel_invert_modifier())),
        Row::Combo("Click knob to reset with", "knobResetModifier", &MODIFIERS, flags_to_index(knob_reset_modifier())),
        Row::Combo("Double-click on a knob", "knobDoubleClickAction", &["Reset to default", "Type a value"], knob_double_click_action()),
        Row::Toggle("Ctrl/Command + right-click on a band deletes it", "ctrlRightClickDeletesBand", ctrl_right_click_deletes_band()),
        Row::Toggle("Double right-click on empty graph enables spectrum grab", "doubleRightClickGrab", double_right_click_grab()),
        Row::Combo("New band stereo mode", "newBandStereoRule", &["Always last created", "By selection", "Always default"], new_band_stereo_rule()),
        Row::Combo("Default stereo mode", "defaultStereoMode", &STEREO_MODES, default_stereo_mode()),
        Row::Slider("Knob drag speed", "knobDragSpeed", 25.0, 400.0, "%", knob_drag_speed()),
        Row::Slider("Knob wheel speed", "knobWheelSpeed", 25.0, 400.0, "%", knob_wheel_speed()),
        Row::Slider("Frequency drag speed", "knobSpeed.0.drag", 10.0, 400.0, "%", knob_speed_factor(0, false) * 100.0),
        Row::Slider("Frequency wheel speed", "knobSpeed.0.wheel", 10.0, 400.0, "%", knob_speed_factor(0, true) * 100.0),
        Row::Slider("Gain drag speed", "knobSpeed.1.drag", 10.0, 400.0, "%", knob_speed_factor(1, false) * 100.0),
        Row::Slider("Gain wheel speed", "knobSpeed.1.wheel", 10.0, 400.0, "%", knob_speed_factor(1, true) * 100.0),
        Row::Slider("Q drag speed", "knobSpeed.2.drag", 10.0, 400.0, "%", knob_speed_factor(2, false) * 100.0),
        Row::Slider("Q wheel speed", "knobSpeed.2.wheel", 10.0, 400.0, "%", knob_speed_factor(2, true) * 100.0),
        Row::Toggle("Gain knob limited to the displayed dB range", "gainKnobFollowsDisplayRange", gain_knob_follows_display_range()),
        Row::Toggle("Gain knob speed follows the displayed dB range", "gainKnobSpeedFollowsDisplayRange", gain_knob_speed_follows_display_range()),
        Row::Toggle("Show band numbers on the graph", "showBandNumbers", show_band_numbers()),
        Row::Toggle("Show cursor axes with frequency and gain", "showCursorAxes", show_cursor_axes()),
        Row::Slider("Spectrum centre frequency (analyzer tilt pivot)", "spectrumCentreHz", 20.0, 20000.0, " Hz", spectrum_centre_hz()),
        Row::Toggle("Show a remove button on the floating band controller", "showFloatingRemoveButton", show_floating_remove_button()),
        Row::Toggle("Show readout for the selected band", "showSelectedBandInfo", show_selected_band_info()),
        Row::Combo("Floating band controller", "floatingController", &["All", "Monitor only", "Off"], floating_controller()),
        Row::Combo("Analyzer refresh", "analyzerRefreshHz", &["15 Hz", "30 Hz", "60 Hz"], match analyzer_refresh_hz() { 15 => 0, 60 => 2, _ => 1 }),
        Row::Combo("GUI scale", "guiScalePercent", &["80%", "90%", "100%", "110%", "125%", "150%"], [80, 90, 100, 110, 125, 150].iter().position(|&v| v == gui_scale_percent()).unwrap_or(2) as i32),
        Row::Combo("Theme", "theme", &["Graphite", "Light", "High contrast"], theme_index()),
        Row::Button("Save current colours as a theme file...", B_THEME_SAVE),
        Row::Button("Load theme file (.opeq_theme)...", B_THEME_LOAD),
        Row::Header("Favourite types (shown first in the band menu)"),
    ]
}

pub fn paint_settings(ed: &mut OpenEqEditor, s: &mut Scene, ui: &mut Ui, full: R) {
    gfx::fill(s, full, C(0xf20d1114));
    let w = 860f32.min(full.2 - 40.0);
    let panel = ((full.2 - w) * 0.5, 20.0, w, full.3 - 40.0);
    gfx::fill_round(s, panel, 8.0, C(0xff161c20));
    gfx::stroke_round(s, panel, 8.0, C(0xff3a454c), 1.0);
    gfx::text(s, (panel.0 + 20.0, panel.1 + 10.0, 300.0, 24.0), "Settings", 18.0, C(0xffffffff), Align::Left);
    let mut foot = (panel.0 + 20.0, panel.1 + panel.3 - 40.0, panel.2 - 40.0, 28.0);
    ui.button(s, take_right(&mut foot, 90.0), "Close", false, B_SETTINGS_CLOSE, "");
    take_right(&mut foot, 8.0);
    ui.button(s, take_right(&mut foot, 120.0), "Reset Settings", false, B_SETTINGS_RESET, "");
    take_right(&mut foot, 8.0);
    ui.button(s, take_right(&mut foot, 110.0), "Restore Size", false, B_SETTINGS_RESTORE, "");
    let list = (panel.0 + 20.0, panel.1 + 44.0, panel.2 - 40.0, panel.3 - 96.0);
    s.clip_round(gfx::rect(list), 0.0);
    let mut y = list.1 - ed.settings_scroll;
    let ink = alpha(C(0xffffffff), 0.85);
    for (i, row) in settings_rows().iter().enumerate() {
        let line = (list.0, y, list.2, 26.0);
        match row {
            Row::Toggle(label, _, on) => {
                gfx::stroke_round(s, (line.0, line.1 + 6.0, 14.0, 14.0), 2.0, ink, 1.0);
                if *on {
                    gfx::fill_round(s, (line.0 + 3.0, line.1 + 9.0, 8.0, 8.0), 1.0, C(0xff35c6f0));
                }
                gfx::text(s, (line.0 + 22.0, line.1, line.2 - 22.0, 26.0), label, 12.0, ink, Align::Left);
                ui.add_button_region(line, B_SETTING_ROW0 + i as i32, "");
            }
            Row::Combo(label, _, items, idx) => {
                gfx::text(s, (line.0, line.1, 290.0, 26.0), label, 12.0, ink, Align::Left);
                let k = (line.0 + 300.0, line.1 + 2.0, 220.0, 22.0);
                gfx::key(s, k, items.get(*idx as usize).copied().unwrap_or(""), false, C(0xff232b30), C(0xff1d9fc6), C(0xffe6edf0), C(0xffffffff));
                ui.add_button_region(k, B_SETTING_ROW0 + i as i32, "");
            }
            Row::Slider(label, _, lo, hi, unit, v) => {
                gfx::text(s, (line.0, line.1, 290.0, 26.0), label, 12.0, ink, Align::Left);
                let tr = (line.0 + 300.0, line.1 + 11.0, 300.0, 4.0);
                gfx::fill_round(s, tr, 2.0, C(0xff2a3238));
                let log = *hi / lo.max(1.0) > 50.0;
                let t = if log { (v / lo).ln() / (hi / lo).ln() } else { (v - lo) / (hi - lo) };
                let x = tr.0 + tr.2 * t.clamp(0.0, 1.0);
                gfx::fill_round(s, (tr.0, tr.1, x - tr.0, tr.3), 2.0, C(0xff35c6f0));
                gfx::ellipse(s, (x - 6.0, tr.1 - 4.0, 12.0, 12.0), C(0xffe6edf0));
                gfx::text(s, (tr.0 + tr.2 + 10.0, line.1, 120.0, 26.0), &format!("{}{}", fmt::round_to_int(*v), unit), 12.0, ink, Align::Left);
                ui.add_button_region((tr.0 - 6.0, line.1, tr.2 + 12.0, 26.0), B_SETTING_ROW0 + i as i32, "");
            }
            Row::Button(label, id) => {
                ui.button(s, (line.0, line.1 + 2.0, 320.0, 22.0), label, false, *id, "");
            }
            Row::Header(label) => gfx::text(s, line, label, 12.0, ink, Align::Left),
        }
        y += 28.0;
    }
    let fav = settings::favourite_types();
    let cols = 4;
    let col_w = list.2 / cols as f32;
    let rows_needed = FILTER_TYPES.len().div_ceil(cols);
    for (t, name) in FILTER_TYPES.iter().enumerate() {
        let (c, r) = (t / rows_needed, t % rows_needed);
        let cell = (list.0 + c as f32 * col_w, y + r as f32 * 22.0, col_w, 22.0);
        let on = fav.contains(&(t as i32));
        gfx::stroke_round(s, (cell.0, cell.1 + 5.0, 12.0, 12.0), 2.0, ink, 1.0);
        if on {
            gfx::fill_round(s, (cell.0 + 3.0, cell.1 + 8.0, 6.0, 6.0), 1.0, C(0xff35c6f0));
        }
        gfx::text(s, (cell.0 + 18.0, cell.1, cell.2 - 20.0, 22.0), name, 11.0, ink, Align::Left);
        ui.add_button_region(cell, B_FAVOURITE0 + t as i32, "");
    }
    s.pop_clip();
    ed.settings_content_h = (y - list.1 + ed.settings_scroll) + rows_needed as f32 * 22.0;
    ed.settings_list = list;
}
