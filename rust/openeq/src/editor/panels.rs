//! The floating inspector, one dock of constant height: the band strip, the header and the EQ, DYN,
//! SPLIT, RESO, LIST and HARM pages (FloatingInspector, BandControlPanel, DynamicsPanel,
//! SplitGlobalPanel, SpectralPanel, BandListStrip), and the settings sheet (SettingsPanel).

use super::actions::*;
use super::fmt;
use super::gfx::{self, take_left, take_right, take_top, Align, R};
use super::theme::{self, alpha, brighter};
use super::widgets::{Hit, Kind, Region, Ui};
use super::{DynView, OpenEqEditor, Tab};
use crate::dsp::response_model::{self as rm, FilterType};
use crate::params::{band as bk, bp, g, hp, FILTER_TYPES, NUM_BANDS, NUM_HARMONICS, STEREO_MODES};
use crate::settings;
use openplugin::dri::goodlookindri::color::Color as C;
use openplugin::dri::goodlookindri::scene::{Point, Scene};

pub const BAND_STRIP_H: f32 = 26.0;
pub const HEADER_H: f32 = 30.0;
const CHIP_W: f32 = 68.0;
const CHIP_GAP: f32 = 4.0;
/// Height of a card's title row.
const CARD_HEAD: f32 = 30.0;
/// The suppressor's purple.
const RESO: C = C(0xffb58cff);
/// The amber of drive and harmonics.
pub const HARM: C = C(0xfff59e0b);
pub const HARMONICS: [&str; NUM_HARMONICS] = ["2ND", "3RD", "4TH", "5TH"];
/// The dock's pages in tab order: keys 1 to 6 and the buttons from B_TAB0 pick by place here.
pub const TABS: [Tab; 6] = [Tab::Eq, Tab::Dyn, Tab::Split, Tab::Spec, Tab::List, Tab::Harm];

/// Any of the four harmonic amounts from parameter `first` is above 0.
pub fn harmonics_on(v: impl Fn(usize) -> f32, first: usize) -> bool {
    (first..first + NUM_HARMONICS).any(|i| v(i) > 0.0)
}

pub fn inspector_body(r: R) -> R {
    gfx::reduced((r.0, r.1 + BAND_STRIP_H + HEADER_H, r.2, (r.3 - BAND_STRIP_H - HEADER_H).max(0.0)), 6.0, 4.0)
}

fn accent_for(ed: &OpenEqEditor, b: usize) -> C {
    theme::accent_for_stereo_mode(ed.v(bp(b, bk::STEREO)) as i32)
}

fn hovered(ui: &Ui, r: R) -> bool {
    ui.hover.is_some_and(|(x, y)| gfx::inside(r, x, y))
}

/// A small key in the theme's surface colours, for the dock and the settings sheet; `tint` shows on hover.
fn key(ui: &mut Ui, s: &mut Scene, r: R, label: &str, tint: C, id: i32, tip: &str) {
    let hot = hovered(ui, r);
    gfx::fill_round(s, r, 4.0, if hot { theme::lerp(ui.p.surface, tint, 0.22) } else { ui.p.surface });
    gfx::stroke_round(s, r, 4.0, if hot { tint } else { ui.p.border_subtle }, 1.0);
    gfx::text(s, r, label, 11.0, if hot { ui.p.text_bright } else { ui.p.text_std }, Align::Centre);
    ui.add_button_region(r, id, tip);
}

/// Cuts the regions pushed since `from` down to `clip`, so nothing scrolled out of sight takes a click.
fn clip_regions(ui: &mut Ui, from: usize, clip: R) {
    let tail = ui.regions.split_off(from);
    ui.regions.extend(tail.into_iter().filter_map(|mut g| {
        let (x0, y0) = (g.rect.0.max(clip.0), g.rect.1.max(clip.1));
        let (x1, y1) = ((g.rect.0 + g.rect.2).min(clip.0 + clip.2), (g.rect.1 + g.rect.3).min(clip.1 + clip.3));
        g.rect = (x0, y0, x1 - x0, y1 - y0);
        (x1 > x0 && y1 > y0).then_some(g)
    }));
}

/// Fold a translucent black drop shadow into a translucent surface colour: one blend of
/// `fill` over `shadow_alpha` black equals one blend of this colour. Keeps the shadow's visible
/// offset band separate while removing the full-area shadow pass under the panel.
fn shadowed_fill(fill: C, shadow_alpha: f32) -> C {
    let b = alpha(C(0xff000000), shadow_alpha).alpha_f();
    let a = fill.alpha_f();
    let a2 = 1.0 - (1.0 - b) * (1.0 - a);
    let ab = (a2 * 255.0).round().clamp(0.0, 255.0) as u32;
    let aq = (ab as f32 / 255.0).max(1.0e-3);
    let ch = |v: u8| ((v as f32) * a / aq).round().clamp(0.0, 255.0) as u32;
    C((ab << 24) | (ch(fill.r()) << 16) | (ch(fill.g()) << 8) | ch(fill.b()))
}

pub fn paint_inspector(ed: &mut OpenEqEditor, s: &mut Scene, ui: &mut Ui, r: R) {
    // The dock's first region, under all its others: a click on its padding never reaches the graph.
    ui.add_button_region(r, B_INSPECTOR_BG, "");
    let b = ed.graph.selected;
    let dyn_on = ed.v(bp(b, bk::DYN_ON)) > 0.5;
    let split_on = ed.v(bp(b, bk::SPLIT_ON)) > 0.5;
    let accent = if split_on { ui.p.split_trans } else if dyn_on { ui.p.accent_primary } else { ui.p.stereo };
    let open = ed.inspector_open;
    let lit = open || hovered(ui, r);
    let shadow_a = if open { 0.55 } else { 0.35 };
    // The shadow sits 3px lower than the panel, so only its bottom band (and rounded bottom corners)
    // shows outside it; the part under the panel is folded into the panel's own fill.
    gfx::fill_round(s, (r.0, r.1 + r.3 - 24.0, r.2, 27.0), 8.0, alpha(C(0xff000000), shadow_a));
    gfx::fill_round(s, r, 7.0, shadowed_fill(ui.p.popover_bg, shadow_a));
    gfx::stroke_ring(s, r, 7.0, if lit { alpha(accent, 0.75) } else { ui.p.border_strong }, if lit { 1.2 } else { 1.0 });
    if !open {
        paint_header(ed, s, ui, r, accent, lit);
        return;
    }
    paint_band_strip(ed, s, ui, r);
    paint_header(ed, s, ui, (r.0, r.1 + BAND_STRIP_H, r.2, HEADER_H), accent, lit);
    gfx::hline(s, r.1 + BAND_STRIP_H + HEADER_H, r.0 + 6.0, r.0 + r.2 - 6.0, ui.p.border_subtle);
    // One body for every page, so the dock keeps its height from tab to tab.
    let body = inspector_body(r);
    match ed.tab {
        Tab::Eq => paint_eq(ed, s, ui, body),
        Tab::Dyn => paint_dyn(ed, s, ui, body),
        Tab::Split => paint_split(ed, s, ui, body),
        Tab::Spec => paint_spec(ed, s, ui, body),
        Tab::List => paint_list(ed, s, ui, body),
        Tab::Harm => paint_harm(ed, s, ui, body),
    }
}

