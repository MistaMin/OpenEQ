//! Band and main output harmonics, heard through the plugin. Expected levels come from the shaper's
//! polynomial: a sine of amplitude a gives c2 a^2 / 2, c3 a^3 / 4, c4 a^4 / 8 and c5 a^5 / 16 at the
//! 2nd to 5th harmonic. Run with --nocapture for the measured tables.

use openeq::OpenEQ;
use openeq::params::{NUM_BANDS, FILTER_TYPES, band as bk, bp, g, hp, hp_out};
use openplugin::prelude::*;
use openplugin::testing::{Options, conformance};
use std::f64::consts::TAU;

openplugin::testing::install_allocator!();

const RATE: f64 = 48000.0;
/// Analysis window: 10 Hz bins at 48 kHz, so every test tone is a multiple of 10 Hz.
const WINDOW: usize = 4800;
const COEFFICIENTS: [f64; 4] = [0.50, 0.50, 0.25, 0.20];

type Sets = Vec<(usize, f32)>;

/// Every band off, then `sets`.
fn plugin_at(rate: f64, sets: &[(usize, f32)]) -> OpenEQ {
    let mut p = OpenEQ::default();
    for i in 0..NUM_BANDS {
        p.set_param_index(bp(i, bk::ACTIVE), 0.0);
    }
    set(&mut p, sets);
    p.prepare(rate as f32, 512, 2);
    p.reset();
    let start = std::time::Instant::now();
    while !p.kernel_designs_settled() && start.elapsed().as_secs() < 20 {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    p
}

fn plugin(sets: &[(usize, f32)]) -> OpenEQ {
    plugin_at(RATE, sets)
}

fn set(p: &mut OpenEQ, sets: &[(usize, f32)]) {
    for &(i, v) in sets {
        assert!(p.set_param_index(i, v));
    }
}

fn band(i: usize, ty: usize, freq: f32, gain: f32, q: f32) -> Sets {
    vec![(bp(i, bk::ACTIVE), 1.0), (bp(i, bk::TYPE), ty as f32), (bp(i, bk::FREQ), freq), (bp(i, bk::GAIN), gain), (bp(i, bk::Q), q)]
}

fn sine(freq: f64, amplitude: f64, n: usize) -> Vec<f32> {
    (0..n).map(|i| (amplitude * (TAU * freq * i as f64 / RATE).sin()) as f32).collect()
}

/// Uncorrelated wideband channels, peak `amplitude`.
fn noise(amplitude: f32, n: usize) -> [Vec<f32>; 2] {
    let mut s = 0x2545_f491_4f6c_dd1du64;
    [(); 2].map(|_| {
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                amplitude * ((s >> 40) as f32 / (1u64 << 23) as f32 - 1.0)
            })
            .collect()
    })
}

fn render_blocks(p: &mut OpenEQ, input: &[Vec<f32>], blocks: &[usize]) -> Vec<Vec<f32>> {
    let mut out = input.to_vec();
    let (mut at, mut k) = (0, 0);
    while at < out[0].len() {
        let n = blocks[k % blocks.len()].min(out[0].len() - at);
        let mut io: Vec<&mut [f32]> = out.iter_mut().map(|c| &mut c[at..at + n]).collect();
        p.process(&mut io, n);
        (at, k) = (at + n, k + 1);
    }
    out
}

fn render(p: &mut OpenEQ, input: &[Vec<f32>]) -> Vec<Vec<f32>> {
    render_blocks(p, input, &[512])
}

/// The amplitude at `freq` in the last WINDOW samples.
fn level(x: &[f32], freq: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &v) in x[x.len() - WINDOW..].iter().enumerate() {
        let (s, c) = (TAU * freq * i as f64 / RATE).sin_cos();
        re += v as f64 * c;
        im += v as f64 * s;
    }
    2.0 * re.hypot(im) / WINDOW as f64
}

fn db(x: f64) -> f64 {
    20.0 * x.max(1.0e-12).log10()
}

/// The left output for a sine on both channels, after `seconds`.
fn hear(sets: &[(usize, f32)], freq: f64, amplitude: f64, seconds: f64) -> Vec<f32> {
    let x = sine(freq, amplitude, (seconds * RATE) as usize);
    render(&mut plugin(sets), &[x.clone(), x]).swap_remove(0)
}

fn near(got: f64, want: f64, relative: f64, what: &str) {
    assert!((got - want).abs() <= relative * want, "{what}: {got} instead of {want}");
}

#[test]
fn h2_back_at_zero_the_output_and_the_latency_are_those_of_a_plugin_that_never_had_harmonics() {
    let eq: Vec<_> = [band(0, 0, 900.0, 6.0, 1.0), band(1, 2, 6000.0, -4.0, 0.7)].concat();
    let input = noise(0.3, 48000);
    let (mut never, mut had) = (plugin(&eq), plugin(&eq));
    set(&mut had, &[(hp(0, 0), 80.0), (hp_out(2), 60.0)]);
    let (a, b) = (render(&mut never, &input), render(&mut had, &input));
    assert!(a != b && had.latency() > 0);
    set(&mut had, &[(hp(0, 0), 0.0), (hp_out(2), 0.0)]);
    render(&mut never, &input);
    render(&mut had, &input);
    assert_eq!((never.latency(), had.latency()), (0, 0));
    assert!(render(&mut never, &input) == render(&mut had, &input), "harmonics left something behind");
}

