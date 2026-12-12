//! The OpenEQ palette (port of Source/UI/Theme.h and ThemeFile.h): Graphite, Light and High contrast,
//! and .opeq_theme files that override the chassis, curve, spectrum, placement and band colours.
//! Process-wide, like the JUCE build's: every window draws with the current palette.

use openplugin::dri::goodlookindri::color::Color as C;
use std::sync::RwLock;

pub const fn c(argb: u32) -> C {
    C(argb)
}

/// juce::Colour::brighter.
pub fn brighter(col: C, amount: f32) -> C {
    let a = 1.0 / (1.0 + amount);
    let f = |v: u8| (255.0 - a * (255.0 - v as f32)).round().clamp(0.0, 255.0) as u32;
    C((col.0 & 0xff00_0000) | (f(col.r()) << 16) | (f(col.g()) << 8) | f(col.b()))
}

/// juce::Colour::darker.
pub fn darker(col: C, amount: f32) -> C {
    let a = 1.0 / (1.0 + amount);
    let f = |v: u8| (v as f32 * a).round().clamp(0.0, 255.0) as u32;
    C((col.0 & 0xff00_0000) | (f(col.r()) << 16) | (f(col.g()) << 8) | f(col.b()))
}

/// juce::Colour::withAlpha.
pub fn alpha(col: C, a: f32) -> C {
    C((col.0 & 0x00ff_ffff) | (((a.clamp(0.0, 1.0) * 255.0).round() as u32) << 24))
}

/// juce::Colour::withMultipliedAlpha.
pub fn mul_alpha(col: C, m: f32) -> C {
    alpha(col, col.alpha_f() * m)
}

/// juce::Colour::interpolatedWith.
pub fn lerp(a: C, b: C, t: f32) -> C {
    let t = t.clamp(0.0, 1.0);
    let ch = |s: u32| {
        let x = ((a.0 >> s) & 255) as f32;
        let y = ((b.0 >> s) & 255) as f32;
        ((x + (y - x) * t).round() as u32) & 255
    };
    C((ch(24) << 24) | (ch(16) << 16) | (ch(8) << 8) | ch(0))
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub light: bool,
    pub scope_ink: C,
    pub stereo: C,
    pub mid: C,
    pub side: C,
    pub left: C,
    pub right: C,
    pub output: C,
    pub signal_glow: C,
    pub split_trans: C,
    pub split_tonal: C,
    pub chassis_top: C,
    pub chassis_bottom: C,
    pub chassis_rim: C,
    pub panel_top: C,
    pub panel_bottom: C,
    pub panel_edge: C,
    pub panel_heavy: C,
    pub well_fill: C,
    pub well_edge: C,
    pub graph_background: C,
    pub text_bright: C,
    pub text_std: C,
    pub text_dim: C,
    pub label: C,
    pub value_text: C,
    pub readout_fill: C,
    pub readout_edge: C,
    pub readout_text: C,
    pub readout_text_dim: C,
    pub bezel_hi: C,
    pub bezel_lo: C,
    pub body_hi: C,
    pub body_lo: C,
    pub cap_hi: C,
    pub cap_lo: C,
    pub pointer: C,
    pub scope_fill: C,
    pub scope_border: C,
    pub scope_inner: C,
    pub grid_minor: C,
    pub grid_major: C,
    pub zero_line: C,
    pub curve: C,
    pub bar_top: C,
    pub bar_bottom: C,
    pub bar_key: C,
    pub bar_key_on: C,
    pub bar_key_text: C,
    pub bar_text: C,
    pub bar_text_dim: C,
    pub button_top: C,
    pub button_bottom: C,
    pub button_outline: C,
    pub button_text: C,
    pub button_inactive_top: C,
    pub button_inactive_bottom: C,
    pub button_text_inactive: C,
    pub knob_rim: C,
    pub knob_text_inactive: C,
    pub axis_text: C,
    pub curve_muted: C,
    pub pre_spectrum: C,
    pub post_spectrum: C,
    pub surface: C,
    pub surface_alt: C,
    pub border_subtle: C,
    pub border_strong: C,
    pub popover_bg: C,
    pub accent_primary: C,
    pub danger: C,
    pub warn: C,
    pub menu_bg: C,
    pub menu_border: C,
    pub menu_text: C,
    pub menu_dim: C,
    pub menu_hover: C,
    pub band_override: [Option<C>; 32],
}

