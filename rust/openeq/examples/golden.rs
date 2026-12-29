//! Bit-exact guard for performance work. Runs a fixed matrix of scenarios through the plugin and
//! hashes, after every block, what a host hears (every sample's bits and the latency) and what the
//! editor reads (meters, dynamics, suppressor display, graph snapshot, analyzer rings).
//!
//!   cargo run --release --example golden -- --out FILE     record, on the reference commit
//!   cargo run --release --example golden -- --check FILE   compare; exit 1 on any difference
//!   cargo run --release --example golden -- --bench [--bench-out F] [--bench-baseline F]
//!       steady-state CPU load of each scenario's setup (48 kHz, stereo + stereo sidechain, 64- and
//!       512-frame blocks, no events), median and 99th percentile, and the speed-up over a baseline
//!   extra flags: --only TEXT (scenarios whose name contains TEXT), --list, --iters N
//!
//! Linear-phase kernels are designed on a worker thread: the run holds the workers while a block is
//! processed and lets every submitted design finish between blocks, so the kernel a block hears
//! does not depend on thread timing.

use openeq::OpenEQ;
use openeq::dsp::response_model::StereoMode;
use openeq::params::{band as bk, bp, g, hp, hp_out, NUM_BANDS};
use openeq::shared::Shared;
use openplugin::prelude::*;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

#[derive(Clone)]
enum Ev {
    Set(usize, f32),
    Monitor(i32),
    Audition(i32),
    DetAudition(i32),
    Reset,
    Prepare(f32),
    Offline(bool),
}

#[derive(Clone)]
struct Scenario {
    name: String,
    rate: f32,
    ch: usize,
    sc: usize,
    blocks: Vec<usize>,
    setup: Vec<(usize, f32)>,
    events: Vec<(usize, Ev)>,
    nan: bool,
    offline: bool,
    /// Signed zeros and subnormals in the input (see `special`).
    special: bool,
}

/// Scenarios newer than the first golden file: one that lacks them says so without failing.
const HARMONICS: &str = "harmonics-";

const MIXED: [usize; 12] = [64, 1, 333, 512, 7, 1000, 2048, 32, 128, 256, 4096, 96];

fn fixed(n: usize, seconds: f32, rate: f32) -> Vec<usize> {
    vec![n; ((seconds * rate) as usize).div_ceil(n)]
}

/// Odd and small host blocks, for scenarios whose events need many blocks.
const SMALL: [usize; 15] = [64, 1, 333, 7, 32, 128, 256, 96, 17, 48, 3, 200, 31, 16, 512];

fn mixed(seconds: f32, rate: f32) -> Vec<usize> {
    pattern(&MIXED, seconds, rate)
}

fn small(seconds: f32, rate: f32) -> Vec<usize> {
    pattern(&SMALL, seconds, rate)
}

fn pattern(sizes: &[usize], seconds: f32, rate: f32) -> Vec<usize> {
    let total = (seconds * rate) as usize;
    let (mut v, mut sum, mut i) = (Vec::new(), 0, 0);
    while sum < total {
        v.push(sizes[i % sizes.len()]);
        sum += sizes[i % sizes.len()];
        i += 1;
    }
    v
}

fn sc(name: &str, rate: f32, ch: usize, sidechain: usize, blocks: Vec<usize>, setup: Vec<(usize, f32)>) -> Scenario {
    Scenario { name: name.into(), rate, ch, sc: sidechain, blocks, setup, events: Vec::new(), nan: false, offline: false, special: false }
}

/// All bands off, then the given bands on.
fn only(bands: &[Vec<(usize, f32)>]) -> Vec<(usize, f32)> {
    let mut v: Vec<(usize, f32)> = (0..NUM_BANDS).map(|i| (bp(i, bk::ACTIVE), 0.0)).collect();
    for b in bands {
        v.extend_from_slice(b);
    }
    v
}

fn band(i: usize, ty: usize, f: f32, gain: f32, q: f32, extra: &[(usize, f32)]) -> Vec<(usize, f32)> {
    let mut v = vec![(bp(i, bk::ACTIVE), 1.0), (bp(i, bk::TYPE), ty as f32), (bp(i, bk::FREQ), f), (bp(i, bk::GAIN), gain), (bp(i, bk::Q), q)];
    v.extend(extra.iter().map(|&(k, x)| (bp(i, k), x)));
    v
}

fn log_freq(i: usize, n: usize, lo: f32, hi: f32) -> f32 {
    lo * (hi / lo).powf(i as f32 / (n.max(2) - 1) as f32)
}

/// One band per type in `types`, cycling every per-band setting the band chain reads.
fn type_bands(first: usize, types: &[usize], phase: usize) -> Vec<Vec<(usize, f32)>> {
    const GAINS: [f32; 7] = [-12.0, 6.0, -3.5, 9.25, 0.5, -18.0, 2.0];
    const QS: [f32; 6] = [0.3, 0.71, 1.0, 2.5, 8.0, 0.05];
    const SLOPE_N: [f32; 5] = [0.0, 0.25, 0.5, 0.8, 1.0];
    const PANS: [f32; 4] = [0.0, -40.0, 70.0, 100.0];
    types
        .iter()
        .enumerate()
        .map(|(k, &ty)| {
            let j = k + phase;
            band(first + k, ty, log_freq(k, types.len(), 35.0, 17000.0), GAINS[j % 7], QS[j % 6], &[
                (bk::SLOPE, (j % 7) as f32),
                (bk::SLOPE_N, SLOPE_N[j % 5]),
                (bk::STEREO, (j % 6) as f32),
                (bk::PAN, PANS[j % 4]),
                (bk::PHASE, [0.0, 0.5, -1.0][j % 3]),
            ])
        })
        .collect()
}

/// Dynamic settings for band `i`, cycling sources, actions, the relative and the modern modes.
fn dyn_extra(j: usize) -> Vec<(usize, f32)> {
    vec![
        (bk::DYN_ON, 1.0),
        (bk::DYN_THRESH, [-30.0, -18.0, -42.0, -12.0][j % 4]),
        (bk::DYN_RANGE, [6.0, -9.0, 12.0, -4.0, 18.0][j % 5]),
        (bk::DYN_ATK, [1.0, 15.0, 80.0][j % 3]),
        (bk::DYN_REL, [20.0, 150.0, 900.0][j % 3]),
        (bk::DYN_ACT, (j % 2) as f32),
        (bk::DYN_KNEE, [0.0, 6.0, 18.0][j % 3]),
        (bk::DYN_SRC, (j % 6) as f32),
        (bk::DYN_BLEND, [0.0, 50.0, 100.0, 0.0][j % 4]),
        (bk::DYN_AHEAD, [0.0, 3.0, 0.0, 12.5][j % 4]),
        (bk::DYN_TRANS, [0.0, 40.0, 100.0][j % 3]),
        (bk::DYN_AUTO, [0.0, 0.0, 1.0][j % 3]),
        (bk::DYN_DET_LINK, [1.0, 0.0][j % 2]),
        (bk::DYN_DET_FREQ, [300.0, 2500.0, 80.0][j % 3]),
        (bk::DYN_DET_Q, [0.7, 3.0, 12.0][j % 3]),
        (bk::DYN_BELOW_ON, [0.0, 1.0, 0.0, 1.0][j % 4]),
        (bk::DYN_BELOW_RANGE, [6.0, -6.0][j % 2]),
        (bk::DYN_BELOW_RATIO, [100.0, 50.0, 200.0][j % 3]),
        (bk::DYN_ABOVE_ON, [0.0, 0.0, 1.0, 1.0][j % 4]),
        (bk::DYN_ABOVE_RANGE, [-6.0, 9.0][j % 2]),
        (bk::DYN_ABOVE_RATIO, [100.0, 150.0, 25.0][j % 3]),
        (bk::DYN_REL_FREE, [0.0, 1.0][(j / 2) % 2]),
        (bk::DYN_REL_FREQ, [500.0, 4000.0][j % 2]),
        (bk::DYN_REL_Q, [1.0, 0.4][j % 2]),
        (bk::DYN_REL_SRC, ((j + 3) % 6) as f32),
    ]
}