#[test]
fn h4_each_amount_raises_its_own_harmonic_by_the_polynomials_level() {
    let a = 0.5;
    println!("harmonic levels, dBFS, 1 kHz sine at -6 dBFS, band at 1 kHz\namount  2nd     3rd     4th     5th");
    for percent in [0.0f32, 1.0, 10.0, 25.0, 50.0, 75.0, 100.0] {
        let mut row = format!("{percent:>4} % ");
        for (k, c) in COEFFICIENTS.into_iter().enumerate() {
            let mut sets = band(0, 0, 1000.0, 0.0, 1.0);
            sets.push((hp(0, k), percent));
            let out = hear(&sets, 1000.0, a, 0.5);
            let order = k as i32 + 2;
            let got = level(&out, 1000.0 * order as f64);
            row += &format!("{:>8.1}", db(got));
            let want = percent as f64 / 100.0 * c * a.powi(order) / 2f64.powi(order - 1);
            // The rail limiter alone adds a little 3rd and 5th.
            assert!((got - want).abs() < 0.03 * want + 1.2e-4, "{percent} % of harmonic {order}: {got}, polynomial {want}");
            if percent == 100.0 {
                let above = level(&out, 1000.0 * (order + 1) as f64).max(level(&out, 1000.0 * (order + 2) as f64));
                assert!(above < 0.5 * got, "harmonic {order} is not the highest one it makes");
            }
        }
        println!("{row}");
    }
}

/// What a band pass at 1 kHz leaves of a tone at `f`.
fn band_pass(q: f64, f: f64) -> f64 {
    1.0 / (1.0 + (q * (f / 1000.0 - 1000.0 / f)).powi(2)).sqrt()
}

#[test]
fn h5_every_type_takes_its_harmonics_from_its_own_range() {
    const BELOW: [&str; 13] = ["Low Shelf", "Low Pass", "Brickwall LP", "E LP", "E LS", "BritN LS", "250 LS", "VT LP", "VT LS", "Tone Low", "Blue Low", "G LS", "G LP"];
    const ABOVE: [&str; 14] = ["High Shelf", "High Pass", "Brickwall HP", "E HP", "E HS", "BritN HP", "BritN HS", "250 HS", "VT HP", "VT Atten", "Tone High", "Blue High", "G HS", "G HP"];
    const WHOLE: [&str; 2] = ["Tilt Shelf", "Flat Tilt"];
    assert!(BELOW.iter().chain(&ABOVE).chain(&WHOLE).all(|n| FILTER_TYPES.contains(n)));
    let a = 0.5;
    println!("2nd harmonic of a tone, dB below that of an unfiltered one, band at 1 kHz\ntype                 100 Hz    1 kHz    8 kHz");
    for (ty, name) in FILTER_TYPES.iter().enumerate() {
        let mut sets = band(0, ty, 1000.0, 0.0, 1.0);
        sets.push((hp(0, 0), 100.0));
        // The harmonics come after the EQ, and a notch leaves nothing at its centre: listen beside it.
        let centre = if *name == "Notch" { 1200.0 } else { 1000.0 };
        let [low, mid, high] = [(100.0, false), (centre, true), (8000.0, false)].map(|(f, equalised)| {
            let out = hear(&sets, f, a, 0.4);
            let a = if equalised { level(&out, f) } else { a };
            level(&out, 2.0 * f) / (COEFFICIENTS[0] * a * a / 2.0)
        });
        println!("{name:<18}{:>9.1}{:>9.1}{:>9.1}", db(low), db(mid), db(high));
        let ok = if BELOW.contains(name) {
            low > 0.8 && high < 0.01
        } else if ABOVE.contains(name) {
            high > 0.8 && low < 0.01
        } else if WHOLE.contains(name) {
            low > 0.9 && mid > 0.9 && high > 0.9
        } else {
            // These two design far wider bells than the rest: held to a band pass of that Q, squared as the 2nd is.
            let [below, above] = match *name {
                "E Low Bell" => [100.0, 8000.0].map(|f| band_pass(0.3, f).powi(2) + 0.01),
                "E High Bell" => [100.0, 8000.0].map(|f| band_pass(0.2, f).powi(2) + 0.01),
                _ => [0.12; 2],
            };
            mid > 0.8 && low < below && high < above
        };
        assert!(ok, "{name}: {low} {mid} {high}");
    }
}