const GRAPHITE: Palette = Palette {
    light: false,
    scope_ink: c(0xffffffff),
    stereo: c(0xffffd04a),
    mid: c(0xff7aed76),
    side: c(0xff5cb0ff),
    left: c(0xfff5f7fa),
    right: c(0xffff7a7a),
    output: c(0xff35c6f0),
    signal_glow: c(0xff35c6f0),
    split_trans: c(0xff4ade80),
    split_tonal: c(0xff4aa3ff),
    chassis_top: c(0xff22282c),
    chassis_bottom: c(0xff0d1114),
    chassis_rim: c(0xff060809),
    panel_top: c(0xff3a4248),
    panel_bottom: c(0xff262c31),
    panel_edge: c(0xff101417),
    panel_heavy: c(0xff161b1f),
    well_fill: c(0xff1a2024),
    well_edge: c(0xff080b0d),
    graph_background: c(0xff0b0f11),
    text_bright: c(0xffe8ece8),
    text_std: c(0xffaab3b6),
    text_dim: c(0xff707a80),
    label: c(0xffcfd6d3),
    value_text: c(0xffeef2f4),
    readout_fill: c(0xff090c0e),
    readout_edge: c(0x28ffffff),
    readout_text: c(0xffeef2f4),
    readout_text_dim: c(0xff7d878d),
    bezel_hi: c(0xff6a7479),
    bezel_lo: c(0xff2e3438),
    body_hi: c(0xff4c555b),
    body_lo: c(0xff23292d),
    cap_hi: c(0xff5d676c),
    cap_lo: c(0xff394045),
    pointer: c(0xfffff1c2),
    scope_fill: c(0xff0c1116),
    scope_border: c(0xff39444c),
    scope_inner: c(0xff232b31),
    grid_minor: c(0x14aab6bd),
    grid_major: c(0x28aab6bd),
    zero_line: c(0x3fc4d4da),
    curve: c(0xff35c6f0),
    bar_top: c(0xff2b3338),
    bar_bottom: c(0xff171d21),
    bar_key: c(0xff232b30),
    bar_key_on: c(0xff1d9fc6),
    bar_key_text: c(0xffe6edf0),
    bar_text: c(0xffffffff),
    bar_text_dim: c(0xff8a949b),
    button_top: c(0xff343c41),
    button_bottom: c(0xff20262a),
    button_outline: c(0xff0b0e10),
    button_text: c(0xffd5dcd9),
    button_inactive_top: c(0xff2a3034),
    button_inactive_bottom: c(0xff21262a),
    button_text_inactive: c(0xff767c80),
    knob_rim: c(0xff3b454a),
    knob_text_inactive: c(0xff5f6569),
    axis_text: c(0x66ffffff),
    curve_muted: c(0xff5d6a70),
    pre_spectrum: c(0x4fafb8b6),
    post_spectrum: c(0x8f35c6f0),
    surface: c(0xff181d23),
    surface_alt: c(0xff12161b),
    border_subtle: c(0xff28313a),
    border_strong: c(0xff3e4c59),
    popover_bg: c(0xf513181e),
    accent_primary: c(0xff38bdf8),
    danger: c(0xffef4444),
    warn: c(0xfff59e0b),
    menu_bg: c(0xff171c22),
    menu_border: c(0xff333f4a),
    menu_text: c(0xffe6edf3),
    menu_dim: c(0xff7d8894),
    menu_hover: c(0xff1d8eb8),
    band_override: [None; 32],
};

