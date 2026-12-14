use openeq::OpenEQ;
use openeq::editor::OpenEqEditor;
use openeq::params::{band as bk, bp, g};
use openplugin::core::{Editor, EditorHost, Plugin};
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let frames = args
        .next()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(12)
        .max(1);
    let scale = args
        .next()
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(1.0);
    let mut plugin = OpenEQ::default();
    for (b, (ty, hz, db)) in [
        (1.0, 80.0, 2.0),
        (0.0, 250.0, -2.5),
        (0.0, 1000.0, 3.5),
        (0.0, 3500.0, -1.5),
        (2.0, 10000.0, 2.0),
    ]
    .into_iter()
    .enumerate()
    {
        for (k, v) in [
            (bk::TYPE, ty),
            (bk::FREQ, hz),
            (bk::GAIN, db),
            (bk::ACTIVE, 1.0),
            (bk::SHOWN, 1.0),
        ] {
            plugin.set_param_index(bp(b, k), v);
        }
    }
    for (i, v) in [
        (bp(1, bk::DYN_ON), 1.0),
        (bp(1, bk::DYN_ABOVE_ON), 1.0),
        (bp(2, bk::SPLIT_ON), 1.0),
        (bp(2, bk::SPLIT_TRANS), 4.0),
        (bp(2, bk::SPLIT_TAIL), -2.0),
        (g::SPECTRAL_AMOUNT, 0.45),
    ] {
        plugin.set_param_index(i, v);
    }
    plugin.prepare(48000.0, 512, 2);
    let mut seed = 0x2545_f491u32;
    for block in 0..60 {
        let mut ch = [vec![0.0f32; 512], vec![0.0f32; 512]];
        for i in 0..512 {
            let t = (block * 512 + i) as f32 / 48000.0 * std::f32::consts::TAU;
            let tone = 0.22 * (t * 110.0).sin()
                + 0.16 * (t * 440.0).sin()
                + 0.12 * (t * 1000.0).sin()
                + 0.08 * (t * 3200.0).sin()
                + 0.05 * (t * 8000.0).sin();
            for (c, out) in ch.iter_mut().enumerate() {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                out[i] = tone * (1.0 - 0.1 * c as f32)
                    + 0.06 * ((seed >> 8) as f32 / 16_777_216.0 - 0.5);
            }
        }
        let mut io: Vec<&mut [f32]> = ch.iter_mut().map(|c| c.as_mut_slice()).collect();
        plugin.process(&mut io, 512);
    }

    let mut ed = OpenEqEditor::new(EditorHost::detached());
    ed.bind(plugin.editor_state());
    ed.resize(1500, 860);
    for _ in 0..3 {
        ed.tick(1.0 / 60.0);
        std::hint::black_box(ed.render(scale));
    }
    let mut samples = Vec::with_capacity(frames);
    let mut checksum = 0u64;
    for _ in 0..frames {
        ed.tick(1.0 / 60.0);
        let start = Instant::now();
        let frame = ed.render(scale);
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
        checksum = checksum.wrapping_add(
            frame
                .pixels
                .iter()
                .fold(0u64, |sum, &p| sum.wrapping_add(p as u64)),
        );
    }
    samples.sort_by(f64::total_cmp);
    let median = samples[samples.len() / 2];
    println!(
        "frames={frames} scale={scale} median_ms={median:.3} fps={:.1} min_ms={:.3} max_ms={:.3} checksum={checksum}",
        1000.0 / median,
        samples[0],
        samples[samples.len() - 1]
    );
}