/// Some types design a band of another Q than the knob's: the range is as wide as that band.
#[test]
fn h5_the_range_is_as_wide_as_the_band() {
    let a = 0.5;
    let widths = [
        ("Bell", 0.5, 0.5),
        ("Bell", 2.0, 2.0),
        ("Bell", 8.0, 8.0),
        ("Sword", 1.0, 2.0),
        ("E LMF", 2.0, 1.8),
        ("E HMF", 2.0, 2.2),
        ("250 Bell", 2.0, 1.6),
        ("VT LMF", 2.0, 1.6),
        ("VT HMF", 2.0, 2.4),
        // Fixed curves: the knob does not reach them.
        ("G LMF", 2.0, 0.35),
        ("E Low Bell", 2.0, 0.3),
        ("E High Bell", 2.0, 0.2),
    ];
    println!("type            Q knob  Q of the band   tone  share the range passes  a band pass of that Q");
    for (name, knob, q) in widths {
        let ty = FILTER_TYPES.iter().position(|n| *n == name).unwrap();
        let mut sets = band(0, ty, 1000.0, 0.0, knob);
        sets.push((hp(0, 0), 100.0));
        for f in [250.0, 1500.0] {
            let out = hear(&sets, f, a, 0.3);
            let a = level(&out, f);
            let got = (level(&out, 2.0 * f) / (COEFFICIENTS[0] * a * a / 2.0)).sqrt();
            let want = band_pass(q, f);
            println!("{name:<16}{knob:>5} {q:>14} {f:>6} {got:>23.3} {want:>22.3}");
            assert!((got - want).abs() < 0.005, "{name} at Q {knob}, {f} Hz: {got} instead of {want}");
        }
    }
}

#[test]
fn h6_all_32_bands_work_alone_and_add_up_together() {
    let input = noise(0.4, 9600);
    let bands: Vec<Sets> = (0..NUM_BANDS)
        .map(|i| {
            let mut b = band(i, [0, 1, 2, 7, 9][i % 5], 40.0 * 1.2f32.powi(i as i32), 0.0, 2.0);
            b.extend([(hp(i, 0), 60.0), (hp(i, 1 + i % 3), 60.0)]);
            b
        })
        .collect();
    let latency = plugin(&bands[0]).latency();
    let added = |sets: &[(usize, f32)]| -> Vec<f64> {
        let out = render(&mut plugin(sets), &input);
        (latency..9600).map(|i| out[0][i] as f64 - input[0][i - latency] as f64).collect()
    };
    let mut sum = vec![0.0; 9600 - latency];
    for (i, b) in bands.iter().enumerate() {
        let one = added(b);
        assert!(one.iter().any(|d| d.abs() > 1.0e-6), "band {} adds nothing", i + 1);
        sum.iter_mut().zip(one).for_each(|(s, d)| *s += d);
    }
    let all = added(&bands.concat());
    let off = all.iter().zip(&sum).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
    assert!(off < 2.0e-5, "32 bands together are {off} away from their sum");
}

/// The original curve lowers a quiet signal (its -x) and a hot one (its limiter); once per band,
/// that would cancel the signal under two bands.
#[test]
fn h6_overlapping_bands_leave_the_signal_itself_alone() {
    const LEVELS: [f64; 8] = [-34.0, -12.0, -6.0, -3.0, 0.0, 3.0, 6.0, 12.0];
    println!("change of a 1 kHz tone under n bells at 1 kHz, 0 dB gain, dB, at {LEVELS:?} dBFS; highest peak over the input's");
    for k in 0..4 {
        for percent in [1.0, 100.0] {
            for n in [1, 2, 4, 32] {
                let sets: Sets = (0..n).flat_map(|i| [band(i, 0, 1000.0, 0.0, 1.0), vec![(hp(i, k), percent)]].concat()).collect();
                let mut rise = 0.0f64;
                let change = LEVELS.map(|dbfs| {
                    let a = 10f64.powf(dbfs / 20.0);
                    let out = hear(&sets, 1000.0, a, 0.3);
                    assert!(out.iter().all(|x| x.is_finite()));
                    rise = rise.max(out.iter().fold(0.0, |p: f64, &x| p.max(x.abs() as f64)) - a);
                    db(level(&out, 1000.0) / a)
                });
                println!("{} at {percent:>3} % n={n:<2} {} {rise:>7.2}", k + 2, change.map(|c| format!("{c:>7.2}")).join(" "));
                assert!(change[0].abs() < 0.1, "a quiet tone changes by {} dB", change[0]);
                assert!(percent > 1.0 || n > 4 || change.iter().all(|c| c.abs() < 0.1), "a hot tone changes: {change:?}");
                assert!(rise < 0.5 * n as f64, "{n} bands add a peak of {rise}");
            }
        }
    }
}

#[test]
fn h6_an_amount_going_from_0_to_1_percent_makes_no_jump_on_a_hot_signal() {
    let input = sine(1000.0, 2.0, 24000);
    for k in 0..4 {
        // A far band with 1 % holds the latency, so nothing fades.
        let mut p = plugin(&[band(0, 0, 1000.0, 0.0, 1.0), band(1, 0, 1000.0, 0.0, 1.0), band(2, 0, 16000.0, 0.0, 40.0), vec![(hp(2, 0), 1.0)]].concat());
        let late = p.latency();
        render(&mut p, &[input.clone(), input.clone()]);
        set(&mut p, &[(hp(0, k), 1.0), (hp(1, k), 1.0)]);
        let out = render(&mut p, &[input.clone(), input.clone()]);
        let off = (late..24000).map(|i| (out[0][i] - input[i - late]).abs()).fold(0.0, f32::max);
        assert!(off < 0.02, "harmonic {} at 1 % moves the signal by {off}", k + 2);
    }
}