fn light() -> Palette {
    Palette {
        light: true,
        scope_ink: c(0xff10161a),
        chassis_top: c(0xffe6e9ec),
        chassis_bottom: c(0xffd3d8dc),
        chassis_rim: c(0xffb9c0c6),
        panel_top: c(0xfff5f7f9),
        panel_bottom: c(0xffe2e6ea),
        panel_edge: c(0xffb3bcc4),
        panel_heavy: c(0xffeef1f4),
        well_fill: c(0xffdfe4e8),
        well_edge: c(0xffc4ccd3),
        text_bright: c(0xff1c2327),
        text_std: c(0xff3d474e),
        text_dim: c(0xff4f5a62),
        label: c(0xff2a3237),
        value_text: c(0xff10161a),
        bezel_hi: c(0xffd0d6db),
        bezel_lo: c(0xff9aa3a9),
        body_hi: c(0xffe0e5e9),
        body_lo: c(0xffb8c0c6),
        cap_hi: c(0xffeef1f3),
        cap_lo: c(0xffc7cdd2),
        pointer: c(0xff2a3237),
        scope_fill: c(0xfff2f5f7),
        scope_border: c(0xffb5bec6),
        scope_inner: c(0xffe6eaee),
        grid_minor: c(0x14000000),
        grid_major: c(0x28000000),
        zero_line: c(0x3f000000),
        button_top: c(0xffe9edf0),
        button_bottom: c(0xffd4dadf),
        button_outline: c(0xff9aa3aa),
        button_text: c(0xff1c2327),
        button_inactive_top: c(0xffd6dbdf),
        button_inactive_bottom: c(0xffc8ced4),
        button_text_inactive: c(0xff66717a),
        knob_rim: c(0xffb3bcc3),
        knob_text_inactive: c(0xff6a747b),
        axis_text: c(0xb4000000),
        curve_muted: c(0xffa9b3b9),
        bar_top: c(0xffe4e8ec),
        bar_bottom: c(0xffcfd5da),
        bar_key: c(0xfff4f6f8),
        bar_key_on: c(0xff0b6f93),
        bar_key_text: c(0xff1c2327),
        bar_text: c(0xff10161a),
        bar_text_dim: c(0xff4f5a62),
        surface: c(0xffffffff),
        surface_alt: c(0xffeef1f5),
        border_subtle: c(0xffcbd3dc),
        border_strong: c(0xff94a3b0),
        popover_bg: c(0xf7f8fafc),
        accent_primary: c(0xff0284c7),
        danger: c(0xffdc2626),
        warn: c(0xffd97706),
        menu_bg: c(0xfff8fafc),
        menu_border: c(0xffbcc6d0),
        menu_text: c(0xff161c22),
        menu_dim: c(0xff64707d),
        menu_hover: c(0xff0284c7),
        ..GRAPHITE
    }
}

fn high_contrast() -> Palette {
    Palette {
        chassis_top: c(0xff000000),
        chassis_bottom: c(0xff000000),
        chassis_rim: c(0xff000000),
        panel_top: c(0xff1a1a1a),
        panel_bottom: c(0xff101010),
        panel_edge: c(0xffffffff),
        panel_heavy: c(0xff141414),
        well_fill: c(0xff000000),
        well_edge: c(0xffffffff),
        text_bright: c(0xffffffff),
        text_std: c(0xffe6e6e6),
        text_dim: c(0xffb0b0b0),
        label: c(0xffffffff),
        value_text: c(0xffffffff),
        bezel_hi: c(0xffffffff),
        bezel_lo: c(0xff404040),
        body_hi: c(0xff3a3a3a),
        body_lo: c(0xff111111),
        cap_hi: c(0xff4a4a4a),
        cap_lo: c(0xff1a1a1a),
        pointer: c(0xffffffff),
        scope_fill: c(0xff000000),
        scope_border: c(0xffffffff),
        scope_inner: c(0xff0a0a0a),
        grid_minor: c(0x33ffffff),
        grid_major: c(0x66ffffff),
        zero_line: c(0xccffffff),
        button_top: c(0xff202020),
        button_bottom: c(0xff000000),
        button_outline: c(0xffffffff),
        button_text: c(0xffffffff),
        button_inactive_top: c(0xff101010),
        button_inactive_bottom: c(0xff000000),
        button_text_inactive: c(0xff909090),
        knob_rim: c(0xffffffff),
        knob_text_inactive: c(0xff909090),
        axis_text: c(0xccffffff),
        curve_muted: c(0xff808080),
        bar_top: c(0xff000000),
        bar_bottom: c(0xff000000),
        bar_key: c(0xff202020),
        bar_key_on: c(0xff1d9fc6),
        bar_key_text: c(0xffffffff),
        bar_text: c(0xffffffff),
        bar_text_dim: c(0xffc0c0c0),
        surface: c(0xff121212),
        surface_alt: c(0xff080808),
        border_subtle: c(0xffffffff),
        border_strong: c(0xffffffff),
        popover_bg: c(0xf8080808),
        accent_primary: c(0xff38bdf8),
        danger: c(0xffef4444),
        warn: c(0xfff59e0b),
        menu_bg: c(0xff0a0a0a),
        menu_border: c(0xffffffff),
        menu_text: c(0xffffffff),
        menu_dim: c(0xffb0b0b0),
        menu_hover: c(0xff1d9fc6),
        ..GRAPHITE
    }
}

static CURRENT: RwLock<Palette> = RwLock::new(GRAPHITE);

pub fn get() -> Palette {
    *CURRENT.read().unwrap_or_else(|e| e.into_inner())
}

/// applyTheme: 0 Graphite, 1 Light, 2 High contrast. Band overrides are cleared.
pub fn apply(index: i32) {
    let p = match index {
        1 => light(),
        2 => high_contrast(),
        _ => GRAPHITE,
    };
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = p;
}