fn dyn_bands(first: usize, count: usize, phase: usize) -> Vec<Vec<(usize, f32)>> {
    const TYPES: [usize; 8] = [0, 1, 2, 9, 7, 21, 28, 39];
    (0..count)
        .map(|k| {
            let j = k + phase;
            let mut e = dyn_extra(j);
            e.push((bk::STEREO, (j % 6) as f32));
            band(first + k, TYPES[j % 8], log_freq(k, count, 60.0, 12000.0), [-6.0, 4.0, 0.0, -2.0][j % 4], [0.7, 1.5, 4.0][j % 3], &e)
        })
        .collect()
}

fn mix8() -> Vec<Vec<(usize, f32)>> {
    vec![
        band(0, 3, 40.0, 0.0, 0.7, &[(bk::SLOPE, 3.0)]),
        band(1, 1, 120.0, 3.0, 0.7, &[]),
        band(2, 0, 350.0, -4.0, 1.4, &[]),
        band(3, 0, 1200.0, 2.5, 0.9, &[(bk::STEREO, 1.0)]),
        band(4, 5, 3150.0, 0.0, 6.0, &[]),
        band(5, 2, 8000.0, 2.0, 0.7, &[(bk::STEREO, 2.0)]),
        band(6, 9, 5000.0, -3.0, 2.0, &[(bk::PAN, 30.0)]),
        band(7, 4, 18000.0, 0.0, 0.7, &[(bk::SLOPE, 2.0)]),
    ]
}

/// Parameter automation and editor actions through a session.
fn automation() -> Vec<(usize, Ev)> {
    use Ev::*;
    let mut e = Vec::new();
    for k in 0..25 {
        e.push((10 + 2 * k, Set(bp(2, bk::FREQ), 350.0 * 1.12f32.powi(k as i32))));
        e.push((11 + 2 * k, Set(bp(3, bk::GAIN), -6.0 + 0.5 * k as f32)));
        e.push((11 + 2 * k, Set(bp(6, bk::Q), 0.5 + 0.3 * k as f32)));
    }
    e.extend([
        (70, Set(bp(3, bk::ACTIVE), 0.0)),
        (90, Set(bp(3, bk::ACTIVE), 1.0)),
        (100, Set(bp(2, bk::SOLO), 1.0)),
        (130, Set(bp(2, bk::SOLO), 0.0)),
        (140, Set(bp(1, bk::STEREO), 5.0)),
        (150, Set(bp(4, bk::TYPE), 13.0)),
        (155, Set(bp(0, bk::SLOPE), 6.0)),
        (160, Set(g::BYPASS, 1.0)),
        (200, Set(g::BYPASS, 0.0)),
        (220, Set(g::OUTPUT_GAIN, 6.0)),
        (230, Set(g::STEREO_WIDTH, 150.0)),
        (240, Set(g::SIDE_GAIN, -6.0)),
        (250, Set(g::OUTPUT_PAN, 30.0)),
        (260, Set(g::INPUT_GAIN, -6.0)),
        (270, Set(g::GAIN_SCALE, 50.0)),
        (280, Set(g::POLARITY, 1.0)),
        (290, Set(g::POLARITY, 0.0)),
        (300, Set(g::DIGITAL_PLUS, 2.0)),
        (320, Set(g::ULTRA_PRECISION, 1.0)),
        (340, Set(g::ULTRA_PRECISION, 0.0)),
        (350, Set(g::DIGITAL_PLUS, 0.0)),
        (360, Set(bp(5, bk::PAN), -60.0)),
        (370, Set(g::BYPASS, 1.0)),
        (371, Set(g::BYPASS, 0.0)),
    ]);
    e
}

