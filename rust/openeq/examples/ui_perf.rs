//! Headless editor frame time.
//!
//! `cargo run --release --example ui_perf -- 8`
//!
//! The number is how many live frames to time (default 8) after a short warmup.
//! A live frame is one host tick of a 1500×860 editor with five audible bands while
//! audio is running: `tick`, then `damage`, then `render` when anything changed.
//! Prints the median of those ticks, the median of the ticks that actually painted,
//! and the median of a following idle run with silence.
//!
//! `--2x` (or `--scale <f>`) paints at that scale. `--all-pages` (or `--views <ids>`, comma
//! separated) times each page of the editor instead, at 1500×860 with 30 Hz live noise, and prints
//! its median and worst frame and `dirty_pct`: the mean share of the window that `damage()` asked
//! to repaint. Page ids: eq, dyn-main, dyn-detector, split, reso, list, harm, engine, io, settings,
//! water, spectro, spec3d.
//!
//! Both read the saved settings, as the app does. `OPENEQ_STORAGE=<empty folder>` gives the
//! defaults, which the `frame_cost` gate in tests/editor_ui.rs measures: the saved settings in use
//! here repaint more of the window each frame.

use openeq::params::{band as bk, bp};
use openeq::OpenEQ;
use openplugin::core::editor::{Key, Modifiers};
use openplugin::core::{Editor, EditorHost, Plugin};
use std::hint::black_box;
use std::time::Instant;

const PAGES: [&str; 13] = ["eq", "dyn-main", "dyn-detector", "split", "reso", "list", "harm", "engine", "io", "settings", "water", "spectro", "spec3d"];
/// The scale of the navigation frames: they only place the controls, which do not depend on it.
const QUICK: f32 = 0.25;
/// Ticks of 30 Hz audio before a page is timed. The analyzer runs at least every second tick, so
/// this fills the 240-row spectrogram.
const WARMUP: usize = 480;

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    if v.is_empty() {
        return 0.0;
    }
    let mid = v.len() / 2;
    if v.len().is_multiple_of(2) { (v[mid - 1] + v[mid]) * 0.5 } else { v[mid] }
}

fn noise(seed: &mut u32, n: usize) -> (Vec<f32>, Vec<f32>) {
    let mut l = vec![0.0f32; n];
    let mut r = vec![0.0f32; n];
    for (a, b) in l.iter_mut().zip(r.iter_mut()) {
        *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *a = ((*seed >> 8) as f32 / 16777216.0 - 0.5) * 0.4;
        *b = *a;
    }
    (l, r)
}

/// `frames` samples of live noise, fed in host-sized blocks.
fn feed(plugin: &mut OpenEQ, seed: &mut u32, frames: usize) {
    for start in (0..frames).step_by(512) {
        let n = (frames - start).min(512);
        let (mut l, mut r) = noise(seed, n);
        let mut io: [&mut [f32]; 2] = [&mut l, &mut r];
        plugin.process(&mut io, n);
    }
}

/// The plugin with five bells, after 40 blocks of noise.
fn five_band(seed: &mut u32) -> OpenEQ {
    let mut plugin = OpenEQ::default();
    plugin.prepare(48_000.0, 512, 2);
    // Five audible bells spread across the band, so the curve and the spectrum are both live.
    for (i, freq, gain) in [(0usize, 80.0, 4.0), (1, 250.0, -3.0), (2, 1000.0, 3.0), (3, 3200.0, -2.5), (4, 8000.0, 2.0)] {
        plugin.set_param_index(bp(i, bk::ACTIVE), 1.0);
        plugin.set_param_index(bp(i, bk::SHOWN), 1.0);
        plugin.set_param_index(bp(i, bk::TYPE), 0.0);
        plugin.set_param_index(bp(i, bk::FREQ), freq);
        plugin.set_param_index(bp(i, bk::GAIN), gain);
    }
    for _ in 0..40 {
        feed(&mut plugin, seed, 512);
    }
    plugin
}