/// The square of a tone has a mean of c2 a^2 / 2.
#[test]
fn h6_band_harmonics_add_no_dc() {
    let mut sets = band(0, 0, 1000.0, 0.0, 1.0);
    sets.push((hp(0, 0), 100.0));
    let out = hear(&sets, 1000.0, 0.5, 1.0);
    let mean = out[out.len() - WINDOW..].iter().map(|&v| v as f64).sum::<f64>() / WINDOW as f64;
    println!("mean of the output with a band's 2nd at 100 %: {mean:.2e} (unblocked {:.4})", COEFFICIENTS[0] * 0.25 / 2.0);
    assert!(mean.abs() < 1.0e-4, "DC of {mean}");
}

/// The 2nd harmonic of a band at 1 kHz follows the level the EQ gives the tone, in every mode.
#[test]
fn h7_harmonics_follow_the_equalised_signal_in_every_mode_with_split_and_dynamics() {
    let mut boost = band(0, 0, 1000.0, 6.0, 1.0);
    boost.push((hp(0, 0), 100.0));
    let mut cases: Vec<(String, Sets)> = (0..5).map(|m| (format!("mode {m}"), vec![(g::PROCESSING_MODE, m as f32)])).collect();
    cases.push(("split".into(), vec![(bp(0, bk::SPLIT_ON), 1.0), (bp(0, bk::SPLIT_TAIL), 3.0)]));
    let dynamics = [(bk::DYN_ON, 1.0), (bk::DYN_ABOVE_ON, 1.0), (bk::DYN_THRESH, -50.0), (bk::DYN_ABOVE_RANGE, -12.0)];
    cases.push(("dynamics".into(), dynamics.iter().map(|&(k, v)| (bp(0, k), v)).collect()));
    let mut heard = Vec::new();
    for (name, extra) in cases {
        let out = hear(&[boost.clone(), extra].concat(), 1000.0, 0.1, 1.5);
        let a = level(&out, 1000.0);
        near(level(&out, 2000.0), COEFFICIENTS[0] * a * a / 2.0, 0.04, &name);
        heard.push(a);
    }
    assert!((0..5).all(|m| (heard[m] - 0.2).abs() < 0.01), "the modes do not boost: {heard:?}");
    assert!(heard[5] > 0.22 && heard[6] < 0.16, "the split or the dynamics did not act: {heard:?}");
}

/// The linear-phase modes leave dynamic and all-pass bands out of the EQ, not out of the harmonics.
#[test]
fn h7_a_band_left_out_of_the_linear_phase_modes_still_adds_its_harmonics() {
    let ty = |name: &str| FILTER_TYPES.iter().position(|n| *n == name).unwrap();
    let dynamics = vec![(bp(0, bk::DYN_ON), 1.0), (bp(0, bk::DYN_ABOVE_ON), 1.0), (bp(0, bk::DYN_THRESH), 0.0)];
    let a = 0.1;
    println!("band left out        mode  tone dB  2nd harmonic dB, 1 kHz at -20 dBFS");
    for (name, kind, extra) in [("dynamic bell +12 dB", ty("Bell"), dynamics), ("Allpass L", ty("Allpass L"), vec![]), ("Allpass H", ty("Allpass H"), vec![])] {
        for mode in 1..5 {
            let mut sets = [band(0, kind, 1000.0, 12.0, 1.0), extra.clone()].concat();
            sets.extend([(hp(0, 0), 100.0), (g::PROCESSING_MODE, mode as f32)]);
            let out = hear(&sets, 1000.0, a, 0.5);
            let (tone, second) = (level(&out, 1000.0), level(&out, 2000.0));
            println!("{name:<20}{mode:>5}{:>9.2}{:>9.2}", db(tone), db(second));
            near(second, COEFFICIENTS[0] * tone * tone / 2.0, 0.04, name);
            assert!((db(tone) - db(a)).abs() < 0.05, "{name}, mode {mode}: the EQ is not left out");
        }
    }
}

#[test]
fn h8_stereo_mode_pan_solo_and_active_apply_to_the_harmonics() {
    let a = 0.5;
    let full = COEFFICIENTS[0] * a * a / 2.0;
    let second = |extra: &[(usize, f32)], left: f64, right: f64| {
        let mut sets = band(0, 0, 1000.0, 0.0, 1.0);
        sets.push((hp(0, 0), 100.0));
        sets.extend(band(1, 0, 5000.0, 0.0, 1.0));
        sets.extend(extra);
        let out = render(&mut plugin(&sets), &[sine(1000.0, left, 24000), sine(1000.0, right, 24000)]);
        [level(&out[0], 2000.0) / full, level(&out[1], 2000.0) / full]
    };
    let check = |what: &str, got: [f64; 2], want: [f64; 2]| {
        assert!((0..2).all(|c| (got[c] - want[c]).abs() < 0.04), "{what}: {got:?} instead of {want:?}");
    };
    let mode = |m: f32| [(bp(0, bk::STEREO), m)];
    check("stereo", second(&[], a, a), [1.0, 1.0]);
    check("left", second(&mode(3.0), a, a), [1.0, 0.0]);
    check("right", second(&mode(4.0), a, a), [0.0, 1.0]);
    check("mid of mid", second(&mode(1.0), a, a), [1.0, 1.0]);
    check("mid of side", second(&mode(1.0), a, -a), [0.0, 0.0]);
    check("side of mid", second(&mode(2.0), a, a), [0.0, 0.0]);
    check("side of side", second(&mode(2.0), a, -a), [1.0, 1.0]);
    check("mid side of one channel", second(&mode(5.0), a, 0.0), [0.5, 0.0]); // half the level in M and S
    check("pan left", second(&[(bp(0, bk::PAN), -100.0)], a, a), [1.0, 0.0]);
    check("pan half right", second(&[(bp(0, bk::PAN), 50.0)], a, a), [0.5, 1.0]);
    check("another band solo", second(&[(bp(1, bk::SOLO), 1.0)], a, a), [0.0, 0.0]);
    check("band off", second(&[(bp(0, bk::ACTIVE), 0.0)], a, a), [0.0, 0.0]);
    // Mono: the band acts on the one channel, whatever its placement and pan.
    let mut sets = band(0, 0, 1000.0, 0.0, 1.0);
    sets.extend([(hp(0, 0), 100.0), (bp(0, bk::STEREO), 2.0), (bp(0, bk::PAN), 100.0)]);
    let out = render(&mut plugin(&sets), &[sine(1000.0, a, 24000)]);
    near(level(&out[0], 2000.0), full, 0.04, "mono");
}