fn scenarios() -> Vec<Scenario> {
    let mut v = Vec::new();
    let (a44, a48, a96) = (44100.0, 48000.0, 96000.0);
    let types_a: Vec<usize> = (0..32).collect();
    let types_b: Vec<usize> = (32..48).chain(0..16).collect();
    let cut_types = [3, 4, 13, 14, 17, 18, 26, 33, 34, 46, 47];

    // The bench's own cases: factory defaults.
    v.push(sc("default/48k/64/st+sc2", a48, 2, 2, fixed(64, 1.0, a48), vec![]));
    v.push(sc("default/48k/512/st+sc2", a48, 2, 2, fixed(512, 1.0, a48), vec![]));
    v.push(sc("default/44k/32/mono+sc1", a44, 1, 1, fixed(32, 0.6, a44), vec![]));
    v.push(sc("default/96k/1024/st", a96, 2, 0, fixed(1024, 0.6, a96), vec![]));
    v.push(sc("default/48k/mixed/st+sc2", a48, 2, 2, mixed(1.0, a48), vec![]));

    // Every filter type, slope, stereo placement and pan.
    v.push(sc("typesA/48k/mixed/st", a48, 2, 0, mixed(1.0, a48), only(&type_bands(0, &types_a, 0))));
    v.push(sc("typesA/44k/64/mono", a44, 1, 0, fixed(64, 0.6, a44), only(&type_bands(0, &types_a, 3))));
    v.push(sc("typesB/96k/256/st+sc2", a96, 2, 2, fixed(256, 0.6, a96), only(&type_bands(0, &types_b, 1))));
    v.push(sc("typesB/48k/mixed/mono", a48, 1, 0, mixed(0.8, a48), only(&type_bands(0, &types_b, 5))));
    let cuts: Vec<Vec<(usize, f32)>> = (0..28)
        .map(|k| {
            let ty = cut_types[k % cut_types.len()];
            let low = matches!(ty, 3 | 13 | 17 | 26 | 33 | 46);
            let f = if low { 20.0 + 12.0 * k as f32 } else { 6000.0 + 450.0 * k as f32 };
            band(k, ty, f, 0.0, [0.5, 0.71, 1.3, 3.0][k % 4], &[(bk::SLOPE, (k % 7) as f32), (bk::SLOPE_N, (k % 9) as f32 / 8.0), (bk::STEREO, ((k / 3) % 6) as f32)])
        })
        .collect();
    v.push(sc("cuts/48k/128/st", a48, 2, 0, fixed(128, 0.8, a48), only(&cuts)));
    v.push(sc("cuts/44k/mixed/mono", a44, 1, 0, mixed(0.6, a44), only(&cuts)));
    let mut pans = type_bands(0, &[0, 1, 2, 9, 0, 1, 2, 9, 0, 1, 2, 9], 0);
    for (k, b) in pans.iter_mut().enumerate() {
        b.push((bp(k, bk::STEREO), [0.0, 5.0, 0.0, 5.0][k % 4]));
        b.push((bp(k, bk::PAN), [-100.0, -35.0, 20.0, 100.0, 60.0, -80.0][k % 6]));
    }
    v.push(sc("pans/48k/64/st", a48, 2, 0, fixed(64, 0.6, a48), only(&pans)));

    // Automation, solo, bypass fades, editor-driven changes.
    let mut s = sc("automation/48k/64/st+sc2", a48, 2, 2, fixed(64, 1.0, a48), only(&mix8()));
    s.events = automation();
    v.push(s.clone());
    s.name = "automation/44k/small/mono".into();
    s.rate = a44;
    s.ch = 1;
    s.sc = 0;
    s.blocks = small(1.2, a44);
    v.push(s);
    let mut s = sc("solo-toggles/48k/32/st", a48, 2, 0, fixed(32, 0.6, a48), only(&type_bands(0, &(0..16).collect::<Vec<_>>(), 2)));
    for k in 0..30 {
        let b = (k * 7) % 16;
        s.events.push((5 + 25 * k, Ev::Set(bp(b, if k % 3 == 0 { bk::SOLO } else { bk::ACTIVE }), (k % 2) as f32)));
    }
    v.push(s);

    // Dynamic EQ.
    v.push(sc("dyn4/48k/64/st+sc2", a48, 2, 2, fixed(64, 1.0, a48), only(&dyn_bands(0, 4, 0))));
    v.push(sc("dyn32/48k/mixed/st+sc2", a48, 2, 2, mixed(1.0, a48), only(&dyn_bands(0, 32, 0))));
    v.push(sc("dyn12/44k/256/mono+sc1", a44, 1, 1, fixed(256, 0.8, a44), only(&dyn_bands(0, 12, 5))));
    v.push(sc("dyn12/96k/128/st", a96, 2, 0, fixed(128, 0.6, a96), only(&dyn_bands(0, 12, 2))));
    let mut s = sc("dyn-lookahead/48k/64/st+sc2", a48, 2, 2, fixed(64, 1.0, a48), only(&dyn_bands(0, 6, 1)));
    s.setup.extend([(g::LOOKAHEAD_ON, 1.0), (g::LOOKAHEAD_MS, 10.0)]);
    s.events = vec![(200, Ev::Set(g::LOOKAHEAD_ON, 0.0)), (400, Ev::Set(g::LOOKAHEAD_MS, 4.0)), (450, Ev::Set(g::LOOKAHEAD_ON, 1.0))];
    v.push(s);

    // Transient / tonal split.
    let mut split = mix8();
    for (k, b) in split.iter_mut().enumerate().take(5) {
        b.extend([(bp(k, bk::SPLIT_ON), 1.0), (bp(k, bk::SPLIT_TRANS), [6.0, -9.0, 3.0, 12.0, -4.0][k]), (bp(k, bk::SPLIT_TAIL), [-6.0, 4.0, 0.0, -12.0, 2.0][k])]);
    }
    let mut s = sc("split/48k/64/st+sc2", a48, 2, 2, fixed(64, 1.0, a48), only(&split));
    s.setup.extend([(g::SPLIT_SOURCE, 2.0), (g::SPLIT_SEPARATION, 0.7), (g::SPLIT_DECAY, 0.3), (g::SPLIT_SMOOTHING_MS, 12.0)]);
    s.events = vec![
        (100, Ev::Set(g::SPLIT_SOLO, 1.0)),
        (200, Ev::Set(g::SPLIT_SOLO, 2.0)),
        (300, Ev::Set(g::SPLIT_SOLO, 0.0)),
        (350, Ev::Set(bp(0, bk::SPLIT_TRANS), -3.0)),
        (400, Ev::Set(bp(1, bk::SPLIT_ON), 0.0)),
        (500, Ev::Set(g::SPLIT_SEPARATION, 0.2)),
    ];
    v.push(s);
    let mut s = sc("split+dyn/96k/mixed/mono", a96, 1, 0, mixed(0.6, a96), only(&split));
    s.setup.extend(dyn_bands(5, 3, 0).concat());
    s.setup.extend([(bp(5, bk::SPLIT_ON), 1.0), (bp(5, bk::SPLIT_TRANS), 5.0)]);
    v.push(s);

    // Linear phase and its relatives (kernels from the worker thread).
    let mut lp_bands = mix8();
    lp_bands.push(band(8, 8, 900.0, 0.0, 1.0, &[]));
    lp_bands.push(band(9, 0, 2500.0, 4.0, 2.0, &[(bk::DYN_ON, 1.0)]));
    let lp_cases = [
        ("lp-q0/48k/64/st", a48, 2, 64, 1.0, 0.0, 0.0, 0.0, 1.0),
        ("lp-q1/44k/mixed/mono", a44, 1, 0, 1.0, 1.0, 1.0, 0.4, 0.0),
        ("lp-q2/48k/512/st", a48, 2, 512, 1.0, 2.0, 2.0, 0.0, 2.0),
        ("lp-q3/48k/1024/st", a48, 2, 1024, 1.0, 3.0, 3.0, 0.0, 1.0),
        ("analog/48k/64/st", a48, 2, 64, 2.0, 1.0, 0.0, 0.0, 1.0),
        ("mix/48k/256/st", a48, 2, 256, 3.0, 1.0, 4.0, 0.0, 1.0),
        ("analog-zl/48k/128/st", a48, 2, 128, 4.0, 1.0, 0.0, 0.0, 1.0),
        ("analog-zl/44k/mixed/mono", a44, 1, 0, 4.0, 2.0, 5.0, 0.0, 0.0),
    ];
    for (name, rate, ch, block, mode, quality, window, wparam, pad) in lp_cases {
        let blocks = if block == 0 { mixed(0.6, rate) } else { fixed(block, 0.6, rate) };
        let mut s = sc(name, rate, ch, 0, blocks, only(&lp_bands));
        s.setup.extend([(g::PROCESSING_MODE, mode), (g::LINEAR_PHASE_QUALITY, quality), (g::WINDOW_SHAPE, window), (g::WINDOW_PARAMETER, wparam), (g::IMPULSE_PADDING, pad), (g::MIX_CROSSOVER, 3.0)]);
        if name.starts_with("lp-q0") {
            s.events = vec![(100, Ev::Set(bp(2, bk::GAIN), 5.0)), (200, Ev::Set(bp(3, bk::FREQ), 2400.0)), (300, Ev::Set(g::LINEAR_PHASE_QUALITY, 1.0))];
        }
        v.push(s);
    }
    let mut s = sc("mode-switch/48k/64/st+sc2", a48, 2, 2, fixed(64, 1.2, a48), only(&mix8()));
    s.events = vec![
        (50, Ev::Set(g::PROCESSING_MODE, 1.0)),
        (150, Ev::Set(g::PROCESSING_MODE, 2.0)),
        (250, Ev::Set(g::PROCESSING_MODE, 0.0)),
        (350, Ev::Set(g::PROCESSING_MODE, 4.0)),
        (450, Ev::Set(g::PROCESSING_MODE, 3.0)),
        (550, Ev::Set(g::PROCESSING_MODE, 0.0)),
    ];
    v.push(s);

    // 2x oversampling, its switch (the spare engine), 117-bit precision, Digital+.
    let mut os8 = mix8();
    os8.extend(dyn_bands(8, 2, 0));
    let mut s = sc("os2x/48k/64/st+sc2", a48, 2, 2, fixed(64, 0.8, a48), only(&os8));
    s.setup.push((g::OVERSAMPLE2X, 1.0));
    v.push(s);
    let mut s = sc("os2x/44k/mixed/mono", a44, 1, 0, mixed(0.6, a44), only(&os8));
    s.setup.push((g::OVERSAMPLE2X, 1.0));
    v.push(s);
    let mut s = sc("os-switch/48k/128/st", a48, 2, 0, fixed(128, 1.0, a48), only(&mix8()));
    s.events = vec![(50, Ev::Set(g::OVERSAMPLE2X, 1.0)), (150, Ev::Set(g::OVERSAMPLE2X, 0.0)), (250, Ev::Set(g::OVERSAMPLE2X, 1.0))];
    v.push(s);
    let mut ultra = type_bands(0, &[0, 1, 2, 3, 4, 5, 9, 13, 21, 28, 35, 40], 4);
    ultra.extend(dyn_bands(12, 2, 0));
    let mut s = sc("ultra/48k/64/st", a48, 2, 0, fixed(64, 0.6, a48), only(&ultra));
    s.setup.push((g::ULTRA_PRECISION, 1.0));
    v.push(s);
    let mut s = sc("ultra/44k/mixed/mono+sc1", a44, 1, 1, mixed(0.5, a44), only(&ultra));
    s.setup.push((g::ULTRA_PRECISION, 1.0));
    v.push(s);
    let mut s = sc("dplus/48k/64/st", a48, 2, 0, fixed(64, 0.8, a48), only(&mix8()));
    s.setup.push((g::DIGITAL_PLUS, 4.0));
    s.events = vec![(100, Ev::Set(g::DIGITAL_PLUS, 1.0)), (200, Ev::Set(g::DIGITAL_PLUS, 3.0)), (300, Ev::Set(g::DIGITAL_PLUS, 0.0))];
    v.push(s);

    // Drive, the resonance suppressor, globals, auto gain.
    let mut s = sc("drive/48k/64/st", a48, 2, 0, fixed(64, 0.8, a48), only(&mix8()));
    s.setup.push((g::DRIVE, 0.6));
    s.events = vec![(100, Ev::Set(g::DRIVE, 0.2)), (200, Ev::Set(g::DRIVE, 0.95)), (300, Ev::Set(g::DRIVE, 0.0))];
    v.push(s);
    let mut spec = mix8();
    for (k, b) in spec.iter_mut().enumerate().take(3) {
        b.push((bp(k + 1, bk::SUPPRESS), [0.8, -0.5, 0.3][k]));
    }
    let spectral = [(g::SPECTRAL_AMOUNT, 0.7), (g::SPECTRAL_THRESH, -60.0), (g::SPECTRAL_FREQ, 2500.0), (g::SPECTRAL_OCT, 4.0), (g::SPECTRAL_SHARP, 0.7)];
    let mut s = sc("spectral/48k/64/st+sc2", a48, 2, 2, fixed(64, 1.0, a48), only(&spec));
    s.setup.extend(spectral);
    s.events = vec![
        (100, Ev::Set(g::SPECTRAL_M_S, 1.0)),
        (180, Ev::Set(g::SPECTRAL_DELTA, 1.0)),
        (260, Ev::Set(g::SPECTRAL_DELTA, 0.0)),
        (300, Ev::Set(g::SPECTRAL_HARD, 1.0)),
        (380, Ev::Set(g::SPECTRAL_SIDECHAIN, 1.0)),
        (460, Ev::Set(g::SPECTRAL_LINK, 0.3)),
        (540, Ev::Set(g::SPECTRAL_MIX, 0.5)),
        (620, Ev::Set(g::SPECTRAL_AMOUNT, 0.0)),
    ];
    v.push(s);
    let mut s = sc("spectral/44k/mixed/mono+sc1", a44, 1, 1, mixed(0.6, a44), only(&spec));
    s.setup.extend(spectral);
    s.setup.extend([(g::SPECTRAL_SIDECHAIN, 1.0), (g::SPECTRAL_SELECT, 0.9), (g::SPECTRAL_ATTACK, 0.8), (g::SPECTRAL_RELEASE, 0.05)]);
    v.push(s);
    let mut s = sc("globals/48k/64/st", a48, 2, 0, fixed(64, 0.8, a48), only(&mix8()));
    s.setup.extend([(g::POLARITY, 1.0), (g::AUTO_GAIN, 1.0), (g::STEREO_WIDTH, 40.0), (g::SIDE_GAIN, -12.0), (g::OUTPUT_PAN, -50.0), (g::INPUT_GAIN, 6.0), (g::OUTPUT_GAIN, -3.0), (g::GAIN_SCALE, -100.0)]);
    s.events = vec![(100, Ev::Set(g::SIDE_GAIN, -100.0)), (200, Ev::Set(g::STEREO_WIDTH, 200.0)), (300, Ev::Set(bp(1, bk::GAIN), -8.0))];
    v.push(s);

    // Editor-side monitoring: monitor modes, band audition, detector audition.
    let mut s = sc("monitor/48k/64/st", a48, 2, 0, fixed(64, 1.0, a48), only(&os8));
    s.events = vec![
        (40, Ev::Monitor(1)),
        (80, Ev::Monitor(2)),
        (120, Ev::Monitor(3)),
        (160, Ev::Monitor(4)),
        (200, Ev::Monitor(0)),
        (240, Ev::Audition(2)),
        (300, Ev::Audition(0)),
        (360, Ev::Audition(7)),
        (420, Ev::Audition(-1)),
        (460, Ev::DetAudition(8)),
        (560, Ev::DetAudition(-1)),
    ];
    v.push(s);

    // Hostile input and host behaviour.
    let mut s = sc("nan/48k/64/st+sc2", a48, 2, 2, fixed(64, 0.8, a48), only(&os8));
    s.nan = true;
    v.push(s);
    let mut s = sc("nan/44k/mixed/mono", a44, 1, 0, mixed(0.6, a44), only(&os8));
    s.nan = true;
    v.push(s);
    let mut s = sc("host/48k/small/st+sc2", a48, 2, 2, small(0.5, a48), only(&os8));
    s.events = vec![(30, Ev::Reset), (60, Ev::Prepare(44100.0)), (90, Ev::Prepare(96000.0)), (120, Ev::Reset)];
    v.push(s);
    let mut s = sc("offline/48k/512/st", a48, 2, 0, fixed(512, 0.8, a48), only(&lp_bands));
    s.setup.extend([(g::PROCESSING_MODE, 1.0), (g::RENDER_QUALITY, 4.0), (g::RENDER_OVERSAMPLE, 2.0)]);
    s.offline = true;
    s.events = vec![(30, Ev::Offline(false)), (60, Ev::Offline(true))];
    v.push(s);

    // Everything at once.
    let mut kitchen = type_bands(0, &(0..20).collect::<Vec<_>>(), 1);
    kitchen.extend(dyn_bands(20, 8, 3));
    for k in [1, 4, 22] {
        kitchen.push(vec![(bp(k, bk::SPLIT_ON), 1.0), (bp(k, bk::SPLIT_TRANS), 4.0), (bp(k, bk::SPLIT_TAIL), -3.0), (bp(k, bk::SUPPRESS), 0.5)]);
    }
    let globals = [(g::DRIVE, 0.4), (g::SPECTRAL_AMOUNT, 0.5), (g::OVERSAMPLE2X, 1.0), (g::DIGITAL_PLUS, 2.0), (g::STEREO_WIDTH, 120.0), (g::AUTO_GAIN, 1.0), (g::LOOKAHEAD_ON, 1.0), (g::LOOKAHEAD_MS, 5.0)];
    let mut s = sc("kitchen/48k/64/st+sc2", a48, 2, 2, fixed(64, 0.6, a48), only(&kitchen));
    s.setup.extend(globals);
    s.events = automation().into_iter().filter(|(_, e)| !matches!(e, Ev::Set(i, _) if *i == g::ULTRA_PRECISION)).collect();
    v.push(s);
    let mut s = sc("kitchen-ultra/44k/small/mono+sc1", a44, 1, 1, small(0.3, a44), only(&kitchen));
    s.setup.extend(globals);
    s.setup.push((g::ULTRA_PRECISION, 1.0));
    v.push(s);

    // Every band off: the fixed cost of a block (sanitizing, meters, analyzers, hand-off).
    v.push(sc("idle/48k/64/st+sc2", a48, 2, 2, fixed(64, 1.0, a48), only(&[])));

    // Harmonics over the same 32 bands, so the bench cases differ by the harmonics alone.
    for (name, count, main) in [("0", 0, false), ("1", 1, false), ("8", 8, false), ("32", 32, false), ("main", 0, true), ("drive-main", 0, true)] {
        let types: Vec<usize> = (0..32).map(|k| [0, 1, 2, 3, 4, 5, 7, 9][k % 8]).collect();
        let mut s = sc(&format!("{HARMONICS}{name}/48k/64/st"), a48, 2, 0, fixed(64, 0.6, a48), only(&type_bands(0, &types, 0)));
        s.setup.extend((0..count).flat_map(|i| (0..4).map(move |k| (hp(i, k), 30.0 + 10.0 * k as f32))));
        if main {
            s.setup.extend((0..4).map(|k| (hp_out(k), 50.0)));
        }
        if name == "drive-main" {
            s.setup.push((g::DRIVE, 0.4));
        }
        if count > 0 || main {
            let at = |k: usize| if main { hp_out(k) } else { hp(0, k) };
            s.events = vec![(100, Ev::Set(at(0), 90.0)), (150, Ev::Set(at(1), 0.0)), (200, Ev::Set(bp(0, bk::FREQ), 900.0)), (250, Ev::Set(bp(0, bk::ACTIVE), 0.0)), (300, Ev::Set(bp(0, bk::ACTIVE), 1.0)), (350, Ev::Reset)];
        }
        v.push(s);
    }

    // 0 dB bands in every placement, fading and changing, over signed zeros and subnormals: what
    // the band chain may pass through unfiltered and what it must not.
    let zero: Vec<Vec<(usize, f32)>> = (0..12)
        .map(|k| {
            let (ty, gain) = [(0, 0.0), (1, 0.0), (2, 0.0), (0, 0.0), (9, 0.0), (0, 0.0), (0, 4.0), (7, 0.0), (0, 0.0), (11, 0.0), (1, 0.0), (0, 0.0)][k];
            band(k, ty, log_freq(k, 12, 60.0, 12000.0), gain, [0.7, 1.0, 2.0][k % 3], &[(bk::STEREO, (k % 6) as f32), (bk::PAN, [0.0, -40.0, 70.0, 100.0, -100.0, 25.0][k % 6])])
        })
        .collect();
    let mut s = sc("zero-db/48k/mixed/st+sc2", a48, 2, 2, mixed(1.2, a48), only(&zero));
    s.special = true;
    for k in 0..12 {
        let (at, b) = (3 + 6 * k, (k * 5) % 12);
        s.events.push((at, Ev::Set(bp(b, bk::ACTIVE), 0.0)));
        s.events.push((at + 1, Ev::Set(bp(3, bk::GAIN), if k % 2 == 0 { 2.5 } else { 0.0 })));
        s.events.push((at + 2, Ev::Set(bp(b, bk::ACTIVE), 1.0)));
        if k % 4 == 2 {
            s.events.push((at + 3, Ev::Set(bp(b, bk::SOLO), 1.0)));
            s.events.push((at + 5, Ev::Set(bp(b, bk::SOLO), 0.0)));
        }
        if k % 3 == 1 {
            s.events.push((at + 4, Ev::Set(bp(5, bk::STEREO), (k % 6) as f32)));
        }
    }
    s.events.push((40, Ev::Set(g::BYPASS, 1.0)));
    s.events.push((47, Ev::Set(g::BYPASS, 0.0)));
    v.push(s.clone());
    s.name = "zero-db/44k/small/mono".into();
    s.rate = a44;
    s.ch = 1;
    s.sc = 0;
    s.blocks = small(0.6, a44);
    v.push(s);
    v
}