/// One host frame at `scale`: tick, damage, then render when anything changed. Returns the
/// milliseconds, whether it painted, and the share of the window the damage covers (1 for all).
fn host_frame(ed: &mut dyn Editor, dt: f32, scale: f32) -> (f64, bool, f64) {
    let t = Instant::now();
    ed.tick(dt);
    let (w, h) = ed.size();
    let (paint, share) = match ed.damage() {
        Some(rects) if rects.is_empty() => (false, 0.0),
        Some(rects) => (true, rects.iter().map(|r| f64::from(r.w * r.h)).sum::<f64>() / (f64::from(w) * f64::from(h))),
        None => (true, 1.0),
    };
    if paint {
        let frame = ed.render(scale);
        black_box(frame.pixels.len());
        black_box(frame.pixels.first().copied());
    }
    (t.elapsed().as_secs_f64() * 1000.0, paint, share.min(1.0))
}

/// The centre of the first control whose tooltip starts with `prefix`.
fn centre(ed: &dyn Editor, prefix: &str) -> (f32, f32) {
    let t = ed.tooltips().into_iter().find(|t| t.text.starts_with(prefix)).unwrap_or_else(|| panic!("no control tipped {prefix:?}"));
    (t.rect.x + t.rect.w * 0.5, t.rect.y + t.rect.h * 0.5)
}

/// Paints one frame at the navigation scale, so the page's controls and tooltips exist.
fn paint(ed: &mut dyn Editor) {
    ed.tick(1.0 / 30.0);
    let _ = ed.render(QUICK);
}

fn key(ed: &mut dyn Editor, c: char) {
    ed.key_down(Key::Char(c), Modifiers::NONE);
    paint(ed);
}

fn tap(ed: &mut dyn Editor, prefix: &str) {
    let (x, y) = centre(ed, prefix);
    ed.mouse_down(x, y, 1);
    ed.mouse_up(x, y);
    paint(ed);
}

/// Brings the editor to `page` as a user would: a key, a click on a tipped control, or wheel steps
/// on the analyzer view key (POST, PRE, SIDE, WATER, SPECTRO, SPEC 3D).
fn goto(ed: &mut dyn Editor, page: &str) {
    match page {
        "eq" => {}
        "dyn-main" => key(ed, '2'),
        "dyn-detector" => {
            key(ed, '2');
            tap(ed, "Detector filter");
        }
        "split" => key(ed, '3'),
        "reso" => key(ed, '4'),
        "list" => key(ed, '5'),
        "harm" => key(ed, '6'),
        "engine" => key(ed, 'e'),
        "io" => key(ed, 'i'),
        "settings" => tap(ed, "Global settings"),
        "water" | "spectro" | "spec3d" => {
            let steps = match page {
                "water" => 3,
                "spectro" => 4,
                _ => 5,
            };
            let (x, y) = centre(ed, "Analyzer view");
            for _ in 0..steps {
                ed.wheel(x, y, -1.0);
            }
            paint(ed);
        }
        _ => panic!("unknown page {page:?}; pages are {PAGES:?}"),
    }
}

/// `--all-pages`: each page in a fresh editor, timed at `scale` after its warmup.
fn sweep(pages: &[String], frames: usize, scale: f32) {
    let mut seed = 1u32;
    for page in pages {
        // A fresh plugin per page: the analyzer source is shared state, and each page starts at POST.
        let mut plugin = five_band(&mut seed);
        let mut ed = openeq::make_editor(EditorHost::detached()).expect("editor");
        ed.bind(plugin.editor_state());
        ed.resize(1500, 860);
        paint(ed.as_mut());
        goto(ed.as_mut(), page);
        for _ in 0..WARMUP {
            feed(&mut plugin, &mut seed, 1600);
            ed.tick(1.0 / 30.0);
        }
        let _ = ed.render(scale);
        let mut ms = Vec::with_capacity(frames);
        let mut dirty = 0.0;
        for _ in 0..frames {
            feed(&mut plugin, &mut seed, 1600);
            let (t, _, share) = host_frame(ed.as_mut(), 1.0 / 30.0, scale);
            ms.push(t);
            dirty += share;
        }
        let worst = ms.iter().copied().fold(0.0, f64::max);
        println!("{page:>12} render({scale:.1}) median_ms={:.3} max_ms={worst:.3} dirty_pct={:.1}", median(&mut ms), 100.0 * dirty / frames as f64);
    }
}