/// Row 0: a chip for each band in use, and the add key, which stays in reach however many there are.
fn paint_band_strip(ed: &mut OpenEqEditor, s: &mut Scene, ui: &mut Ui, r: R) {
    let strip = (r.0 + 6.0, r.1 + 3.0, r.2 - 12.0, BAND_STRIP_H - 4.0);
    // Under the chips, so the wheel scrolls the strip from anywhere on it.
    ui.add_button_region(strip, B_BAND_STRIP_AREA, "Active bands: click to select, right-click for menu, scroll if many");
    let clip = (strip.0, strip.1, strip.2 - 28.0, strip.3);
    let used = used_bands(ed);
    let step = CHIP_W + CHIP_GAP;
    // Bands removed while the strip is scrolled must not leave it empty.
    ed.band_strip_scroll = ed.band_strip_scroll.clamp(0.0, (used.len() as f32 * step - CHIP_GAP - clip.2).max(0.0));
    let first = ui.regions.len();
    s.clip_round(gfx::rect(clip), 0.0);
    for (k, &i) in used.iter().enumerate() {
        let chip = (clip.0 + k as f32 * step - ed.band_strip_scroll, clip.1, CHIP_W, clip.3);
        if chip.0 + chip.2 > clip.0 && chip.0 < clip.0 + clip.2 {
            ui.band_chip(s, chip, i + 1, &fmt::frequency(ed.v(bp(i, bk::FREQ))), theme::band_colour(i), ed.v(bp(i, bk::ACTIVE)) > 0.5, ed.graph.is_selected(i), ed.v(bp(i, bk::DYN_ON)) > 0.5, ed.v(bp(i, bk::SPLIT_ON)) > 0.5, B_BAND_PILL0 + i as i32, "Click to select band, right-click for band menu");
        }
    }
    s.pop_clip();
    clip_regions(ui, first, clip);
    key(ui, s, (strip.0 + strip.2 - 26.0, strip.1, 26.0, strip.3), "+", ui.p.accent_primary, B_BAND_ADD, "Add a new band");
    gfx::hline(s, r.1 + BAND_STRIP_H, r.0 + 6.0, r.0 + r.2 - 6.0, ui.p.border_subtle);
}

/// The header row, which is the whole dock while it is closed: grip, band stepper, tabs and readout.
fn paint_header(ed: &OpenEqEditor, s: &mut Scene, ui: &mut Ui, hr: R, accent: C, lit: bool) {
    let p = ui.p;
    let b = ed.graph.selected;
    let open = ed.inspector_open;
    // Under the row's keys: outside them the row drags the dock, and a click opens or closes it.
    ui.add_button_region(hr, B_INSPECTOR_HEADER, "");
    let mid = hr.1 + hr.3 * 0.5;
    for row in 0..3 {
        for col in 0..2 {
            gfx::ellipse(s, (hr.0 + 7.0 + col as f32 * 3.5, mid - 5.1 + row as f32 * 4.2, 1.8, 1.8), p.text_dim);
        }
    }
    gfx::fill_round(s, (hr.0 + 15.5, hr.1 + 6.0, 5.0, hr.3 - 12.0), 2.0, alpha(accent, if lit { 0.35 } else { 0.20 }));
    gfx::fill_round(s, (hr.0 + 16.8, hr.1 + 7.2, 2.5, hr.3 - 14.4), 1.2, if lit { brighter(accent, 0.2) } else { accent });
    let mut row = (hr.0 + 26.0, hr.1 + 5.0, hr.2 - 32.0, hr.3 - 10.0);
    let (kw, bw) = if open { (20.0, 54.0) } else { (18.0, 52.0) };
    key(ui, s, take_left(&mut row, kw), "<", p.accent_primary, B_PREV_BAND, "Previous band");
    gfx::text(s, take_left(&mut row, bw), &format!("BAND {}", b + 1), 10.5, p.text_bright, Align::Centre);
    key(ui, s, take_left(&mut row, kw), ">", p.accent_primary, B_NEXT_BAND, "Next band");
    take_left(&mut row, 6.0);
    if open {
        // A pill draws inset in its cell, so these cells are taller than the keys beside them.
        let tall = |c: R| (c.0, c.1 - 2.0, c.2, c.3 + 4.0);
        let band_on = ed.v(bp(b, bk::ACTIVE)) >= 0.5;
        ui.toggle(s, tall(take_left(&mut row, 32.0)), bp(b, bk::ACTIVE), "On", accent_for(ed, b), true, "Enable selected band");
        ui.toggle(s, tall(take_left(&mut row, 38.0)), bp(b, bk::SOLO), "Solo", p.warn, band_on, "Solo selected band");
        take_left(&mut row, 2.0);
        key(ui, s, take_left(&mut row, 22.0), "\u{00D7}", p.danger, B_BAND_DEL, "Remove selected band");
        take_left(&mut row, 8.0);
    }
    // Each tab lights in its own colour; a dot shows what is in use on the selected band. The widths
    // are for the open and the closed dock: closed, a pill gives up all but the room its dot needs.
    let tabs = [
        (Tab::Eq, "EQ", (46.0, 34.0), None, p.accent_primary, "Band filter: type, frequency, gain and Q (key 1)"),
        (Tab::Dyn, "DYN", (50.0, 46.0), (ed.v(bp(b, bk::DYN_ON)) > 0.5).then_some(p.accent_primary), p.accent_primary, "Band dynamics (key 2)"),
        (Tab::Split, "SPLIT", (54.0, 52.0), (ed.v(bp(b, bk::SPLIT_ON)) > 0.5).then_some(p.split_trans), p.split_trans, "Transient and tonal split (key 3)"),
        (Tab::Spec, "RESO", (52.0, 50.0), (ed.v(g::SPECTRAL_AMOUNT) > 1.0e-4).then_some(RESO), RESO, "Resonance suppressor (key 4)"),
        (Tab::List, "LIST", (46.0, 36.0), None, p.accent_primary, "Every band as a card"),
        (Tab::Harm, "HARM", (54.0, 50.0), harmonics_on(|i| ed.v(i), hp(b, 0)).then_some(HARM), HARM, "Band harmonics (key 6)"),
    ]
    .map(|(tab, label, (wide, compact), dot, col, tip)| (tab, label, if open { wide } else { compact }, dot, col, tip));
    // Closed, the pills follow the stepper; open, they sit in the middle of the row when there is room.
    let tabs_w = tabs.iter().map(|t| t.2 + 3.0).sum::<f32>() - 3.0;
    let mut x = if open { row.0.max(hr.0 + (hr.2 - tabs_w) * 0.5) } else { row.0 };
    for (i, (tab, label, w, dot, col, tip)) in tabs.into_iter().enumerate() {
        ui.tab_pill(s, (x, row.1, w, row.3), label, ed.tab == tab, dot, col, B_TAB0 + i as i32, tip);
        x += w + 3.0;
    }
    let free = (x + 3.0, hr.1, hr.0 + hr.2 - x - 3.0, hr.3);
    let sum = (free.0, row.1, free.2 - 24.0, row.3);
    if sum.2 > 40.0 {
        gfx::fill_round(s, sum, 4.0, p.readout_fill);
        gfx::stroke_round(s, sum, 4.0, p.border_subtle, 1.0);
        gfx::text(s, gfx::reduced(sum, 6.0, 0.0), &summary(ed), 9.0, p.readout_text, Align::Centre);
    }
    // The chevron points where a click sends the dock: down to close, up to open.
    let (cx, d) = (hr.0 + hr.2 - 13.0, if open { 1.0 } else { -1.0 });
    gfx::polyline(s, &[Point::new(cx - 4.0, mid - 2.0 * d), Point::new(cx, mid + 2.5 * d), Point::new(cx + 4.0, mid - 2.0 * d)], if lit { p.text_bright } else { p.text_std }, 1.75);
    // The row's tip is on its free end only: under a key it would hide the key's own tip.
    ui.add_button_region(free, B_INSPECTOR_HEADER, "Drag to move. Click to open or close. Keys: C or Space toggles, M moves, R resets.");
}