#[test]
fn h8_a_solo_keeps_the_latency() {
    let mut sets = [band(0, 0, 1000.0, 0.0, 1.0), band(1, 0, 5000.0, 0.0, 1.0)].concat();
    sets.push((hp(0, 0), 100.0));
    let mut p = plugin(&sets);
    let before = p.latency();
    set(&mut p, &[(bp(1, bk::SOLO), 1.0)]);
    render(&mut p, &noise(0.1, 4800));
    assert!(before > 0 && p.latency() == before);
}

/// The output gain is before the main harmonics, so it drives them.
#[test]
fn h9_main_output_harmonics_shape_the_signal_after_the_output_gain() {
    for (k, c) in COEFFICIENTS.into_iter().enumerate() {
        let order = k as i32 + 2;
        let out = hear(&[(hp_out(k), 100.0), (g::OUTPUT_GAIN, 6.0)], 500.0, 0.25, 0.4);
        let a = 0.25 * 10f64.powf(0.3);
        let want = c * a.powi(order) / 2f64.powi(order - 1);
        assert!((level(&out, 500.0 * order as f64) - want).abs() < 0.03 * want + 1.2e-4, "harmonic {order}");
    }
}

/// One instance with both equals Drive alone followed by the harmonics alone, not the other order.
#[test]
fn h9_main_output_harmonics_come_after_drive() {
    let x = sine(500.0, 0.5, 24000);
    let input = [x.clone(), x];
    let (drive, harmonics) = ([(g::DRIVE, 0.4)], [(hp_out(0), 60.0), (hp_out(1), 40.0)]);
    let both = render(&mut plugin(&[&drive[..], &harmonics].concat()), &input);
    let driven = render(&mut plugin(&drive), &input);
    let in_order = render(&mut plugin(&harmonics), &driven);
    let shaped = render(&mut plugin(&harmonics), &input);
    let swapped = render(&mut plugin(&drive), &shaped);
    let off = |other: &[Vec<f32>]| both[0][12000..].iter().zip(&other[0][12000..]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
    println!("one instance is {:.1e} from Drive then harmonics, {:.1e} from harmonics then Drive", off(&in_order), off(&swapped));
    assert!(off(&in_order) < 1.0e-5 && off(&swapped) > 1.0e-3);
}

#[test]
fn h9_each_channel_gets_the_main_harmonics_of_its_own_signal() {
    let out = render(&mut plugin(&[(hp_out(0), 100.0)]), &[sine(1000.0, 0.5, 24000), sine(700.0, 0.25, 24000)]);
    near(level(&out[0], 2000.0), COEFFICIENTS[0] * 0.25 / 2.0, 0.03, "left");
    near(level(&out[1], 1400.0), COEFFICIENTS[0] * 0.0625 / 2.0, 0.03, "right");
    assert!(level(&out[0], 1400.0) < 1.0e-4 && level(&out[1], 2000.0) < 1.0e-4, "one channel is heard in the other");
}

/// Every frequency the output holds between 20 Hz and 20 kHz that is no harmonic of the input.
#[test]
fn h10_aliasing_of_a_high_sine_stays_low_through_the_whole_plugin() {
    println!("tone     strongest alias below 20 kHz, dB under the tone (all amounts 100 %, -1 dBFS)");
    for freq in [5010.0, 7010.0, 9010.0, 11010.0, 13010.0, 15010.0, 17010.0, 19010.0] {
        let sets: Vec<_> = (0..4).map(|k| (hp_out(k), 100.0)).collect();
        let out = hear(&sets, freq, 0.89, 1.0); // the DC blocker's settling reads as -63 dB after 0.3 s
        let bins = (2..2000).map(|b| b as f64 * 10.0).filter(|f| (f / freq).fract() != 0.0);
        let worst = db(bins.map(|f| level(&out, f)).fold(0.0, f64::max) / level(&out, freq));
        println!("{freq:>6} Hz {worst:>8.1}");
        // What the shaper alone gives at 2x (its unit test measures it): the filters add nothing.
        assert!(worst < -75.0, "{freq} Hz: alias at {worst} dB");
    }
}

/// The 3rd harmonic's curve halves a quiet signal (x + c3 (x^3 - x)): the added part cancels half of
/// the delayed signal at every frequency only if the two are in line.
#[test]
fn h10_the_added_part_lines_up_with_the_delayed_signal() {
    for f in [100.0, 1000.0, 8000.0, 15000.0, 18000.0, 20000.0] {
        let got = level(&hear(&[(hp_out(1), 100.0)], f, 0.02, 0.3), f);
        assert!((db(got) - db(0.01)).abs() < 0.05, "{f} Hz: {} dB instead of {}", db(got), db(0.01));
    }
}

#[test]
fn h11_the_reported_latency_is_the_measured_one_on_and_off() {
    let mut flat = band(0, 0, 1000.0, 0.0, 1.0);
    flat.extend(band(1, 0, 3000.0, 0.0, 1.0));
    let on_band = (hp(0, 0), 5.0);
    let on_out = (hp_out(0), 5.0);
    let linear = (g::PROCESSING_MODE, 1.0);
    let cases: [(&str, Sets); 8] = [
        ("off", vec![]),
        ("one band", vec![on_band]),
        ("two bands", vec![on_band, (hp(1, 3), 5.0)]),
        ("main output", vec![on_out]),
        ("bands and main output", vec![on_band, on_out]),
        ("all, linear phase", vec![on_band, on_out, linear]),
        ("one band, 2x oversampling", vec![on_band, (g::OVERSAMPLE2X, 1.0)]),
        ("all, 2x oversampling", vec![on_band, on_out, (g::OVERSAMPLE2X, 1.0)]),
    ];
    println!("rate   case                       reported  measured");
    for rate in [44100.0, 48000.0, 96000.0] {
        for (name, extra) in &cases {
            let mut p = plugin_at(rate, &[flat.clone(), extra.clone()].concat());
            let prepared = p.latency();
            let mut click = vec![vec![0.0f32; 24000]; 2];
            click.iter_mut().for_each(|c| c[0] = 0.5);
            let out = render(&mut p, &click);
            let at = (0..24000).max_by(|&a, &b| out[0][a].abs().total_cmp(&out[0][b].abs())).unwrap();
            println!("{rate:>6} {name:<26} {:>6} {at:>9}", p.latency());
            assert_eq!(prepared, p.latency(), "{name} at {rate}: the latency before the first block");
            // The minimum-phase filters of the global oversampling have no whole-sample delay.
            let slack = usize::from(name.contains("oversampling"));
            assert!(at.abs_diff(p.latency()) <= slack, "{name} at {rate}: reported {}, measured {at}", p.latency());
            if name == &"off" {
                assert_eq!(p.latency(), 0);
            }
        }
    }
    // Switched while playing: reported in the same block, both ways.
    let mut p = plugin(&flat);
    for (amount, on) in [(50.0, true), (0.0, false), (50.0, true)] {
        set(&mut p, &[(hp(0, 0), amount)]);
        render(&mut p, &noise(0.1, 512));
        assert_eq!(p.latency() > 0, on);
    }
}

/// The host may stop calling after the tail: nothing audible may be left by then.
#[test]
fn h11_the_tail_covers_the_ringing_of_a_narrow_band_and_both_stages() {
    let mut sets = band(0, 0, 20.0, 0.0, 40.0);
    sets.extend([(hp(0, 0), 100.0), (hp_out(0), 100.0)]);
    let mut p = plugin(&sets);
    let Tail::Finite(tail) = p.tail() else { panic!("{:?}", p.tail()) };
    let tail = tail as usize;
    assert!(tail < 12 * 48000, "{tail}");
    let burst = 48000;
    let end = burst + p.latency() + tail;
    let mut x = sine(20.0, 0.8, burst);
    x.resize(end + 4800, 0.0);
    let out = render(&mut p, &[x.clone(), x]);
    let left = out[0][end..].iter().fold(0.0f32, |m, v| m.max(v.abs()));
    assert!(left < 1.0e-5, "{left} left after {tail} samples");
}

/// A click is a jump in the curvature of the waveform beyond what the tone has before and after.
#[test]
fn h12_automation_and_switching_do_not_click() {
    let keep = [band(1, 0, 12000.0, 0.0, 40.0), vec![(hp(1, 0), 1.0)]].concat(); // holds the latency
    let mut eq = band(0, 0, 400.0, 0.0, 1.0);
    eq.extend(band(2, 0, 9000.0, 0.0, 1.0));
    let all = |i: usize, v: f32| (0..4).map(|k| (hp(i, k), v)).collect::<Vec<_>>();
    let out_all = |v: f32| (0..4).map(|k| (hp_out(k), v)).collect::<Vec<_>>();
    let with_keep = [eq.clone(), keep].concat();
    let shaped = [with_keep.clone(), all(0, 100.0)].concat();
    let cases: [(&str, Sets, Sets); 8] = [
        ("amounts up beside another band", with_keep.clone(), all(0, 100.0)),
        ("amounts of a sounding band", [shaped.clone(), all(0, 20.0)].concat(), all(0, 100.0)),
        ("band off", shaped.clone(), vec![(bp(0, bk::ACTIVE), 0.0)]),
        ("frequency", shaped.clone(), vec![(bp(0, bk::FREQ), 6000.0)]),
        ("type", shaped.clone(), vec![(bp(0, bk::TYPE), 1.0)]),
        ("solo of another band", shaped, vec![(bp(2, bk::SOLO), 1.0)]),
        ("first band on", eq.clone(), all(0, 100.0)),
        ("main output on", eq, out_all(100.0)),
    ];
    let input = sine(400.0, 0.7, 24000);
    let bend = |x: &[f32]| x.windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).abs()).fold(0.0, f32::max);
    println!("change                           ratio on  ratio off");
    let mut clicks = Vec::new();
    for (name, before, change) in cases {
        let back: Vec<_> = change.iter().map(|&(i, _)| (i, before.iter().rev().find(|s| s.0 == i).map_or(0.0, |s| s.1))).collect();
        let mut p = plugin(&before);
        let mut run = |sets: &[(usize, f32)]| {
            set(&mut p, sets);
            render_blocks(&mut p, &[input.clone(), input.clone()], &[480]).swap_remove(0)
        };
        let steady = run(&[]);
        let there = run(&change);
        let again = run(&back);
        let calm = bend(&steady[12000..]).max(bend(&there[12000..]));
        // From the last samples of one run into the next, so a jump at the switch itself counts.
        let ratio = |a: &[f32], b: &[f32]| bend(&[&a[23990..], &b[..12000]].concat()) / calm;
        let (on, off) = (ratio(&steady, &there), ratio(&there, &again));
        println!("{name:<32} {on:>8.2} {off:>10.2}");
        if on >= 1.25 || off >= 1.25 {
            clicks.push(name);
        }
    }
    assert!(clicks.is_empty(), "{clicks:?}");
}