fn main() {
    let mut frames = 8usize;
    let mut scale = 1.0f32;
    let mut pages = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--2x" => scale = 2.0,
            "--scale" => scale = args.next().and_then(|s| s.parse().ok()).expect("--scale <f>"),
            "--all-pages" => pages = Some(PAGES.map(String::from).to_vec()),
            "--views" => pages = Some(args.next().expect("--views <ids>").split(',').map(String::from).collect()),
            n => frames = n.parse().expect("a frame count, --2x, --scale <f>, --all-pages or --views <ids>"),
        }
    }
    let frames = frames.max(1);
    if let Some(pages) = pages {
        assert!(pages.iter().all(|p| PAGES.contains(&p.as_str())), "page ids are {PAGES:?}");
        sweep(&pages, frames, scale);
        return;
    }

    let mut seed = 1u32;
    let mut plugin = five_band(&mut seed);
    let mut ed = openeq::make_editor(EditorHost::detached()).expect("editor");
    ed.bind(plugin.editor_state());
    ed.resize(1500, 860);
    let (w, h) = ed.size();
    let tag = if scale == 1.0 { String::new() } else { format!(" render({scale:.1})") };

    let dt = 1.0 / 60.0;
    for _ in 0..3 {
        feed(&mut plugin, &mut seed, 512);
        host_frame(ed.as_mut(), dt, scale);
    }

    let mut live = Vec::with_capacity(frames);
    let mut painted_ms = Vec::new();
    for _ in 0..frames {
        feed(&mut plugin, &mut seed, 512);
        let (ms, painted, _) = host_frame(ed.as_mut(), dt, scale);
        if painted {
            painted_ms.push(ms);
        }
        live.push(ms);
    }

    // Silence: the picture should settle, and later ticks should not repaint.
    for _ in 0..8 {
        let mut l = vec![0.0f32; 512];
        let mut r = vec![0.0f32; 512];
        let mut io: [&mut [f32]; 2] = [&mut l, &mut r];
        plugin.process(&mut io, 512);
        host_frame(ed.as_mut(), dt, scale);
    }
    let mut idle = Vec::with_capacity(frames);
    let mut idle_painted = 0usize;
    for _ in 0..frames {
        let (ms, painted, _) = host_frame(ed.as_mut(), dt, scale);
        if painted {
            idle_painted += 1;
        }
        idle.push(ms);
    }

    let mut settle_frames = 0usize;
    loop {
        let (_ms, painted, _) = host_frame(ed.as_mut(), dt, scale);
        settle_frames += 1;
        if !painted || settle_frames >= 240 {
            break;
        }
    }
    let mut settled = Vec::with_capacity(frames);
    let mut settled_painted = 0usize;
    for _ in 0..frames {
        let (ms, painted, _) = host_frame(ed.as_mut(), dt, scale);
        if painted {
            settled_painted += 1;
        }
        settled.push(ms);
    }

    // Steady live cost, after the curve has finished easing. Does not affect the numbers above.
    let mut steady = Vec::with_capacity(frames);
    let mut steady_painted = 0usize;
    for _ in 0..frames {
        feed(&mut plugin, &mut seed, 512);
        let (ms, painted, _) = host_frame(ed.as_mut(), dt, scale);
        if painted {
            steady_painted += 1;
        }
        steady.push(ms);
    }
    let live_med = median(&mut live);
    let paint_med = median(&mut painted_ms);
    let idle_med = median(&mut idle);
    let settled_med = median(&mut settled);
    let steady_med = median(&mut steady);
    println!(
        "{w}x{h}{tag} live five-band frames={frames} median_ms={live_med:.3} painted_frames={} painted_median_ms={paint_med:.3} idle_median_ms={idle_med:.3} idle_painted={idle_painted} settle_frames={settle_frames} settled_idle_median_ms={settled_med:.3} settled_idle_painted={settled_painted} steady_live_median_ms={steady_med:.3} steady_live_painted={steady_painted}",
        painted_ms.len()
    );
}