fn noise(seed: u64, t: usize, c: usize) -> f32 {
    let mut x = seed ^ (t as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((c as u64 + 1) << 56);
    x ^= x >> 33;
    x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    x ^= x >> 33;
    x = x.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    x ^= x >> 33;
    (x >> 40) as f32 / (1u64 << 23) as f32 - 1.0
}

/// The main input: 200 ms segments of noise, a chirp, clicks, silence, loud and quiet material.
fn input(t: usize, c: usize, rate: f32, nan: bool) -> f32 {
    if nan && t % 4801 == 100 {
        return [f32::NAN, f32::INFINITY, f32::NEG_INFINITY][(t / 4801) % 3];
    }
    let sec = t as f64 / rate as f64;
    let n = noise(0x5EED, t, c);
    match (t / (rate as usize / 5)) % 7 {
        0 => 0.25 * n,
        1 => (0.5 * (2.0 * std::f64::consts::PI * 40.0 * (sec * 3.0).exp()).sin()) as f32 * if c == 0 { 1.0 } else { 0.7 },
        2 => if t % 997 < 2 { 0.9 } else { 0.0 },
        3 => 0.0,
        4 => 0.95 * n.signum() * n.abs().sqrt(),
        5 => 1.0e-4 * n,
        _ => (0.3 * (2.0 * std::f64::consts::PI * 1000.0 * sec).sin()) as f32 + 0.05 * n,
    }
}

/// `x` with runs of -0, subnormals, and tiny normals whose mid/side difference underflows.
fn special(t: usize, c: usize, x: f32) -> f32 {
    match (t + 31 * c) % 2003 {
        0..=299 => -0.0,
        300..=339 => [1.4e-38, 1.5e-38][c % 2],
        340..=379 => [1.0e-40, -3.0e-41, 0.0, -0.0][t % 4],
        _ if t % 53 == 5 => [1.0e-40, -1.0e-40][c % 2],
        _ if t % 97 == 3 => -0.0,
        _ => x,
    }
}

/// The sidechain: noise bursts, so external detectors open and close.
fn side(t: usize, c: usize, rate: f32) -> f32 {
    let on = (t / (rate as usize / 20)).is_multiple_of(3);
    noise(0xD00D, t, c) * if on { 0.6 } else { 0.02 }
}

#[derive(Clone, Copy)]
struct H(u64);

impl H {
    fn w(&mut self, x: u32) {
        self.0 = (self.0.rotate_left(5) ^ x as u64).wrapping_mul(0x517C_C1B7_2722_0A95);
    }
    fn f(&mut self, x: f32) {
        self.w(x.to_bits());
    }
    fn d(&mut self, x: f64) {
        let b = x.to_bits();
        self.w(b as u32);
        self.w((b >> 32) as u32);
    }
}

type Row = [u64; 4]; // audio+latency, meters, graph, analyzer rings

fn observe(shared: &Shared, ring: &mut [f32; 4096], row: &mut Row) {
    let mut m = H(1);
    for c in 0..2 {
        m.f(shared.meter_peak[c].load());
        m.f(shared.meter_rms[c].load());
        m.f(shared.input_peak[c].load());
        m.f(shared.input_rms[c].load());
    }
    m.f(shared.meter_max_peak.load());
    m.f(shared.input_max_peak.load());
    m.w(shared.meter_clipped.load(Ordering::Relaxed) as u32);
    m.w(shared.nonfinite_recoveries.load(Ordering::Relaxed) as u32);
    m.f(shared.split_transient_meter.load());
    m.f(shared.split_tonal_meter.load());
    m.f(shared.split_ratio_meter.load());
    for i in 0..NUM_BANDS {
        m.f(shared.dyn_envelope_db[i].load());
        m.f(shared.dyn_gain_db[i].load());
        m.f(shared.dyn_threshold_db[i].load());
    }
    for b in 0..openeq::dsp::resonance::DISPLAY_BANDS {
        m.f(shared.reduction.get(b));
    }
    m.w(shared.reported_latency.load(Ordering::Relaxed) as u32);
    m.f(shared.base_sample_rate.load());
    for f in [&shared.oversampling, &shared.spectral_active, &shared.split_spectrum_active, &shared.lp_omits_dynamics, &shared.lp_omits_all_pass, &shared.lp_omits_split] {
        m.w(f.load(Ordering::Relaxed) as u32);
    }
    row[1] = m.0;

    let snap = shared.graph.read();
    let mut gh = H(2);
    gh.d(snap.sample_rate);
    for b in &snap.bands {
        gh.w(b.commanded_active as u32 | (b.audible as u32) << 1 | (b.split_on as u32) << 2);
        gh.w(b.ty.index() as u32);
        gh.w(b.stereo_mode as u32);
        for x in [b.target_frequency, b.target_gain_db, b.applied_frequency, b.applied_gain_db, b.applied_q, b.pan, b.split_trans_db, b.split_tail_db] {
            gh.f(x);
        }
        gh.w(b.slope_db as u32);
        gh.w(b.stage_count as u32);
        for s in b.stages.iter().chain(b.tail_stages.iter()) {
            gh.w(s.order as u32);
            for c in s.c {
                gh.f(c);
            }
        }
    }
    row[2] = gh.0;

    let mut rh = H(3);
    for r in [&shared.pre_l, &shared.pre_r, &shared.post_l, &shared.post_r, &shared.side_l, &shared.side_r, &shared.split_trans_l, &shared.split_trans_r, &shared.split_tonal_l, &shared.split_tonal_r] {
        r.copy_latest(ring);
        for &x in ring.iter() {
            rh.f(x);
        }
    }
    row[3] = rh.0;
}

fn run(s: &Scenario) -> Vec<Row> {
    let mut p = OpenEQ::default();
    let shared: Arc<Shared> = p.editor_state().and_then(|e| e.downcast::<Shared>().ok()).expect("OpenEQ editor state is Shared");
    for &(i, x) in &s.setup {
        p.set_param_index(i, x);
    }
    if s.offline {
        p.set_offline(true);
    }
    let max_block = s.blocks.iter().copied().max().unwrap_or(64);
    let mut rate = s.rate;
    // Designs land only between blocks, so a run does not depend on thread timing.
    p.prepare(rate, max_block, s.ch);
    settle(&p, &s.name);
    let mut ring = Box::new([0.0f32; 4096]);
    let mut rows = Vec::with_capacity(s.blocks.len());
    let mut io: Vec<Vec<f32>> = vec![vec![0.0; max_block]; s.ch];
    let mut sides: Vec<Vec<f32>> = vec![vec![0.0; max_block]; s.sc];
    let mut t = 0usize;
    for (k, &n) in s.blocks.iter().enumerate() {
        for (_, e) in s.events.iter().filter(|(at, _)| *at == k) {
            match *e {
                Ev::Set(i, x) => {
                    p.set_param_index(i, x);
                }
                Ev::Monitor(m) => shared.set_monitor_mode(m),
                Ev::Audition(b) => shared.set_audition(b >= 0, b),
                Ev::DetAudition(b) => shared.set_detector_audition(b >= 0, b),
                Ev::Reset => p.reset(),
                Ev::Prepare(r) => {
                    rate = r;
                    p.prepare(r, max_block, s.ch);
                }
                Ev::Offline(o) => p.set_offline(o),
            }
        }
        settle(&p, &s.name);
        for (c, buf) in io.iter_mut().enumerate() {
            for (i, x) in buf[..n].iter_mut().enumerate() {
                *x = input(t + i, c, rate, s.nan);
                if s.special {
                    *x = special(t + i, c, *x);
                }
            }
        }
        for (c, buf) in sides.iter_mut().enumerate() {
            for (i, x) in buf[..n].iter_mut().enumerate() {
                *x = side(t + i, c, rate);
            }
        }
        {
            let mut chans: Vec<&mut [f32]> = io.iter_mut().map(|b| &mut b[..n]).collect();
            if s.sc > 0 {
                let sc: Vec<&[f32]> = sides.iter().map(|b| &b[..n]).collect();
                p.process_buses(&mut chans, Some(&sc), n);
            } else {
                p.process(&mut chans, n);
            }
        }
        let mut row: Row = [0; 4];
        let mut a = H(0);
        for buf in &io {
            for &x in &buf[..n] {
                a.f(x);
            }
        }
        a.w(p.latency() as u32);
        row[0] = a.0;
        observe(&shared, &mut ring, &mut row);
        rows.push(row);
        settle(&p, &s.name);
        t += n;
    }
    rows
}

/// Release the kernel workers, wait until every submitted design is done, hold them again.
fn settle(p: &OpenEQ, name: &str) {
    p.hold_kernel_designs(false);
    let start = std::time::Instant::now();
    while !p.kernel_designs_settled() {
        assert!(start.elapsed() < Duration::from_secs(20), "{name}: a kernel design did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
    p.hold_kernel_designs(true);
}

/// Median and 99th-percentile load (block time / block duration) of `s`'s setup in steady state.
fn bench(s: &Scenario, block: usize, iters: usize) -> (f64, f64) {
    let rate = 48000.0f32;
    let mut p = OpenEQ::default();
    for &(i, x) in &s.setup {
        p.set_param_index(i, x);
    }
    if s.offline {
        p.set_offline(true);
    }
    p.prepare(rate, block, 2);
    settle(&p, &s.name);
    let mut io = vec![vec![0.0f32; block]; 2];
    let mut sides = vec![vec![0.0f32; block]; 2];
    let warm = 100;
    let mut loads = Vec::with_capacity(iters);
    for k in 0..warm + iters {
        let t = k * block;
        for c in 0..2 {
            for i in 0..block {
                io[c][i] = input(t + i, c, rate, false);
                sides[c][i] = side(t + i, c, rate);
            }
        }
        let mut chans: Vec<&mut [f32]> = io.iter_mut().map(|b| b.as_mut_slice()).collect();
        let sc: Vec<&[f32]> = sides.iter().map(|b| b.as_slice()).collect();
        let start = std::time::Instant::now();
        p.process_buses(std::hint::black_box(&mut chans), Some(&sc), block);
        let el = start.elapsed().as_secs_f64();
        if k < warm {
            settle(&p, &s.name);
        } else {
            loads.push(el / (block as f64 / rate as f64));
        }
    }
    loads.sort_by(|a, b| a.total_cmp(b));
    (loads[loads.len() / 2], loads[loads.len() * 99 / 100])
}

/// The lane operations a bit-exact band chain must do per host sample in setup `s` under bench
/// conditions, counted from the designed stages it publishes: per stage one multiply per
/// coefficient other than 0 and +-1 and one addition per sum of two terms that can both be
/// non-zero (9 for a second-order stage, 5 first-order, 0 identity; 117-bit precision: 5 and 11
/// operations per multiply and addition); Stereo and MidSide bands on two lanes, the others on one;
/// twice at 2x oversampling (the published graph's rate). The split runs every band again on its
/// second chain; that is counted for the bands without a split (their second design is the first),
/// not for the split bands, whose published second design may stand in for one of another length.
/// `FLOOR_BANDS=<setup name prefix>` prints the counted stages band by band.
fn chain_ops(s: &Scenario) -> (f64, f64) {
    let mut p = OpenEQ::default();
    let shared: Arc<Shared> = p.editor_state().and_then(|e| e.downcast::<Shared>().ok()).expect("OpenEQ editor state is Shared");
    for &(i, x) in &s.setup {
        p.set_param_index(i, x);
    }
    if s.offline {
        p.set_offline(true);
    }
    p.prepare(48000.0, 64, 2);
    settle(&p, &s.name);
    let mut io = vec![vec![0.0f32; 64]; 2];
    let mut sides = vec![vec![0.0f32; 64]; 2];
    for k in 0..100 {
        for c in 0..2 {
            for i in 0..64 {
                io[c][i] = input(k * 64 + i, c, 48000.0, false);
                sides[c][i] = side(k * 64 + i, c, 48000.0);
            }
        }
        let mut chans: Vec<&mut [f32]> = io.iter_mut().map(|b| b.as_mut_slice()).collect();
        let sc: Vec<&[f32]> = sides.iter().map(|b| b.as_slice()).collect();
        p.process_buses(&mut chans, Some(&sc), 64);
        settle(&p, &s.name);
    }
    let ultra = s.setup.iter().any(|&(i, x)| i == g::ULTRA_PRECISION && x > 0.5);
    let (mul, add) = if ultra { (5.0, 11.0) } else { (1.0, 1.0) };
    let ops = |c: &[f32; 5]| {
        let [b0, b1, b2, a1, a2] = c.map(|x| x != 0.0);
        let muls = c.iter().filter(|x| ![0.0, 1.0, -1.0].contains(*x)).count();
        let terms = |t: &[bool]| t.iter().filter(|&&x| x).count().saturating_sub(1);
        let adds = terms(&[b0, b1 || a1 || b2 || a2]) + terms(&[b1, a1, b2 || a2]) + terms(&[b2, a2]);
        muls as f64 * mul + adds as f64 * add
    };
    let snap = shared.graph.read();
    let split = snap.bands.iter().any(|b| b.audible && b.split_on);
    let mut total = 0.0;
    for b in snap.bands.iter().filter(|b| b.audible) {
        let lanes = if matches!(b.stereo_mode, StereoMode::Stereo | StereoMode::MidSide) { 2.0 } else { 1.0 };
        let main: f64 = b.stages[..b.stage_count].iter().map(|st| ops(&st.c)).sum();
        let tail = if split && !b.split_on { main } else { 0.0 };
        total += lanes * (main + tail);
        if std::env::var("FLOOR_BANDS").is_ok_and(|v| s.name.starts_with(v.as_str())) {
            eprintln!("{} band ty={:?} mode={:?} n={} lanes={lanes} main={main} tail={tail} c={:?}", s.name, b.ty, b.stereo_mode, b.stage_count, b.stages[..b.stage_count].iter().map(|st| st.c).collect::<Vec<_>>());
        }
    }
    // The designs' own rate: 96 kHz at 2x oversampling, where the chain runs twice per host sample.
    assert!(snap.sample_rate == 48000.0 || snap.sample_rate == 96000.0, "{}: graph at {} Hz", s.name, snap.sample_rate);
    (total * snap.sample_rate / 48000.0, snap.sample_rate / 48000.0)
}

/// G independent two-lane stages interleaved sample by sample (5 multiplies, 4 additions per
/// lane, as the chain's), the best time per two-lane stage-sample in ns.
fn stage_peak<const G: usize>(reps: usize) -> f64 {
    const C: [f64; 5] = [0.2, 0.31, 0.17, -0.9, 0.35];
    let mut x = vec![[[0.0f64; 2]; G]; 512];
    let mut best = f64::MAX;
    for _ in 0..reps {
        for (t, v) in x.iter_mut().enumerate() {
            *v = [[(t % 13) as f64 * 0.01 - 0.06, 0.02]; G];
        }
        let mut z = [[[0.0f64; 2]; 2]; G];
        let t0 = std::time::Instant::now();
        for v in x.iter_mut() {
            for (x, z) in v.iter_mut().zip(&mut z) {
                let [b0, b1, b2, a1, a2] = *std::hint::black_box(&C);
                let out = [x[0] * b0 + z[0][0], x[1] * b0 + z[0][1]];
                *z = [[x[0] * b1 - out[0] * a1 + z[1][0], x[1] * b1 - out[1] * a1 + z[1][1]], [x[0] * b2 - out[0] * a2, x[1] * b2 - out[1] * a2]];
                *x = out;
            }
        }
        best = best.min(t0.elapsed().as_secs_f64());
        std::hint::black_box(&x);
    }
    best * 1e9 / (512 * G) as f64
}

/// The band chain's floor for every bench setup: its counted operations at this machine's
/// measured peak, at least one stage's recurrence over the block; with `--bench-baseline` (the
/// unoptimized build's `--bench-out`), the most any bit-exact build could gain from it.
fn run_floor(all: &[Scenario], arg: impl Fn(&str) -> Option<String>) -> std::process::ExitCode {
    let base: BTreeMap<String, f64> = arg("--bench-baseline")
        .map(|path| {
            std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("cannot read {path}: {e}"))
                .lines()
                .filter_map(|l| {
                    let w: Vec<&str> = l.split_whitespace().collect();
                    Some((format!("{} {}", w.first()?, w.get(1)?), w.get(2)?.parse().ok()?))
                })
                .collect()
        })
        .unwrap_or_default();
    let reps = 1000;
    let one = stage_peak::<1>(reps);
    let peak = [stage_peak::<6>(reps), stage_peak::<8>(reps), stage_peak::<10>(reps), stage_peak::<12>(reps)].into_iter().fold(f64::MAX, f64::min);
    let per_ns = 18.0 / peak;
    println!("one stage's recurrence {one:.3} ns per sample; interleaved stages {per_ns:.2} lane-ops per ns");
    println!("{:<16} {:>6} {:>14} {:>10} {:>10} {:>12}", "setup", "block", "lane-ops/smp", "floor us", "floor %", "base/floor");
    let mut seen = std::collections::BTreeSet::new();
    for s in all {
        let key = s.name.split('/').next().unwrap_or(&s.name).to_string();
        if !seen.insert(key.clone()) {
            continue;
        }
        let (ops, os) = chain_ops(s);
        for block in [64.0, 512.0] {
            let floor_ns = if ops > 0.0 { (ops * block / per_ns).max(block * os * one) } else { 0.0 };
            let pct = floor_ns / (block / 48000.0 * 1e9) * 100.0;
            let ceiling = base.get(&format!("{key} {block}")).filter(|_| pct > 0.0).map(|b| format!("{:>11.1}x", b * 100.0 / pct)).unwrap_or_default();
            println!("{:<16} {:>6} {:>14.0} {:>10.3} {:>10.4} {ceiling}", key, block, ops, floor_ns / 1000.0, pct);
        }
    }
    std::process::ExitCode::SUCCESS
}

fn run_bench(all: &[Scenario], only: Option<&str>, arg: impl Fn(&str) -> Option<String>) -> std::process::ExitCode {
    const SKIP: [&str; 6] = ["mode-switch", "os-switch", "monitor", "nan", "host", "solo-toggles"];
    let iters: usize = arg("--iters").and_then(|x| x.parse().ok()).unwrap_or(1000);
    let base: BTreeMap<String, f64> = arg("--bench-baseline")
        .map(|path| {
            std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("cannot read {path}: {e}"))
                .lines()
                .filter_map(|l| {
                    let w: Vec<&str> = l.split_whitespace().collect();
                    Some((format!("{} {}", w.first()?, w.get(1)?), w.get(2)?.parse().ok()?))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut seen = std::collections::BTreeSet::new();
    let mut out = String::new();
    println!("{:<16} {:>6} {:>10} {:>10} {:>9}", "setup", "block", "median %", "p99 %", "speed-up");
    for s in all {
        let key = s.name.split('/').next().unwrap_or(&s.name).to_string();
        if SKIP.contains(&key.as_str()) || only.is_some_and(|o| !s.name.contains(o)) || !seen.insert(key.clone()) {
            continue;
        }
        for block in [64usize, 512] {
            let n = if block == 64 { iters } else { (iters / 4).max(50) };
            let (median, p99) = bench(s, block, n);
            let id = format!("{key} {block}");
            let speed = base.get(&id).map(|b| format!("{:>8.2}x", b / median)).unwrap_or_default();
            println!("{:<16} {:>6} {:>10.4} {:>10.4} {speed}", key, block, median * 100.0, p99 * 100.0);
            out.push_str(&format!("{id} {median:.9} {p99:.9}\n"));
        }
    }
    if let Some(path) = arg("--bench-out") {
        std::fs::write(&path, &out).unwrap_or_else(|e| panic!("cannot write {path}: {e}"));
    }
    std::process::ExitCode::SUCCESS
}

fn main() -> std::process::ExitCode {
    let dir = std::env::temp_dir().join(format!("openeq-golden-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    // SAFETY: set before any other thread exists; keeps the user's default preset out of the runs.
    unsafe { std::env::set_var("OPENEQ_STORAGE", &dir) };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let only = arg("--only");
    let all = scenarios();
    let picked: Vec<&Scenario> = all.iter().filter(|s| only.as_ref().is_none_or(|o| s.name.contains(o.as_str()))).collect();
    if args.iter().any(|a| a == "--bench") {
        return run_bench(&all, only.as_deref(), arg);
    }
    if args.iter().any(|a| a == "--floor") {
        return run_floor(&all, arg);
    }
    if args.iter().any(|a| a == "--list") {
        for s in &picked {
            println!("{} ({} blocks)", s.name, s.blocks.len());
        }
        return std::process::ExitCode::SUCCESS;
    }
    let golden: Option<BTreeMap<String, Vec<Row>>> = arg("--check").map(|path| {
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
        let mut map: BTreeMap<String, Vec<Row>> = BTreeMap::new();
        let mut cur = String::new();
        for line in text.lines() {
            if let Some(name) = line.strip_prefix("S ") {
                cur = name.to_string();
                map.insert(cur.clone(), Vec::new());
            } else if !line.starts_with('#') && !line.is_empty() {
                let w: Vec<u64> = line.split(' ').skip(1).map(|x| u64::from_str_radix(x, 16).expect("hex")).collect();
                map.get_mut(&cur).expect("row before a scenario").push([w[0], w[1], w[2], w[3]]);
            }
        }
        map
    });
    let mut out = String::from("# openeq golden v1: block audio meters graph rings\n");
    let mut failures = 0;
    let started = std::time::Instant::now();
    for s in picked {
        let t0 = std::time::Instant::now();
        let rows = run(s);
        out.push_str(&format!("S {}\n", s.name));
        for (k, r) in rows.iter().enumerate() {
            out.push_str(&format!("{k} {:016x} {:016x} {:016x} {:016x}\n", r[0], r[1], r[2], r[3]));
        }
        let mut verdict = String::from("recorded");
        if let Some(gold) = &golden {
            verdict = match gold.get(&s.name) {
                None if s.name.starts_with(HARMONICS) => "NEW, not in the golden file".into(),
                None => {
                    failures += 1;
                    "MISSING from the golden file".into()
                }
                Some(want) => {
                    let names = ["AUDIO", "meters", "graph", "rings"];
                    let mut bad = Vec::new();
                    for (c, name) in names.iter().enumerate() {
                        if let Some(k) = (0..rows.len().max(want.len())).find(|&k| rows.get(k).map(|r| r[c]) != want.get(k).map(|r| r[c])) {
                            bad.push(format!("{name} differs from block {k}"));
                        }
                    }
                    if bad.is_empty() {
                        "bit-exact".into()
                    } else {
                        failures += 1;
                        bad.join(", ")
                    }
                }
            };
        }
        println!("{:<36} {:>5} blocks {:>8.2}s  {verdict}", s.name, rows.len(), t0.elapsed().as_secs_f64());
    }
    let _ = std::fs::remove_dir_all(&dir);
    if let Some(path) = arg("--out") {
        std::fs::write(&path, &out).unwrap_or_else(|e| panic!("cannot write {path}: {e}"));
    }
    println!("total {:.1}s", started.elapsed().as_secs_f64());
    if golden.is_some() {
        if failures > 0 {
            println!("FAIL: {failures} scenario(s) differ from the reference");
            return std::process::ExitCode::from(1);
        }
        println!("PASS: every scenario is bit-exact");
    }
    std::process::ExitCode::SUCCESS
}