/// The theme the settings name, with the custom theme file over it when one is set.
pub fn apply_from_settings() {
    apply(crate::settings::theme_index());
    let path = crate::settings::custom_theme_file();
    if !path.is_empty() {
        let _ = load_file(std::path::Path::new(&path));
    }
}

pub fn accent_for_stereo_mode(mode: i32) -> C {
    let p = get();
    match mode {
        1 => p.mid,
        2 => p.side,
        3 => p.left,
        4 => p.right,
        5 => c(0xffb58cff),
        _ => p.stereo,
    }
}

/// An accent used as text on a panel: lifted on dark panels, darkened on the light one.
pub fn accent_text(col: C, lift: f32) -> C {
    if get().light {
        darker(col, 0.55)
    } else {
        brighter(col, lift)
    }
}

/// The colour a band is drawn in: the theme file's, else a hue walk.
pub fn band_colour(index: usize) -> C {
    if let Some(o) = get().band_override.get(index).copied().flatten() {
        return o;
    }
    let hue = (0.08 + 0.17 * index as f32).rem_euclid(1.0);
    hsv(hue, 0.72, 0.95)
}

/// juce::Colour::fromHSV.
pub fn hsv(h: f32, s: f32, v: f32) -> C {
    let h = (h - h.floor()) * 6.0;
    let i = h.floor() as i32;
    let f = h - i as f32;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    let (r, g, b) = match i {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    let u = |x: f32| ((x * 255.0).round().clamp(0.0, 255.0)) as u32;
    C(0xff00_0000 | (u(r) << 16) | (u(g) << 8) | u(b))
}

const KEYS: [&str; 9] = [
    "background_top_colour",
    "background_bottom_colour",
    "whole_EQ_line_colour",
    "input_spectrum_line_colour",
    "output_spectrum_line_colour",
    "left_line_colour",
    "right_line_colour",
    "mid_line_colour",
    "side_line_colour",
];

fn slot(p: &mut Palette, i: usize) -> &mut C {
    match i {
        0 => &mut p.chassis_top,
        1 => &mut p.chassis_bottom,
        2 => &mut p.curve,
        3 => &mut p.pre_spectrum,
        4 => &mut p.post_spectrum,
        5 => &mut p.left,
        6 => &mut p.right,
        7 => &mut p.mid,
        _ => &mut p.side,
    }
}

/// Reads a .opeq_theme file (JSON, ARGB integers) over the current palette. False when it applies nothing.
pub fn load_file(path: &std::path::Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else { return false };
    let Ok(serde_json::Value::Object(o)) = serde_json::from_str::<serde_json::Value>(&text) else { return false };
    let num = |k: &str| o.get(k).and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))).map(|v| C(v as u32));
    let mut p = get();
    let mut applied = 0;
    for (i, k) in KEYS.iter().enumerate() {
        if let Some(col) = num(k) {
            *slot(&mut p, i) = col;
            applied += 1;
        }
    }
    for b in 0..32 {
        if let Some(col) = num(&format!("band_{b}_colour")) {
            p.band_override[b] = Some(col);
            applied += 1;
        }
    }
    if applied > 0 {
        *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = p;
    }
    applied > 0
}

/// Writes the current colours with the keys load_file reads.
pub fn save_file(path: &std::path::Path) -> bool {
    let mut p = get();
    let mut map = serde_json::Map::new();
    for (i, k) in KEYS.iter().enumerate() {
        map.insert((*k).into(), serde_json::Value::from(slot(&mut p, i).0 as i32 as i64));
    }
    for b in 0..32 {
        map.insert(format!("band_{b}_colour"), serde_json::Value::from(band_colour(b).0 as i32 as i64));
    }
    serde_json::to_string_pretty(&serde_json::Value::Object(map)).map(|t| std::fs::write(path, t).is_ok()).unwrap_or(false)
}

/// Waterfall intensity: black, deep blue, cyan, yellow, red, dimmed toward the back rows.
pub fn waterfall_colour(level: f32, depth: f32) -> C {
    let col = if level < 0.25 {
        lerp(c(0xff000000), c(0xff12345e), level / 0.25)
    } else if level < 0.5 {
        lerp(c(0xff12345e), c(0xff2fd6c8), (level - 0.25) / 0.25)
    } else if level < 0.75 {
        lerp(c(0xff2fd6c8), c(0xfff2d94e), (level - 0.5) / 0.25)
    } else {
        lerp(c(0xfff2d94e), c(0xffff5a3c), (level - 0.75) / 0.25)
    };
    mul_alpha(col, 0.55 + 0.45 * (1.0 - depth))
}
