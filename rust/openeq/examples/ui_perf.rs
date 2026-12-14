//! Headless editor frame time.
//!
//! `cargo run --release --example ui_perf -- 8`
//!
//! The number is how many live frames to time (default 8) after a short warmup.
//! A live frame is one host tick of a 1500×860 editor with five audible bands while
//! audio is running: `tick`, then `damage`, then `render` when anything changed.
//! Prints the median of those ticks, the median of the ticks that actually painted,
//! and the median of a following idle run with silence.

use openeq::params::{band as bk, bp};
use openeq::OpenEQ;
use openplugin::core::{Editor, EditorHost, Plugin};
use std::hint::black_box;
use std::time::Instant;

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

/// One host frame. Returns (milliseconds, painted).
fn host_frame(ed: &mut dyn Editor, dt: f32) -> (f64, bool) {
    let t = Instant::now();
    ed.tick(dt);
    let paint = match ed.damage() {
        Some(rects) if rects.is_empty() => false,
        _ => {
            let frame = ed.render(1.0);
            black_box(frame.pixels.len());
            black_box(frame.pixels.first().copied());
            true
        }
    };
    (t.elapsed().as_secs_f64() * 1000.0, paint)
}

fn main() {
    let frames: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(8).max(1);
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
    let mut seed = 1u32;
    for _ in 0..40 {
        let (mut l, mut r) = noise(&mut seed, 512);
        let mut io: [&mut [f32]; 2] = [&mut l, &mut r];
        plugin.process(&mut io, 512);
    }
    let mut ed = openeq::make_editor(EditorHost::detached()).expect("editor");
    ed.bind(plugin.editor_state());
    ed.resize(1500, 860);
    let (w, h) = ed.size();

    let dt = 1.0 / 60.0;
    for _ in 0..3 {
        let (mut l, mut r) = noise(&mut seed, 512);
        let mut io: [&mut [f32]; 2] = [&mut l, &mut r];
        plugin.process(&mut io, 512);
        host_frame(ed.as_mut(), dt);
    }

    let mut live = Vec::with_capacity(frames);
    let mut painted_ms = Vec::new();
    for _ in 0..frames {
        let (mut l, mut r) = noise(&mut seed, 512);
        let mut io: [&mut [f32]; 2] = [&mut l, &mut r];
        plugin.process(&mut io, 512);
        let (ms, painted) = host_frame(ed.as_mut(), dt);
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
        host_frame(ed.as_mut(), dt);
    }
    let mut idle = Vec::with_capacity(frames);
    let mut idle_painted = 0usize;
    for _ in 0..frames {
        let (ms, painted) = host_frame(ed.as_mut(), dt);
        if painted {
            idle_painted += 1;
        }
        idle.push(ms);
    }

    let mut settle_frames = 0usize;
    loop {
        let (_ms, painted) = host_frame(ed.as_mut(), dt);
        settle_frames += 1;
        if !painted || settle_frames >= 240 {
            break;
        }
    }
    let mut settled = Vec::with_capacity(frames);
    let mut settled_painted = 0usize;
    for _ in 0..frames {
        let (ms, painted) = host_frame(ed.as_mut(), dt);
        if painted {
            settled_painted += 1;
        }
        settled.push(ms);
    }

    // Steady live cost, after the curve has finished easing. Does not affect the numbers above.
    let mut steady = Vec::with_capacity(frames);
    let mut steady_painted = 0usize;
    for _ in 0..frames {
        let (mut l, mut r) = noise(&mut seed, 512);
        let mut io: [&mut [f32]; 2] = [&mut l, &mut r];
        plugin.process(&mut io, 512);
        let (ms, painted) = host_frame(ed.as_mut(), dt);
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
        "{w}x{h} live five-band frames={frames} median_ms={live_med:.3} painted_frames={} painted_median_ms={paint_med:.3} idle_median_ms={idle_med:.3} idle_painted={idle_painted} settle_frames={settle_frames} settled_idle_median_ms={settled_med:.3} settled_idle_painted={settled_painted} steady_live_median_ms={steady_med:.3} steady_live_painted={steady_painted}",
        painted_ms.len()
    );
}