/// The added part alone, so the tone does not hide a click in it: one step, and a step every block
/// as a host automates. The levels show that the range did move.
#[test]
fn h12_moving_the_frequency_or_q_of_a_sounding_band_moves_its_range_without_a_click() {
    const BLOCK: usize = 480;
    let input = sine(1000.0, 0.5, 24000);
    let all: Sets = (0..4).map(|k| (hp(0, k), 100.0)).collect();
    let bend = |x: &[f64]| x.windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).abs()).fold(0.0, f64::max);
    println!("change                      2nd before    after, dB  ratio there   back");
    let mut clicks = Vec::new();
    // The added part is loudest at one end of each move.
    for (name, freq, q, index, from, to) in [("frequency", 1000.0, 4.0, bp(0, bk::FREQ), 1000.0f32, 3000.0f32), ("Q", 1500.0, 0.5, bp(0, bk::Q), 0.5, 8.0)] {
        for steps in [1usize, 25] {
            let mut p = plugin(&[band(0, 0, freq, 0.0, q), all.clone()].concat());
            let late = p.latency();
            let mut last = vec![0.0f32; late];
            let mut run = |from: f32, to: f32| -> Vec<f64> {
                let mut out = Vec::new();
                for (k, x) in input.chunks(BLOCK).enumerate() {
                    let t = ((k + 1) as f32 / steps as f32).min(1.0);
                    set(&mut p, &[(index, from * (to / from).powf(t))]);
                    out.extend(render(&mut p, &[x.to_vec(), x.to_vec()]).swap_remove(0));
                }
                let delayed = [&last[..], &input[..input.len() - late]].concat();
                last = input[input.len() - late..].to_vec();
                out.iter().zip(delayed).map(|(y, x)| *y as f64 - x as f64).collect()
            };
            let (steady, there, back) = (run(from, from), run(from, to), run(to, from));
            let calm = bend(&steady[12000..]).max(bend(&there[18000..]));
            let ratio = |a: &[f64], b: &[f64]| bend(&[&a[23990..], b].concat()) / calm;
            let (on, off) = (ratio(&steady, &there), ratio(&there, &back));
            let second = |x: &[f64]| level(&x.iter().map(|&v| v as f32).collect::<Vec<_>>(), 2000.0);
            let (before, after) = (db(second(&steady)), db(second(&there)));
            println!("{:<28}{before:>10.1}{after:>13.1}{on:>13.2}{off:>7.2}", format!("{name}, {steps} steps"));
            assert!(before - after > 12.0, "{name}: the range did not move");
            if on >= 1.25 || off >= 1.25 {
                clicks.push(format!("{name}, {steps} steps"));
            }
        }
    }
    assert!(clicks.is_empty(), "{clicks:?}");
}