/// The band's dynamics meters: envelope, threshold and gain change, in dB.
fn dyn_meters(ed: &OpenEqEditor, b: usize) -> (f32, f32, f32) {
    ed.sh().map(|sh| (sh.dyn_envelope_db[b].load(), sh.dyn_threshold_db[b].load(), sh.dyn_gain_db[b].load())).unwrap_or((-100.0, -24.0, 0.0))
}

fn summary(ed: &OpenEqEditor) -> String {
    let b = ed.graph.selected;
    match ed.tab {
        Tab::Dyn => {
            let (e, t, gg) = dyn_meters(ed, b);
            format!("E {}  T {}  G {}", fmt::round_to_int(e), fmt::round_to_int(t), fmt::round_to_int(gg))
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
        Tab::Harm => {
            let amounts: Vec<String> = HARMONICS.iter().enumerate().map(|(k, n)| format!("{n} {}", fmt::percent(ed.v(hp(b, k))))).collect();
            amounts.join("  ")
        }
        _ => {
            let t = FILTER_TYPES.get(ed.v(bp(b, bk::TYPE)) as usize).copied().unwrap_or("Bell");
            format!("{}  {}  Q {}  {}", fmt::frequency(ed.v(bp(b, bk::FREQ))), fmt::gain_db(ed.v(bp(b, bk::GAIN))), fmt::q_factor(ed.v(bp(b, bk::Q))), t)
        }
    }
}

/// The part of a card under its title row.
fn inner(card: R) -> R {
    (card.0 + 8.0, card.1 + CARD_HEAD, (card.2 - 16.0).max(0.0), (card.3 - CARD_HEAD - 6.0).max(0.0))
}

/// A switch in a card's title row, `off` in from the card's right edge.
fn header_switch(card: R, off: f32, w: f32) -> R {
    (card.0 + card.2 - 5.0 - off - w, card.1 + 2.0, w, 20.0)
}

/// Cards side by side, each as wide as its count of knobs needs, so every knob of the row gets one size.
fn knob_cards<const N: usize>(area: R, counts: [usize; N]) -> [R; N] {
    let cell = (area.2 - 6.0 * (N as f32 - 1.0) - 16.0 * N as f32) / counts.iter().sum::<usize>() as f32;
    let mut x = area.0;
    let mut cards = counts.map(|n| {
        let w = (n as f32 * cell + 16.0).round();
        x += w + 6.0;
        (x - w - 6.0, area.1, w, area.3)
    });
    // The last card takes what the rounding left.
    cards[N - 1].2 = area.0 + area.2 - cards[N - 1].0;
    cards
}

/// Knobs spread evenly over `area`: param, label, kind, accent, enabled, tip. `compact` for the dense
/// cards, whose knobs stop growing sooner, so they come out one size on every page of a wide dock.
fn knob_row(ui: &mut Ui, s: &mut Scene, area: R, compact: bool, knobs: &[(usize, &str, Kind, C, bool, &str)]) {
    let cw = area.2 / knobs.len() as f32;
    for (i, &(param, label, kind, accent, enabled, tip)) in knobs.iter().enumerate() {
        let w = (cw - 4.0).min(if compact { 66.0 } else { 88.0 });
        let cell = gfx::centred((area.0 + cw * i as f32, area.1, cw, area.3), w, area.3.min(w + 30.0).min(112.0));
        if compact {
            ui.compact_knob(s, cell, param, label, kind, accent, enabled, tip);
        } else {
            ui.knob(s, cell, param, label, kind, accent, enabled, tip);
        }
    }
}

fn paint_eq(ed: &OpenEqEditor, s: &mut Scene, ui: &mut Ui, body: R) {
    let b = ed.graph.selected;
    let accent = accent_for(ed, b);
    let stereo = (ed.v(bp(b, bk::STEREO)) as i32).clamp(0, 5);
    let ty = FilterType::from_index(ed.v(bp(b, bk::TYPE)) as i32);
    let band_on = ed.v(bp(b, bk::ACTIVE)) >= 0.5;
    let mut area = body;
    let card = take_left(&mut area, 214.0);
    take_left(&mut area, 8.0);
    ui.card(s, card, "FILTER & ROUTING", accent, STEREO_MODES[stereo as usize]);
    // Three rows (26, 26, 24) and two gaps of 8, centred in the card.
    let mut col = inner(card);
    let pad = ((col.3 - 92.0) * 0.5).max(0.0);
    take_top(&mut col, pad);
    ui.inline_choice(s, take_top(&mut col, 26.0), bp(b, bk::TYPE), "TYPE", true, band_on, CYCLE_TYPE, "Filter type, grouped by family");
    take_top(&mut col, 8.0);
    ui.inline_choice(s, take_top(&mut col, 26.0), bp(b, bk::STEREO), "STEREO", false, band_on, 0, "Stereo placement");
    take_top(&mut col, 8.0);
    let mut quick = take_top(&mut col, 24.0);
    let half = quick.2 * 0.5;
    ui.pill(s, take_left(&mut quick, half), "DYN", ed.v(bp(b, bk::DYN_ON)) > 0.5, ui.p.accent_primary, band_on && rm::supports_dynamics(ty), Hit::Action(A_DYN_D), "Dynamic EQ for the selected band. Switches inspector to Dynamics.");
    ui.pill(s, quick, "SPLIT", ed.v(bp(b, bk::SPLIT_ON)) > 0.5, ui.p.split_trans, band_on, Hit::Action(A_SPLIT_QUICK), "Split this band into a transient and a tonal gain");
    ui.card(s, area, "EQUALIZER", accent, "");
    let pan_matters = band_on && (stereo == 0 || stereo == 5);
    let atten = rm::slope_is_attenuation(ty);
    let mode = ed.v(g::PROCESSING_MODE) as i32;
    knob_row(ui, s, inner(area), false, &[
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
    // The detector page is marked when it holds anything other than its defaults.
    let custom = ed.v(bp(b, bk::DYN_SRC)) as i32 != 0 || !linked || ed.v(bp(b, bk::DYN_BLEND)) > 0.5;
    let mut area = body;
    let mut bar = take_top(&mut area, 24.0);
    take_top(&mut area, 4.0);
    ui.toggle(s, take_left(&mut bar, 94.0), bp(b, bk::DYN_ON), "DYNAMICS", accent, band_on && supports, "Enable dynamic processing for the selected band.");
    let det = gfx::reduced(take_right(&mut bar, 98.0), 1.0, 2.0);
    let main = gfx::reduced(take_right(&mut bar, 64.0), 1.0, 2.0);
    ui.tab_pill(s, main, "Main", ed.dyn_view == DynView::Main, None, ui.p.accent_primary, B_DYN_VIEW0, "Threshold, the Below and Above curves, and timing");
    ui.tab_pill(s, det, if custom { "Detector / SC \u{2022}" } else { "Detector / SC" }, ed.dyn_view == DynView::Detector, None, ui.p.accent_primary, B_DYN_VIEW0 + 1, "Detector filter, sidechain source and relative detection");
    let (env, thr, gr) = dyn_meters(ed, b);
    let text = if live { format!("Env {env:.1} dB  |  Thr {thr:.1} dB  |  GR {gr:.1} dB") } else { "Dynamics bypassed".into() };
    gfx::text(s, gfx::reduced(bar, 8.0, 0.0), &text, 9.5, if live { ui.p.text_std } else { ui.p.text_dim }, Align::Left);
    if ed.dyn_view == DynView::Main {
        // About 27%, 19%, 19% and 35% of the width: eleven knobs of one size.
        let [thresh, bl, ab, timing] = knob_cards(area, [3, 2, 2, 4]);
        ui.card(s, thresh, "THRESHOLD", accent, "");
        ui.card(s, bl, "BELOW", accent, "");
        ui.card(s, ab, "ABOVE", accent, "");
        ui.card(s, timing, "TIMING", accent, "");
        ui.toggle(s, header_switch(bl, 0.0, 36.0), bp(b, bk::DYN_BELOW_ON), "ON", accent, live, "Apply the Below panel: gain change below the threshold");
        ui.toggle(s, header_switch(ab, 0.0, 36.0), bp(b, bk::DYN_ABOVE_ON), "ON", accent, live, "Apply the Above panel: gain change above the threshold");
        ui.toggle(s, header_switch(timing, 42.0, 46.0), bp(b, bk::DYN_AUTO), "AUTO", accent, live, "Automatic timing and threshold: 8 ms attack, 140 ms release, threshold 8 dB above the broadband level.");
        ui.toggle(s, header_switch(timing, 0.0, 42.0), g::LOOKAHEAD_ON, "GLB", accent, live, "Global lookahead. The audio runs 20 ms late, and dynamic bands detect ahead by GLB MS.");
        knob_row(ui, s, inner(thresh), true, &[
            (bp(b, bk::DYN_THRESH), "THRESH", Kind::Db, accent, live, "Shared threshold for the Below and Above panels."),
            (bp(b, bk::DYN_KNEE), "KNEE", Kind::Db, accent, live, "Soft knee width in dB. Zero is a hard threshold."),
            (bp(b, bk::DYN_TRANS), "ONSETS", Kind::Level, accent, live, "Transient weight. Zero uses the normal envelope. Higher values follow attacks faster."),
        ]);
        knob_row(ui, s, inner(bl), true, &[
            (bp(b, bk::DYN_BELOW_RANGE), "RANGE", Kind::Db, accent, live && below, "Largest gain change below the threshold. The sign sets the direction."),
            (bp(b, bk::DYN_BELOW_RATIO), "RATIO", Kind::Ratio, accent, live && below, "Below threshold expansion/compression ratio. 1:1 is unexpanded, 2:1, 4:1 etc."),
        ]);
        knob_row(ui, s, inner(ab), true, &[
            (bp(b, bk::DYN_ABOVE_RANGE), "RANGE", Kind::Db, accent, live && above, "Largest gain change above the threshold. The sign sets the direction."),
            (bp(b, bk::DYN_ABOVE_RATIO), "RATIO", Kind::Ratio, accent, live && above, "Above threshold compression ratio. 1:1 is uncompressed, 2:1, 4:1, inf:1 is limiting."),
        ]);
        knob_row(ui, s, inner(timing), true, &[
            (bp(b, bk::DYN_ATK), "ATTACK", Kind::TimeMs, accent, live, "Attack time"),
            (bp(b, bk::DYN_REL), "RELEASE", Kind::TimeMs, accent, live, "Release time"),
            (bp(b, bk::DYN_AHEAD), "AHEAD", Kind::TimeMs, accent, live, "Band lookahead up to 20 ms. Any amount uses a fixed 20 ms delay."),
            (g::LOOKAHEAD_MS, "GLB MS", Kind::TimeMs, accent, live, "Global lookahead time, 0 to 20 ms. Used while GLB is on."),
        ]);
    } else {
        let left_w = ((area.2 - 8.0) * 0.48).round();
        let det = take_left(&mut area, left_w);
        take_left(&mut area, 8.0);
        let rel = area;
        ui.card(s, det, "DETECTOR FILTER", accent, "");
        ui.card(s, rel, "RELATIVE EQ", accent, "");
        ui.toggle(s, header_switch(det, 56.0, 46.0), bp(b, bk::DYN_DET_LINK), "LINK", accent, live, "Detector follows this band's frequency and Q. Turn off to use the detect FREQ and Q.");
        ui.pill(s, header_switch(det, 0.0, 56.0), "LISTEN", ed.listen, accent, live, Hit::Action(A_LISTEN), "Hear the detector band-pass. This is temporary and is not saved.");
        ui.toggle(s, header_switch(rel, 0.0, 46.0), bp(b, bk::DYN_REL_FREE), "FREE", accent, live, "Free relative: compare against a band-pass at the relative FREQ and Q instead of the whole signal.");
        // In each card: the source choice on the left, its knobs on the right. The relative card is
        // the tighter of the two, so its knob cell is the one both use.
        let (mut di, mut ri) = (inner(det), inner(rel));
        let cell = ((ri.2 - 126.0) / 3.0).max(0.0);
        let src = gfx::centred(take_left(&mut di, 126.0), 126.0, 26.0);
        ui.inline_choice(s, src, bp(b, bk::DYN_SRC), "Source", false, live, 0, "Detect channel: Follow the band's stereo placement, a fixed channel, or the sidechain");
        knob_row(ui, s, take_right(&mut di, 2.0 * cell), true, &[
            (bp(b, bk::DYN_DET_FREQ), "FREQ", Kind::Frequency, accent, live && !linked, "Detector frequency"),
            (bp(b, bk::DYN_DET_Q), "Q", Kind::Q, accent, live && !linked, "Detector Q"),
        ]);
        let src = gfx::centred(take_left(&mut ri, 126.0), 126.0, 26.0);
        ui.inline_choice(s, src, bp(b, bk::DYN_REL_SRC), "Source", false, live, 0, "Relative channel: energy, a fixed channel, or the sidechain");
        knob_row(ui, s, ri, true, &[
            (bp(b, bk::DYN_BLEND), "REL", Kind::Level, accent, live, "Relative detection. Zero compares against nothing; 100% uses only the level relative to the reference."),
            (bp(b, bk::DYN_REL_FREQ), "FREQ", Kind::Frequency, accent, live && rel_free, "Relative frequency"),
            (bp(b, bk::DYN_REL_Q), "Q", Kind::Q, accent, live && rel_free, "Relative Q"),
        ]);
    }
}

fn paint_split(ed: &OpenEqEditor, s: &mut Scene, ui: &mut Ui, body: R) {
    let b = ed.graph.selected;
    let p = ui.p;
    let accent = accent_for(ed, b);
    let stereo = (ed.v(bp(b, bk::STEREO)) as i32).clamp(0, 5);
    let mode = ed.v(g::PROCESSING_MODE) as i32;
    let mut area = body;
    let band_w = ((area.2 - 8.0) * 0.38).round();
    let band = take_left(&mut area, band_w);
    take_left(&mut area, 8.0);
    let global = area;
    ui.card(s, band, &format!("BAND {} SPLIT", b + 1), accent, STEREO_MODES[stereo as usize]);
    ui.toggle(s, header_switch(band, 0.0, 36.0), bp(b, bk::SPLIT_ON), "ON", accent, true, "Split this band into a transient and a tonal gain");
    knob_row(ui, s, inner(band), false, &[
        (bp(b, bk::SPLIT_TRANS), "TRANSIENT", Kind::Gain, p.split_trans, true, "Transient gain for this band, added to the band gain"),
        (bp(b, bk::SPLIT_TAIL), "TONAL", Kind::Gain, p.split_tonal, true, "Tonal gain for this band, added to the band gain"),
        (bp(b, bk::PHASE), "PHASE", Kind::Attenuation, p.stereo, mode != 0, "Free phase (kernel modes): 0 linear, +1 minimum phase, -1 inverse phase for this band"),
    ]);
    ui.card(s, global, "GLOBAL SPLIT ENGINE", p.stereo, "GLOBAL");
    let mut items = inner(global);
    // Left: the source and the solo keys, a stack of caption 12, key 24, gap 8, keys 24.
    let stack = take_left(&mut items, 114.0);
    let mut st = gfx::centred(stack, stack.2, 68f32.min(stack.3));
    gfx::text(s, take_top(&mut st, 12.0), "SOURCE", 8.5, p.text_dim, Align::Left);
    ui.inline_choice(s, take_top(&mut st, 24.0), g::SPLIT_SOURCE, "", false, true, 0, "Split source preset: scales the separation decision for the material");
    take_top(&mut st, 8.0);
    let solo = (ed.v(g::SPLIT_SOLO) as i32).clamp(0, 2);
    let half = st.2 * 0.5;
    ui.pill(s, take_left(&mut st, half), "SOLO T", solo == 1, p.split_trans, true, Hit::Action(A_SOLO_T), "Hear only the transient stream");
    ui.pill(s, st, "SOLO S", solo == 2, p.split_tonal, true, Hit::Action(A_SOLO_S), "Hear only the tonal stream");
    take_left(&mut items, 6.0);
    let meter = take_right(&mut items, 104.0);
    take_right(&mut items, 6.0);
    // At the dock's narrowest the knob cells cannot hold the long label.
    let sep = if gfx::text_width("SEPARATION", 10.0) > items.2 / 3.0 - 6.0 { "SEPAR." } else { "SEPARATION" };
    knob_row(ui, s, items, true, &[
        (g::SPLIT_SEPARATION, sep, Kind::Attenuation, p.stereo, true, "How strong a case a bin needs to count as transient"),
        (g::SPLIT_DECAY, "DECAY", Kind::Attenuation, p.stereo, true, "How long a bin stays in the transient stream after its onset"),
        (g::SPLIT_SMOOTHING_MS, "SMOOTH", Kind::TimeMs, p.stereo, true, "Slows the mask, mostly on the way out of the transient stream"),
    ]);
    paint_split_meter(s, &p, gfx::reduced(meter, 0.0, 2.0), ed.split_meter);
}

fn paint_split_meter(s: &mut Scene, p: &theme::Palette, b: R, m: [f32; 3]) {
    gfx::fill_round(s, b, 4.0, p.surface);
    gfx::stroke_round(s, b, 4.0, p.border_subtle, 1.0);
    let start = b.1 + ((b.3 - 58.0) * 0.5).max(2.0);
    gfx::text(s, (b.0, start, b.2, 11.0), "SPLIT BALANCE", 8.5, p.text_dim, Align::Centre);
    let (bar_h, label_w) = (9.0, 34.0);
    let bar_x = b.0 + label_w + 6.0;
    let bar_w = (b.2 - label_w - 14.0).max(10.0);
    for (i, (label, col, v)) in [("TRANS", p.split_trans, m[0]), ("TONAL", p.split_tonal, m[1])].iter().enumerate() {
        let y = start + 14.0 + 13.0 * i as f32;
        gfx::text(s, (b.0 + 6.0, y - 1.0, label_w, bar_h), label, 8.0, theme::accent_text(*col, 0.0), Align::Left);
        gfx::fill_round(s, (bar_x, y, bar_w, bar_h), 2.0, p.readout_fill);
        let fw = bar_w * v.clamp(0.0, 1.0);
        if fw > 1.0 {
            gfx::fill_round(s, (bar_x, y, fw, bar_h), 2.0, *col);
        }
    }
    let y = start + 41.0;
    gfx::text(s, (b.0 + 6.0, y - 2.0, label_w, 10.0), "RATIO", 8.0, p.text_dim, Align::Left);
    s.fill_round(gfx::rect((bar_x, y, bar_w, 6.0)), 3.0, alpha(p.split_trans, 0.45), alpha(p.split_tonal, 0.45), false);
    gfx::vline(s, bar_x + bar_w * 0.5, y - 1.0, y + 7.0, alpha(p.text_bright, 0.4));
    let nx = bar_x + bar_w * (1.0 - m[2].clamp(0.0, 1.0));
    gfx::ellipse(s, (nx - 3.5, y - 0.5, 7.0, 7.0), p.text_bright);
    gfx::stroke_ellipse(s, (nx - 3.5, y - 0.5, 7.0, 7.0), p.surface, 1.2);
}

fn paint_spec(ed: &OpenEqEditor, s: &mut Scene, ui: &mut Ui, body: R) {
    let b = ed.graph.selected;
    let p = ui.p;
    let band = accent_for(ed, b);
    let active = ed.v(g::SPECTRAL_AMOUNT) > 1.0e-4;
    let mut area = body;
    let mut bar = take_top(&mut area, 24.0);
    take_top(&mut area, 4.0);
    for (param, label, w, tip) in [
        (g::SPECTRAL_DELTA, "DELTA", 56.0, "Hear only what is being removed"),
        (g::SPECTRAL_HARD, "HARD", 52.0, "No ceiling on the cuts"),
        (g::SPECTRAL_SIDECHAIN, "SC", 40.0, "Detect from the sidechain input"),
        (g::SPECTRAL_M_S, "M/S", 46.0, "Detect and cut in mid and side"),
    ] {
        ui.toggle(s, take_right(&mut bar, w), param, label, RESO, true, tip);
        take_right(&mut bar, 6.0);
    }
    let title = "RESONANCE SUPPRESSOR";
    let tw = gfx::text_width(title, 11.0);
    gfx::text(s, (bar.0 + 4.0, bar.1, tw + 2.0, bar.3), title, 11.0, p.text_bright, Align::Left);
    let badge = (bar.0 + tw + 14.0, bar.1 + 5.0, 46.0, bar.3 - 10.0);
    gfx::fill_round(s, badge, 3.0, p.surface);
    gfx::stroke_round(s, badge, 3.0, p.border_subtle, 1.0);
    gfx::text(s, badge, "GLOBAL", 8.0, p.text_dim, Align::Centre);
    let status = (badge.0 + badge.2 + 10.0, bar.1, (bar.0 + bar.2 - badge.0 - badge.2 - 10.0).max(0.0), bar.3);
    gfx::text(s, status, if active { "ON \u{2022} adds latency" } else { "OFF \u{2022} raise Depth" }, 9.5, if active { theme::accent_text(RESO, 0.0) } else { p.text_dim }, Align::Left);
    // 28%, 44% and 28% of the width: eleven knobs of one size.
    let [suppress, envelope, mix] = knob_cards(area, [3, 5, 3]);
    ui.card(s, suppress, "SUPPRESS", RESO, "");
    ui.card(s, envelope, "ENVELOPE & REGION", RESO, "");
    // The last card carries the selected band's colour: its focus knob belongs to that band.
    ui.card(s, mix, &format!("MIX & BAND {}", b + 1), band, "");
    knob_row(ui, s, inner(suppress), true, &[
        (g::SPECTRAL_AMOUNT, "DEPTH", Kind::Attenuation, RESO, true, "How much of each resonance is removed. 0% is off; above that the engine runs and adds latency."),
        (g::SPECTRAL_SHARP, "SHARP", Kind::Attenuation, RESO, true, "How narrow the cuts are. Low makes broad, gentle cuts; high makes narrow, deep ones."),
        (g::SPECTRAL_SELECT, "SELECT", Kind::Attenuation, RESO, true, "How far a peak has to stand out before it is touched. Higher leaves small peaks alone."),
    ]);
    knob_row(ui, s, inner(envelope), true, &[
        (g::SPECTRAL_ATTACK, "ATTACK", Kind::SpecAttack, RESO, true, "How fast a cut sets in, 1 ms to 500 ms"),
        (g::SPECTRAL_RELEASE, "RELEASE", Kind::SpecRelease, RESO, true, "How fast a cut lets go, 20 ms to 2 s"),
        (g::SPECTRAL_THRESH, "FLOOR", Kind::WholeDb, RESO, true, "Frequencies quieter than this are left alone"),
        (g::SPECTRAL_FREQ, "FREQ", Kind::Frequency, RESO, true, "Centre of the processed region"),
        (g::SPECTRAL_OCT, "WIDTH", Kind::SpecWidth, RESO, true, "Width of the processed region in octaves. 10 covers the whole spectrum."),
    ]);
    knob_row(ui, s, inner(mix), true, &[
        (g::SPECTRAL_LINK, "LINK", Kind::Attenuation, RESO, true, "Stereo link. 0% treats left and right separately; 100% gives both the deeper of the two cuts."),
        (g::SPECTRAL_MIX, "MIX", Kind::Attenuation, RESO, true, "Dry/wet mix of the suppressor"),
        (bp(b, bk::SUPPRESS), &format!("FOCUS B{}", b + 1), Kind::Focus, band, true, "Focus for the selected band: above 0 the suppressor works harder around this band's frequency (width follows its Q), below 0 it works lighter. The band must be on; its gain can stay at 0."),
    ]);
}

fn paint_harm(ed: &OpenEqEditor, s: &mut Scene, ui: &mut Ui, body: R) {
    let b = ed.graph.selected;
    let stereo = (ed.v(bp(b, bk::STEREO)) as i32).clamp(0, 5);
    let band_on = ed.v(bp(b, bk::ACTIVE)) >= 0.5;
    ui.card(s, body, &format!("BAND {} HARMONICS", b + 1), HARM, STEREO_MODES[stereo as usize]);
    let tips = HARMONICS.map(|n| format!("{} harmonic of what this band affects, after the EQ: a boost drives it harder. Any amount adds latency.", n.to_lowercase()));
    let knobs: [_; NUM_HARMONICS] = std::array::from_fn(|k| (hp(b, k), HARMONICS[k], Kind::Level, HARM, band_on, tips[k].as_str()));
    knob_row(ui, s, inner(body), false, &knobs);
}

pub const CARD_W: f32 = 108.0;
pub const CARD_GAP: f32 = 6.0;

pub fn used_bands(ed: &OpenEqEditor) -> Vec<usize> {
    (0..NUM_BANDS).filter(|&i| ed.v(bp(i, bk::ACTIVE)) > 0.5 || ed.v(bp(i, bk::SHOWN)) > 0.5).collect()
}

/// A band's card in the list. The editor's list clicks, drags and wheel are worked out from this.
pub fn card_rect(body: R, k: usize, scroll: f32) -> R {
    (body.0 + 8.0 + k as f32 * (CARD_W + CARD_GAP) - scroll, body.1 + 8.0, CARD_W, body.3 - 16.0)
}

/// Black or white, whichever reads on `col`: a theme file may give a band any colour.
fn ink_on(col: C) -> C {
    let luma = 0.299 * col.r() as f32 + 0.587 * col.g() as f32 + 0.114 * col.b() as f32;
    if luma > 140.0 { C(0xff10161a) } else { C(0xffffffff) }
}

fn paint_list(ed: &OpenEqEditor, s: &mut Scene, ui: &mut Ui, body: R) {
    let p = ui.p;
    gfx::fill_round(s, body, 5.0, p.surface_alt);
    let used = used_bands(ed);
    s.clip_round(gfx::rect(body), 5.0);
    for (k, &i) in used.iter().enumerate() {
        let r = card_rect(body, k, ed.list_scroll);
        if r.0 + r.2 <= body.0 || r.0 >= body.0 + body.2 {
            continue;
        }
        let col = theme::band_colour(i);
        let active = ed.v(bp(i, bk::ACTIVE)) > 0.5;
        let ty = FilterType::from_index(ed.v(bp(i, bk::TYPE)) as i32);
        let stereo = (ed.v(bp(i, bk::STEREO)) as i32).clamp(0, 5);
        gfx::fill_round(s, r, 5.0, p.surface);
        // The title strip is 20 high, as the editor's double-click test takes it; a band that is off pales.
        let head = if active { col } else { theme::lerp(p.surface, col, 0.30) };
        let ink = if active { ink_on(col) } else { p.text_std };
        gfx::fill_round(s, (r.0, r.1, r.2, 20.0), 5.0, head);
        gfx::fill(s, (r.0, r.1 + 12.0, r.2, 8.0), head);
        let selected = ed.graph.is_selected(i);
        let drop = ed.list_drop == Some(k);
        gfx::stroke_round(s, r, 5.0, if selected { p.text_bright } else if drop { col } else { p.border_subtle }, if selected || drop { 1.6 } else { 1.0 });
        gfx::text(s, (r.0 + 6.0, r.1, r.2 - 28.0, 20.0), &format!("{}  {}", i + 1, FILTER_TYPES[ty as usize]), 10.0, ink, Align::Left);
        // The power dot: the editor toggles the band on a click in this exact square.
        let power = (r.0 + r.2 - 18.0, r.1 + 3.0, 14.0, 14.0);
        gfx::stroke_ellipse(s, gfx::reduced(power, 2.0, 2.0), ink, 1.2);
        if active {
            gfx::ellipse(s, gfx::reduced(power, 4.5, 4.5), ink);
        }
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
        let pitch = ((r.3 - 44.0) / 4.0).clamp(14.0, 20.0);
        for (ri, (k1, v1, en)) in rows.iter().enumerate() {
            let y = r.1 + 25.0 + ri as f32 * pitch;
            gfx::text(s, (r.0 + 7.0, y, 10.0, 14.0), k1, 9.0, p.text_dim, Align::Left);
            gfx::text(s, (r.0 + 20.0, y, r.2 - 26.0, 14.0), v1, 10.5, if *en && active { p.text_bright } else { p.text_dim }, Align::Left);
        }
        // Foot: D, S and H when the band is dynamic, split or has harmonics, and where it sits in the stereo field.
        let mut tag = (r.0 + 6.0, r.1 + r.3 - 18.0, 13.0, 13.0);
        for (on, label, c) in [(ed.v(bp(i, bk::DYN_ON)) > 0.5, "D", p.accent_primary), (ed.v(bp(i, bk::SPLIT_ON)) > 0.5, "S", p.split_trans), (harmonics_on(|k| ed.v(k), hp(i, 0)), "H", HARM)] {
            if on {
                gfx::fill_round(s, tag, 3.0, alpha(c, 0.22));
                gfx::text(s, tag, label, 8.5, theme::accent_text(c, 0.1), Align::Centre);
                tag.0 += 16.0;
            }
        }
        let place = ["", "M", "S", "L", "R", "MS"][stereo as usize];
        if !place.is_empty() {
            let w = gfx::text_width(place, 8.5) + 9.0;
            let badge = (r.0 + r.2 - 6.0 - w, tag.1, w, 13.0);
            gfx::stroke_round(s, badge, 3.0, p.border_strong, 1.0);
            gfx::text(s, badge, place, 8.5, p.text_std, Align::Centre);
        }
    }
    s.pop_clip();
    if used.is_empty() {
        gfx::text(s, gfx::reduced(body, 12.0, 0.0), "Double-click here to add a band", 12.0, p.text_dim, Align::Left);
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

/// The sheet's rows in order. The editor's clicks index into this list, so a row is found by its
/// place here and never by a number written elsewhere. The favourites grid follows the last header.
pub fn settings_rows() -> Vec<Row> {
    use settings::*;
    vec![
        Row::Header("Interaction & Band Rules"),
        Row::Toggle("Reverse mouse wheel direction on knobs and the graph", "reverseWheel", reverse_wheel()),
        Row::Combo("Fine-tune modifier", "fineTuneModifier", &MODIFIERS, flags_to_index(fine_tune_modifier())),
        Row::Combo("Wheel invert modifier (reverses the wheel)", "wheelInvertModifier", &MODIFIERS, flags_to_index(wheel_invert_modifier())),
        Row::Combo("Click knob to reset with", "knobResetModifier", &MODIFIERS, flags_to_index(knob_reset_modifier())),
        Row::Combo("Double-click on a knob", "knobDoubleClickAction", &["Reset to default", "Type a value"], knob_double_click_action()),
        Row::Toggle("Ctrl/Command + right-click on a band deletes it", "ctrlRightClickDeletesBand", ctrl_right_click_deletes_band()),
        Row::Toggle("Double right-click on empty graph enables spectrum grab", "doubleRightClickGrab", double_right_click_grab()),
        Row::Combo("New band stereo mode", "newBandStereoRule", &["Always last created", "By selection", "Always default"], new_band_stereo_rule()),
        Row::Combo("Default stereo mode", "defaultStereoMode", &STEREO_MODES, default_stereo_mode()),
        Row::Header("Knob Feel"),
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
        Row::Header("Graph Display"),
        Row::Toggle("Show band numbers on the graph", "showBandNumbers", show_band_numbers()),
        Row::Toggle("Show cursor axes with frequency and gain", "showCursorAxes", show_cursor_axes()),
        Row::Slider("Spectrum centre frequency (analyzer tilt pivot)", "spectrumCentreHz", 20.0, 20000.0, " Hz", spectrum_centre_hz()),
        Row::Toggle("Show a remove button on the floating band controller", "showFloatingRemoveButton", show_floating_remove_button()),
        Row::Toggle("Show readout for the selected band", "showSelectedBandInfo", show_selected_band_info()),
        Row::Combo("Floating band controller", "floatingController", &["All", "Monitor only", "Off"], floating_controller()),
        Row::Combo("Analyzer refresh", "analyzerRefreshHz", &["15 Hz", "30 Hz", "60 Hz"], match analyzer_refresh_hz() { 15 => 0, 60 => 2, _ => 1 }),
        Row::Header("Interface & Themes"),
        Row::Combo("GUI scale", "guiScalePercent", &["80%", "90%", "100%", "110%", "125%", "150%"], [80, 90, 100, 110, 125, 150].iter().position(|&v| v == gui_scale_percent()).unwrap_or(2) as i32),
        Row::Combo("Theme", "theme", &["Graphite", "Light", "High contrast"], theme_index()),
        Row::Button("Save current colours as a theme file...", B_THEME_SAVE),
        Row::Button("Load theme file (.opeq_theme)...", B_THEME_LOAD),
        Row::Header("Favourite Filter Types"),
    ]
}

/// A check box of the sheet.
fn check(s: &mut Scene, p: &theme::Palette, r: R, on: bool) {
    gfx::fill_round(s, r, 2.0, p.surface);
    gfx::stroke_round(s, r, 2.0, p.border_strong, 1.0);
    if on {
        gfx::fill_round(s, gfx::reduced(r, 3.0, 3.0), 1.0, p.accent_primary);
    }
}

pub fn paint_settings(ed: &mut OpenEqEditor, s: &mut Scene, ui: &mut Ui, full: R) {
    let p = ui.p;
    // The sheet is modal: this disabled region takes every click that misses the sheet's own controls,
    // so none reaches a key behind it (the dock's remove key among them). It stands for no action.
    ui.regions.push(Region { rect: full, hit: Hit::Action(0), enabled: false, tip: String::new() });
    gfx::fill(s, full, alpha(p.chassis_bottom, 0.95));
    let w = 860f32.min(full.2 - 40.0);
    let panel = ((full.2 - w) * 0.5, 20.0, w, full.3 - 40.0);
    gfx::fill_round(s, panel, 8.0, p.popover_bg);
    gfx::stroke_round(s, panel, 8.0, p.border_strong, 1.0);
    gfx::text(s, (panel.0 + 20.0, panel.1 + 10.0, 300.0, 24.0), "Settings", 18.0, p.text_bright, Align::Left);
    let mut foot = (panel.0 + 20.0, panel.1 + panel.3 - 40.0, panel.2 - 40.0, 28.0);
    key(ui, s, take_right(&mut foot, 90.0), "Close", p.accent_primary, B_SETTINGS_CLOSE, "");
    take_right(&mut foot, 8.0);
    key(ui, s, take_right(&mut foot, 120.0), "Reset Settings", p.danger, B_SETTINGS_RESET, "");
    take_right(&mut foot, 8.0);
    key(ui, s, take_right(&mut foot, 110.0), "Restore Size", p.accent_primary, B_SETTINGS_RESTORE, "");
    let list = (panel.0 + 20.0, panel.1 + 44.0, panel.2 - 40.0, panel.3 - 96.0);
    gfx::hline(s, list.1 - 4.0, list.0, list.0 + list.2, p.border_subtle);
    gfx::hline(s, list.1 + list.3 + 3.0, list.0, list.0 + list.2, p.border_subtle);
    s.clip_round(gfx::rect(list), 0.0);
    let first = ui.regions.len();
    let mut y = list.1 - ed.settings_scroll;
    for (i, row) in settings_rows().iter().enumerate() {
        // Air above each section but the first.
        if i > 0 && matches!(row, Row::Header(_)) {
            y += 8.0;
        }
        let line = (list.0, y, list.2, 26.0);
        let id = B_SETTING_ROW0 + i as i32;
        match row {
            Row::Toggle(label, _, on) => {
                check(s, &p, (line.0, line.1 + 6.0, 14.0, 14.0), *on);
                gfx::text(s, (line.0 + 22.0, line.1, line.2 - 22.0, 26.0), label, 12.0, p.text_std, Align::Left);
                ui.add_button_region(line, id, "");
            }
            Row::Combo(label, _, items, idx) => {
                gfx::text(s, (line.0, line.1, 290.0, 26.0), label, 12.0, p.text_std, Align::Left);
                let k = (line.0 + 300.0, line.1 + 2.0, 220.0, 22.0);
                key(ui, s, k, items.get(*idx as usize).copied().unwrap_or(""), p.accent_primary, id, "");
                // The bundled face has no small triangle: the combo's caret is geometry, like the choice keys.
                let (cx, cy) = (k.0 + k.2 - 12.0, k.1 + k.3 * 0.5);
                s.fill_poly(vec![Point::new(cx - 3.0, cy - 1.5), Point::new(cx + 3.0, cy - 1.5), Point::new(cx, cy + 2.0)], p.text_dim, p.text_dim);
            }
            Row::Slider(label, _, lo, hi, unit, v) => {
                gfx::text(s, (line.0, line.1, 290.0, 26.0), label, 12.0, p.text_std, Align::Left);
                // The editor's slider drag takes the track at 300 from the list's left, 300 wide.
                let tr = (line.0 + 300.0, line.1 + 11.0, 300.0, 4.0);
                gfx::fill_round(s, tr, 2.0, p.border_subtle);
                let log = *hi / lo.max(1.0) > 50.0;
                let t = if log { (v / lo).ln() / (hi / lo).ln() } else { (v - lo) / (hi - lo) };
                let x = tr.0 + tr.2 * t.clamp(0.0, 1.0);
                gfx::fill_round(s, (tr.0, tr.1, x - tr.0, tr.3), 2.0, p.accent_primary);
                gfx::ellipse(s, (x - 6.0, tr.1 - 4.0, 12.0, 12.0), p.text_bright);
                gfx::stroke_ellipse(s, (x - 6.0, tr.1 - 4.0, 12.0, 12.0), p.popover_bg, 1.5);
                gfx::text(s, (tr.0 + tr.2 + 10.0, line.1, 120.0, 26.0), &format!("{}{}", fmt::round_to_int(*v), unit), 12.0, p.text_std, Align::Left);
                ui.add_button_region((tr.0 - 6.0, line.1, tr.2 + 12.0, 26.0), id, "");
            }
            Row::Button(label, id) => key(ui, s, (line.0, line.1 + 2.0, 320.0, 22.0), label, p.accent_primary, *id, ""),
            Row::Header(label) => {
                gfx::fill_round(s, (line.0, line.1 + 8.0, 3.0, 12.0), 1.5, p.accent_primary);
                gfx::text(s, (line.0 + 10.0, line.1 + 2.0, line.2 - 10.0, 24.0), label, 12.5, p.text_bright, Align::Left);
                gfx::hline(s, line.1 + 25.0, line.0, line.0 + line.2, p.border_subtle);
            }
        }
        y += 28.0;
    }
    // The grid belongs to the last header, which names it.
    gfx::text(s, (list.0, y - 26.0, list.2, 24.0), "Shown first in the band menu", 10.5, p.text_dim, Align::Right);
    let fav = settings::favourite_types();
    let cols = 4;
    let col_w = list.2 / cols as f32;
    let rows_needed = FILTER_TYPES.len().div_ceil(cols);
    for (t, name) in FILTER_TYPES.iter().enumerate() {
        let (c, r) = (t / rows_needed, t % rows_needed);
        let cell = (list.0 + c as f32 * col_w, y + r as f32 * 22.0, col_w, 22.0);
        check(s, &p, (cell.0, cell.1 + 5.0, 12.0, 12.0), fav.contains(&(t as i32)));
        gfx::text(s, (cell.0 + 18.0, cell.1, cell.2 - 20.0, 22.0), name, 11.0, p.text_std, Align::Left);
        ui.add_button_region(cell, B_FAVOURITE0 + t as i32, "");
    }
    s.pop_clip();
    // A row scrolled out of the list must not take a click meant for the title or the keys below.
    clip_regions(ui, first, list);
    ed.settings_content_h = (y - list.1 + ed.settings_scroll) + rows_needed as f32 * 22.0;
    ed.settings_list = list;
}

#[cfg(test)]
mod tests {
    use super::*;
    use openplugin::core::EditorHost;

    fn apart(a: R, b: R) -> bool {
        a.0 + a.2 <= b.0 + 0.01 || b.0 + b.2 <= a.0 + 0.01 || a.1 + a.3 <= b.1 + 0.01 || b.1 + b.3 <= a.1 + 0.01
    }

    /// The dock's hit map at its narrowest and at its usual width, with more bands than the strip
    /// holds: every region stays inside the dock, the background comes first, and no two controls
    /// share a point (so no title switch sits on a knob, and no chip covers the add key).
    #[test]
    fn dock_regions_stay_inside_and_apart() {
        let mut ed = OpenEqEditor::new(EditorHost::detached());
        for i in 0..14 {
            ed.values[bp(i, bk::ACTIVE)] = 1.0;
        }
        ed.band_strip_scroll = 1.0e6;
        let layers = [B_INSPECTOR_BG, B_BAND_STRIP_AREA, B_INSPECTOR_HEADER, B_LIST_AREA].map(Hit::Button);
        let pages = [(Tab::Eq, DynView::Main), (Tab::Dyn, DynView::Main), (Tab::Dyn, DynView::Detector), (Tab::Split, DynView::Main), (Tab::Spec, DynView::Main), (Tab::List, DynView::Main), (Tab::Harm, DynView::Main)];
        for open in [true, false] {
            for (w, h) in [(640.0, 236.0), (880.0, 236.0)] {
                for (tab, view) in pages {
                    (ed.tab, ed.dyn_view, ed.inspector_open) = (tab, view, open);
                    let r = if open { (30.0, 40.0, w, h) } else { (30.0, 40.0, 480.0, 32.0) };
                    let values = ed.values.clone();
                    let mut ui = Ui::new(&values, None, None);
                    paint_inspector(&mut ed, &mut Scene::new(), &mut ui, r);
                    let at = format!("{tab:?} {view:?} open={open} w={w}");
                    assert_eq!(ui.regions[0].hit, Hit::Button(B_INSPECTOR_BG), "{at}");
                    assert_eq!(ui.regions[0].rect, r, "{at}");
                    for g in &ui.regions {
                        assert!(g.rect.2 > 0.0 && g.rect.3 > 0.0 && g.rect.0 >= r.0 && g.rect.1 >= r.1 && g.rect.0 + g.rect.2 <= r.0 + r.2 + 0.01 && g.rect.1 + g.rect.3 <= r.1 + r.3 + 0.01, "{at}: {:?} {:?} leaves the dock", g.hit, g.rect);
                    }
                    let controls: Vec<&Region> = ui.regions.iter().filter(|g| !layers.contains(&g.hit)).collect();
                    for (n, a) in controls.iter().enumerate() {
                        for b in &controls[n + 1..] {
                            assert!(apart(a.rect, b.rect), "{at}: {:?} {:?} overlaps {:?} {:?}", a.hit, a.rect, b.hit, b.rect);
                        }
                    }
                    // Scrolled to its end, the strip still shows its last chip, and the add key is there.
                    if open {
                        assert!(ui.regions.iter().any(|g| g.hit == Hit::Button(B_BAND_PILL0 + 13)), "{at}");
                        assert!(ui.regions.iter().any(|g| g.hit == Hit::Button(B_BAND_ADD)), "{at}");
                    }
                }
            }
        }
    }
    /// The Dyn summary reads whole numbers, and a signed zero reads 0.
    #[test]
    fn dyn_summary_reads_whole_numbers() {
        let mut ed = OpenEqEditor::new(EditorHost::detached());
        ed.tab = Tab::Dyn;
        assert_eq!(summary(&ed), "E -100  T -24  G 0");
    }

    #[test]
    fn shadowed_fill_matches_the_two_stage_shadow_blend() {
        for (fill, sa) in [(C(0xf513181e), 0.55), (C(0xf513181e), 0.35), (C(0xf8ffffff), 0.55)] {
            let folded = shadowed_fill(fill, sa);
            let b = alpha(C(0xff000000), sa).alpha_f();
            let fa = fill.alpha_f();
            let na = folded.alpha_f();
            let blend = |d: u32, s: u32, a: f32| (d as f32 + (s as f32 - d as f32) * a).round().clamp(0.0, 255.0) as u32;
            for d in 0..=255u32 {
                let s1 = blend(d, 0, b);
                let out = blend(s1, fill.r() as u32, fa);
                let short = blend(d, folded.r() as u32, na);
                assert!((out as i32 - short as i32).abs() <= 1, "d={d} fill={fill:?} sa={sa}: {out} vs {short}");
            }
        }
    }

}
