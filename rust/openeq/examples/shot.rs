//! Renders the editor's pages to PPM files for review: `cargo run --example shot -- <out dir>`.
//! Each page is reached through the editor's own mouse and key calls, as a user would.

use openeq::OpenEQ;
use openplugin::core::editor::{Key, Modifiers};
use openplugin::core::{Editor, EditorHost, Plugin, TrackInfo};
use std::io::Write;

fn save(ed: &mut dyn Editor, dir: &str, name: &str) {
    for _ in 0..3 {
        ed.tick(1.0 / 60.0);
    }
    let f = ed.render(1.0);
    let mut out = Vec::with_capacity(f.width * f.height * 3 + 32);
    write!(out, "P6\n{} {}\n255\n", f.width, f.height).unwrap();
    for p in f.pixels {
        out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
    }
    std::fs::write(format!("{dir}/{name}.ppm"), out).unwrap();
    println!("{name}");
}

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let mut p = OpenEQ::default();
    p.prepare(48000.0, 512, 2);
    // Two bands so the graph and the list have something on them.
    use openeq::params::{band as bk, bp, g, hp, hp_out};
    for (i, v) in [(bp(0, bk::GAIN), 3.0), (bp(0, bk::FREQ), 1000.0), (bp(0, bk::SPLIT_ON), 1.0), (bp(1, bk::TYPE), 3.0), (bp(1, bk::FREQ), 60.0), (bp(2, bk::FREQ), 6000.0), (bp(2, bk::GAIN), -4.0), (bp(2, bk::DYN_ON), 1.0), (bp(2, bk::DYN_ABOVE_ON), 1.0), (g::SPECTRAL_AMOUNT, 0.5), (hp(0, 0), 35.0), (hp_out(1), 20.0)] {
        p.set_param_index(i, v);
    }
    let mut seed = 1u32;
    let mut l = vec![0.0f32; 512];
    let mut r = vec![0.0f32; 512];
    for _ in 0..200 {
        for (a, b) in l.iter_mut().zip(r.iter_mut()) {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *a = ((seed >> 8) as f32 / 16777216.0 - 0.5) * 0.5;
            *b = *a;
        }
        let mut io: [&mut [f32]; 2] = [&mut l, &mut r];
        p.process(&mut io, 512);
    }
    let mut ed = openeq::make_editor(EditorHost::detached()).unwrap();
    ed.bind(p.editor_state());
    let (w, h) = ed.size();
    println!("size {w}x{h}");
    save(ed.as_mut(), &dir, "01_main");
    for (i, k) in ['2', '3', '4'].iter().enumerate() {
        ed.key_down(Key::Char(*k), Modifiers::NONE);
        save(ed.as_mut(), &dir, &format!("0{}_tab{}", i + 2, k));
    }
    ed.key_down(Key::Char('6'), Modifiers::NONE);
    save(ed.as_mut(), &dir, "04b_tab6");
    ed.key_down(Key::Char('i'), Modifiers::NONE);
    save(ed.as_mut(), &dir, "04c_io");
    ed.key_down(Key::Char('i'), Modifiers::NONE);
    ed.key_down(Key::Char('1'), Modifiers::NONE);
    // The band menu: right-click the first band's node is not known here, so open the preset menu
    // (top bar centre) and the FFT menu (HUD) by their buttons.
    let tips = ed.tooltips();
    let find = |t: &str| tips.iter().find(|x| x.text.starts_with(t)).map(|x| (x.rect.x + x.rect.w * 0.5, x.rect.y + x.rect.h * 0.5));
    if let Some((x, y)) = find("Factory presets") {
        ed.mouse_down(x, y, 1);
        ed.mouse_up(x, y);
        save(ed.as_mut(), &dir, "05_preset_menu");
        ed.key_down(Key::Escape, Modifiers::NONE);
    }
    if let Some((x, y)) = find("Analyzer resolution") {
        ed.mouse_down(x, y, 1);
        ed.mouse_up(x, y);
        ed.mouse_move(x + 10.0, y + 22.0);
        save(ed.as_mut(), &dir, "06_fft_menu");
        ed.key_down(Key::Escape, Modifiers::NONE);
    }
    if let Some((x, y)) = find("Show or hide the band list") {
        ed.mouse_down(x, y, 1);
        ed.mouse_up(x, y);
        save(ed.as_mut(), &dir, "07_list");
        let tips = ed.tooltips();
        if let Some(t) = tips.iter().find(|t| t.text.starts_with("Band list")) {
            let (cx, cy) = (t.rect.x + 60.0, t.rect.y + 60.0);
            ed.right_mouse_down(cx, cy);
            ed.mouse_move(cx + 20.0, cy + 8.0);
            save(ed.as_mut(), &dir, "07b_band_menu");
            ed.key_down(Key::Escape, Modifiers::NONE);
        }
        ed.mouse_down(x, y, 1);
        ed.mouse_up(x, y);
    }
    if let Some((x, y)) = find("Global settings") {
        ed.mouse_down(x, y, 1);
        ed.mouse_up(x, y);
        save(ed.as_mut(), &dir, "08_settings");
        ed.wheel(700.0, 400.0, -30.0);
        save(ed.as_mut(), &dir, "08b_settings_scrolled");
        ed.key_down(Key::Escape, Modifiers::NONE);
    }
    if let Some((x, y)) = find("Instances in this session") {
        // Refresh hit regions after closing Settings so the top-bar instance key responds cleanly.
        ed.tick(1.0 / 60.0);
        let _ = ed.render(1.0);
        let mut p2 = OpenEQ::default();
        let mut p3 = OpenEQ::default();
        let track = |name: &str, colour: Option<u32>| {
            let mut t = TrackInfo::default();
            t.name = Some(name.into());
            t.colour = colour;
            t
        };
        p.track_info_changed(&track("Kick Bus", Some(0xd941_41ff)));
        p2.track_info_changed(&track("Lead Vox", Some(0x3590_f3ff)));
        p3.track_info_changed(&track("Instance 3", None));
        ed.tick(1.0 / 60.0);
        ed.mouse_down(x, y, 1);
        ed.mouse_up(x, y);
        save(ed.as_mut(), &dir, "09_instances");
        ed.key_down(Key::Escape, Modifiers::NONE);
        ed.tick(1.0 / 60.0);
        let _ = ed.render(1.0);
    }
    ed.key_down(Key::Char('c'), Modifiers::NONE);
    save(ed.as_mut(), &dir, "10_inspector_closed");
}