/// Panned hard to one side the other has no harmonics, and Side has none in a mono signal: a fade of
/// the old mode with the new one's gains would sound there.
#[test]
fn h12_a_new_stereo_mode_brings_nothing_to_a_silent_channel() {
    let input = sine(1000.0, 0.5, 24000);
    for (pan, silent) in [(100.0, 0), (-100.0, 1)] {
        let mut p = plugin(&[band(0, 0, 1000.0, 0.0, 1.0), vec![(hp(0, 0), 100.0), (bp(0, bk::PAN), pan)]].concat());
        let late = p.latency();
        render(&mut p, &[input.clone(), input.clone()]);
        set(&mut p, &[(bp(0, bk::STEREO), 2.0)]);
        let out = render(&mut p, &[input.clone(), input.clone()]);
        // The input is a whole number of periods, so it follows itself.
        let added = (0..24000).map(|i| (out[silent][i] - input[(i + 24000 - late) % 24000]).abs()).fold(0.0, f32::max);
        assert!(added < 1.0e-4, "pan {pan}: {added} on the silent channel");
    }
}

#[test]
fn h12_harmonics_follow_the_band_to_its_new_frequency() {
    let mut sets = band(0, 0, 1000.0, 0.0, 8.0);
    sets.push((hp(0, 0), 100.0));
    let mut p = plugin(&sets);
    let x = sine(4000.0, 0.5, 48000);
    let full = COEFFICIENTS[0] * 0.25 / 2.0;
    let mut second = |freq: f32| {
        set(&mut p, &[(bp(0, bk::FREQ), freq)]);
        level(&render(&mut p, &[x.clone(), x.clone()])[0], 8000.0)
    };
    assert!(second(1000.0) < 0.01 * full);
    near(second(4000.0), full, 0.05, "the 2nd of a 4 kHz tone after the band moved there");
}

fn busy() -> Sets {
    let mut sets = [band(0, 0, 900.0, 4.0, 2.0), band(1, 3, 60.0, 0.0, 0.7), band(2, 2, 7000.0, 3.0, 0.7)].concat();
    sets.extend([(hp(0, 0), 80.0), (hp(1, 1), 50.0), (hp(2, 3), 100.0), (bp(2, bk::STEREO), 5.0), (hp_out(0), 30.0), (hp_out(2), 70.0)]);
    sets
}

#[test]
fn h13_harmonics_recover_from_nan_and_reset_forgets_everything() {
    let input = noise(0.4, 24000);
    let mut p = plugin(&busy());
    let first = render_blocks(&mut p, &input, &[64, 1, 333, 512, 7]);
    p.reset();
    assert!(render_blocks(&mut p, &input, &[64, 1, 333, 512, 7]) == first, "a reset kept something");
    p.reset();
    let whole = render_blocks(&mut p, &input, &[512]);
    let off = whole.iter().flatten().zip(first.iter().flatten()).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(off < 1.0e-6, "other block lengths, {off} off");
    let mut bad = noise(0.4, 2048).to_vec();
    for (i, v) in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX, f32::MIN].into_iter().enumerate() {
        bad[0][100 + 300 * i] = v;
        bad[1][90 + 300 * i] = v;
    }
    assert!(render(&mut p, &bad).iter().flatten().all(|s| s.is_finite()));
    let after = render(&mut p, &noise(0.4, 72000));
    let mut clean = plugin(&busy());
    let want = render(&mut clean, &noise(0.4, 72000));
    let off = (60000..72000).map(|i| (after[0][i] - want[0][i]).abs()).fold(0.0, f32::max);
    assert!(off < 1.0e-3, "one second after the burst the output is still {off} off");
}

#[test]
fn h13_switched_off_and_on_no_old_audio_comes_back() {
    let loud = noise(0.5, 48000);
    let silence = vec![vec![0.0f32; 24000]; 2];
    for (name, index) in [("band", hp(0, 0)), ("main", hp_out(0))] {
        let mut p = plugin(&[band(0, 0, 1000.0, 0.0, 1.0), vec![(index, 60.0)]].concat());
        render(&mut p, &loud);
        set(&mut p, &[(index, 0.0)]);
        // Ends inside the latency fade, so the delay line holds the loud signal when it is switched off.
        render(&mut p, &loud.clone().map(|c| c[..2048].to_vec()));
        render(&mut p, &silence);
        set(&mut p, &[(index, 60.0)]);
        let peak = render(&mut p, &silence).iter().flatten().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak < 1.0e-4, "{name}: a peak of {peak} came back");
    }
}

/// No allocation, denormal, wrong tail, latency or reset with harmonics on.
#[test]
fn h13_the_conformance_kit_passes_with_harmonics_on() {
    let mut options = Options::quick();
    options.latency_depends_on_params = true;
    let with_harmonics = || {
        let mut p = OpenEQ::default();
        set(&mut p, &busy());
        p
    };
    conformance(with_harmonics, options).assert_pass();
}

#[test]
fn h14_old_sessions_load_without_harmonics_and_new_ones_keep_them() {
    let mut p = plugin(&[(hp(3, 2), 40.0), (hp(31, 0), 7.0), (hp_out(3), 100.0)]);
    let saved = p.save_state().expect("a state");
    let mut fresh = OpenEQ::default();
    assert!(fresh.load_state(&saved));
    for (id, want) in [("b3_harmonic4", 40.0), ("b31_harmonic2", 7.0), ("harmonic5", 100.0), ("harmonic2", 0.0)] {
        assert_eq!(fresh.param(id), Some(want), "{id}");
    }
    assert!(p.load_state(br#"<PARAMETERS schema="3"><PARAM id="b0_gain" value="3"/></PARAMETERS>"#));
    assert_eq!(p.param("b0_gain"), Some(3.0));
    for id in ["b3_harmonic4", "b31_harmonic2", "harmonic5"] {
        assert_eq!(p.param(id), Some(0.0), "{id}");
    }
    assert_eq!(p.latency(), 0);
}
