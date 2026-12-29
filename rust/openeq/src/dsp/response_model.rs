//! Filter types, band design and display snapshots (port of Source/ResponseModel.h).
//! The audio thread owns the filter state; the graph and the linear-phase worker evaluate copies.

use super::analog::AnalogCascade;
use super::complex::{c, polar, real, C};
use super::filter_design::{self, Biquad, Shape};
use super::vintage;
use std::f64::consts::PI;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub enum FilterType {
    #[default]
    Bell = 0,
    LowShelf,
    HighShelf,
    LowCut,
    HighCut,
    Notch,
    BandPass,
    TiltShelf,
    AllPass,
    SoftBell,
    FlatTilt,
    FlatTop,
    NarrowResonance,
    BrickwallLowCut,
    BrickwallHighCut,
    Sword,
    AllPassHigh,
    EHighPass,
    ELowPass,
    ELowShelf,
    EHighShelf,
    ELmf,
    EHmf,
    ELowBell,
    EHighBell,
    GLmf,
    BritNHighPass,
    BritNLowShelf,
    BritNBell,
    BritNHighShelf,
    Eq250Bell,
    Eq250LowShelf,
    Eq250HighShelf,
    VtHighPass,
    VtLowPass,
    VtLowShelf,
    VtBoost,
    VtAtten,
    VtLmf,
    VtHmf,
    ToneLow,
    ToneHigh,
    BlueLow,
    GLowShelf,
    GHighShelf,
    BlueHigh,
    GHighPass,
    GLowPass,
}

pub const FILTER_TYPE_COUNT: usize = 48;

impl FilterType {
    pub fn from_index(i: i32) -> Self {
        let i = i.clamp(0, FILTER_TYPE_COUNT as i32 - 1) as u8;
        // SAFETY: repr(u8), contiguous discriminants 0..48, index clamped into range.
        unsafe { std::mem::transmute::<u8, FilterType>(i) }
    }
    pub fn index(self) -> i32 {
        self as i32
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum StereoMode {
    #[default]
    Stereo = 0,
    Mid,
    Side,
    Left,
    Right,
    MidSide,
}

impl StereoMode {
    pub fn from_index(i: i32) -> Self {
        match i {
            1 => Self::Mid,
            2 => Self::Side,
            3 => Self::Left,
            4 => Self::Right,
            5 => Self::MidSide,
            _ => Self::Stereo,
        }
    }
}

pub const MAX_STAGES: usize = 16;
pub const GRAPH_BAND_COUNT: usize = 32;
pub const ENCODED_SLOPE_BASE: i32 = 1000;

pub fn encode_slope_norm(slope_norm: f32) -> i32 {
    let s = slope_norm.clamp(0.0, 1.0);
    ENCODED_SLOPE_BASE + (s * 10000.0 + 0.5) as i32
}
pub fn is_encoded_slope(slope_db: i32) -> bool {
    slope_db >= ENCODED_SLOPE_BASE
}
pub fn decode_slope_norm(slope_db: i32) -> f64 {
    (slope_db - ENCODED_SLOPE_BASE) as f64 / 10000.0
}

pub const BRICKWALL_POLES: i32 = 30;
pub const BRICKWALL_SLOPE_DB: i32 = 180;

pub fn is_brickwall(t: FilterType) -> bool {
    matches!(t, FilterType::BrickwallLowCut | FilterType::BrickwallHighCut)
}

#[derive(Clone, Copy)]
pub struct TypeTraits {
    pub base: FilterType,
    pub gain_limit: i32,
    pub q_scale: f32,
    pub fixed_q: f32,
    pub mirror: bool,
    pub mid_sink: bool,
    pub high_loss: bool,
}

pub fn type_traits(t: FilterType) -> TypeTraits {
    use FilterType as F;
    let mut r = TypeTraits { base: t, gain_limit: 0, q_scale: 1.0, fixed_q: 0.0, mirror: false, mid_sink: false, high_loss: false };
    match t {
        F::Sword => {
            r.base = F::Bell;
            r.q_scale = 2.0
        }
        F::AllPassHigh => {
            r.base = F::AllPass;
            r.mirror = true
        }
        F::EHighPass | F::BritNHighPass | F::VtHighPass | F::GHighPass => r.base = F::LowCut,
        F::ELowPass | F::VtLowPass | F::GLowPass => r.base = F::HighCut,
        F::ELowShelf => {
            r.base = F::LowShelf;
            r.q_scale = 0.8
        }
        F::EHighShelf => {
            r.base = F::HighShelf;
            r.q_scale = 0.8
        }
        F::ELmf => {
            r.base = F::Bell;
            r.q_scale = 0.9
        }
        F::EHmf => {
            r.base = F::Bell;
            r.q_scale = 1.1
        }
        F::ELowBell | F::EHighBell => {
            r.base = F::Bell;
            r.fixed_q = 0.7
        }
        F::GLmf => {
            r.base = F::Bell;
            r.q_scale = 1.2
        }
        F::BritNLowShelf => r.base = F::LowShelf,
        F::BritNBell => r.base = F::Bell,
        F::BritNHighShelf => r.base = F::HighShelf,
        F::Eq250Bell => {
            r.base = F::Bell;
            r.q_scale = 0.8
        }
        F::Eq250LowShelf => {
            r.base = F::LowShelf;
            r.fixed_q = 0.5
        }
        F::Eq250HighShelf => {
            r.base = F::HighShelf;
            r.fixed_q = 0.5
        }
        F::VtLowShelf => {
            r.base = F::LowShelf;
            r.mid_sink = true
        }
        F::VtBoost => {
            r.base = F::Bell;
            r.gain_limit = 1
        }
        F::VtAtten => {
            r.base = F::HighShelf;
            r.gain_limit = -1
        }
        F::VtLmf => {
            r.base = F::Bell;
            r.q_scale = 0.8
        }
        F::VtHmf => {
            r.base = F::Bell;
            r.q_scale = 1.2
        }
        F::ToneLow => {
            r.base = F::LowShelf;
            r.high_loss = true
        }
        F::ToneHigh => r.base = F::HighShelf,
        F::BlueLow => {
            r.base = F::LowShelf;
            r.gain_limit = 1
        }
        F::BlueHigh => {
            r.base = F::HighShelf;
            r.gain_limit = 1
        }
        _ => {}
    }
    r
}

pub fn shape_of(t: FilterType) -> FilterType {
    type_traits(t).base
}
pub fn is_all_pass(t: FilterType) -> bool {
    shape_of(t) == FilterType::AllPass
}
pub fn uses_gain(t: FilterType) -> bool {
    use FilterType as F;
    matches!(shape_of(t), F::Bell | F::LowShelf | F::HighShelf | F::TiltShelf | F::SoftBell | F::FlatTilt | F::FlatTop | F::NarrowResonance)
}
pub fn is_cut(t: FilterType) -> bool {
    let s = shape_of(t);
    s == FilterType::LowCut || s == FilterType::HighCut || is_brickwall(t)
}
pub fn is_generic_filter(t: FilterType) -> bool {
    use FilterType as F;
    matches!(t, F::Bell | F::LowShelf | F::HighShelf | F::Notch | F::BandPass | F::LowCut | F::HighCut)
}
pub fn uses_continuous_slope(t: FilterType) -> bool {
    is_generic_filter(t) || t == FilterType::VtLowShelf
}
pub fn slope_is_attenuation(t: FilterType) -> bool {
    t == FilterType::VtLowShelf
}
pub fn uses_q(t: FilterType) -> bool {
    use FilterType as F;
    if matches!(t, F::LowShelf | F::HighShelf) {
        return false;
    }
    if matches!(t, F::LowCut | F::HighCut) {
        return true;
    }
    if matches!(t, F::VtLowShelf | F::ToneLow | F::ToneHigh | F::BlueHigh) {
        return false;
    }
    !is_cut(t) && shape_of(t) != F::FlatTilt && type_traits(t).fixed_q <= 0.0
}
pub fn uses_slope(t: FilterType) -> bool {
    uses_continuous_slope(t)
}
pub fn supports_dynamics(t: FilterType) -> bool {
    uses_gain(t)
}
pub fn supported_in_linear_phase(t: FilterType) -> bool {
    !is_all_pass(t)
}

pub fn clamp_frequency(frequency: f32, sample_rate: f64) -> f32 {
    let upper = 20000.0f64.min(sample_rate * 0.49) as f32;
    let lower = 10.0f32;
    if !(upper > lower) {
        return lower;
    }
    if frequency.is_nan() {
        return lower;
    }
    frequency.clamp(lower, upper)
}

/// The Q a band of type `t` works with when its control says `q`.
pub fn effective_q(t: FilterType, q: f32) -> f32 {
    let traits = type_traits(t);
    clamp_q(if traits.fixed_q > 0.0 { traits.fixed_q } else { q * traits.q_scale })
}
pub fn clamp_q(q: f32) -> f32 {
    if q.is_nan() {
        return 0.025;
    }
    q.clamp(0.025, 40.0)
}

pub fn same_bits(a: f32, b: f32) -> bool {
    a.to_bits() == b.to_bits()
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct NormalizedStage {
    pub order: i32,
    pub c: [f32; 5],
}

/// JUCE Decibels::decibelsToGain with the default -100 dB floor.
pub fn db_to_gain(db: f32) -> f64 {
    let db = db as f64;
    if db > -100.0 {
        10f64.powf(db * 0.05)
    } else {
        0.0
    }
}

pub type Raw = [f64; 6];
const UNITY: Raw = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// The juce::dsp::IIR::ArrayCoefficients designs (RBJ cookbook forms). `fl` computes them in f32,
/// as the JUCE build's float design (graph, linear-phase kernels, auto gain) did; otherwise in f64.
pub mod coeffs {
    use super::Raw;
    use std::ops::{Add, Div, Mul, Neg, Sub};

    pub trait Real: Copy + PartialOrd + Add<Output = Self> + Sub<Output = Self> + Mul<Output = Self> + Div<Output = Self> + Neg<Output = Self> {
        fn of(x: f64) -> Self;
        fn to(self) -> f64;
        fn tan(self) -> Self;
        fn sin(self) -> Self;
        fn cos(self) -> Self;
        fn sqrt(self) -> Self;
        fn pi() -> Self;
    }
    macro_rules! real {
        ($t:ty, $pi:expr) => {
            impl Real for $t {
                fn of(x: f64) -> Self { x as $t }
                fn to(self) -> f64 { self as f64 }
                fn tan(self) -> Self { <$t>::tan(self) }
                fn sin(self) -> Self { <$t>::sin(self) }
                fn cos(self) -> Self { <$t>::cos(self) }
                fn sqrt(self) -> Self { <$t>::sqrt(self) }
                fn pi() -> Self { $pi }
            }
        };
    }
    real!(f32, std::f32::consts::PI);
    real!(f64, std::f64::consts::PI);

    fn out<T: Real>(v: [T; 6]) -> Raw {
        v.map(|x| x.to())
    }
    fn mx<T: Real>(a: T, b: T) -> T {
        if a < b { b } else { a }
    }
    // gainWithLowerBound (gain, -300 dB): decibelsToGain (-300) is 0, so the floor is 0.
    fn floor<T: Real>(g: T) -> T {
        mx(g, T::of(0.0))
    }
    fn one<T: Real>() -> T {
        T::of(1.0)
    }
    fn two<T: Real>() -> T {
        T::of(2.0)
    }

    fn lp<T: Real>(sr: f64, f: T, q: T) -> Raw {
        let n = one::<T>() / (T::pi() * f / T::of(sr)).tan();
        let n2 = n * n;
        let iq = one::<T>() / q;
        let c1 = one::<T>() / (one::<T>() + iq * n + n2);
        out([c1, c1 * two(), c1, one(), c1 * two() * (one::<T>() - n2), c1 * (one::<T>() - iq * n + n2)])
    }
    fn hp<T: Real>(sr: f64, f: T, q: T) -> Raw {
        let n = (T::pi() * f / T::of(sr)).tan();
        let n2 = n * n;
        let iq = one::<T>() / q;
        let c1 = one::<T>() / (one::<T>() + iq * n + n2);
        out([c1, c1 * T::of(-2.0), c1, one(), c1 * two() * (n2 - one()), c1 * (one::<T>() - iq * n + n2)])
    }
    fn bp<T: Real>(sr: f64, f: T, q: T) -> Raw {
        let n = one::<T>() / (T::pi() * f / T::of(sr)).tan();
        let n2 = n * n;
        let iq = one::<T>() / q;
        let c1 = one::<T>() / (one::<T>() + iq * n + n2);
        out([c1 * n * iq, T::of(0.0), -c1 * n * iq, one(), c1 * two() * (one::<T>() - n2), c1 * (one::<T>() - iq * n + n2)])
    }
    fn nt<T: Real>(sr: f64, f: T, q: T) -> Raw {
        let n = one::<T>() / (T::pi() * f / T::of(sr)).tan();
        let n2 = n * n;
        let iq = one::<T>() / q;
        let c1 = one::<T>() / (one::<T>() + n * iq + n2);
        let b0 = c1 * (one::<T>() + n2);
        let b1 = two::<T>() * c1 * (one::<T>() - n2);
        out([b0, b1, b0, one(), b1, c1 * (one::<T>() - n * iq + n2)])
    }
    fn ap<T: Real>(sr: f64, f: T, q: T) -> Raw {
        let n = one::<T>() / (T::pi() * f / T::of(sr)).tan();
        let n2 = n * n;
        let iq = one::<T>() / q;
        let c1 = one::<T>() / (one::<T>() + iq * n + n2);
        let b0 = c1 * (one::<T>() - n * iq + n2);
        let b1 = c1 * two() * (one::<T>() - n2);
        out([b0, b1, one(), one(), b1, b0])
    }
    fn ls<T: Real>(sr: f64, f: T, q: T, gain: T) -> Raw {
        let a = floor(gain).sqrt();
        let am1 = a - one();
        let ap1 = a + one();
        let omega = (two::<T>() * T::pi() * mx(f, T::of(2.0))) / T::of(sr);
        let coso = omega.cos();
        let beta = omega.sin() * a.sqrt() / q;
        let amc = am1 * coso;
        out([a * (ap1 - amc + beta), a * two() * (am1 - ap1 * coso), a * (ap1 - amc - beta), ap1 + amc + beta, T::of(-2.0) * (am1 + ap1 * coso), ap1 + amc - beta])
    }
    fn hs<T: Real>(sr: f64, f: T, q: T, gain: T) -> Raw {
        let a = floor(gain).sqrt();
        let am1 = a - one();
        let ap1 = a + one();
        let omega = (two::<T>() * T::pi() * mx(f, T::of(2.0))) / T::of(sr);
        let coso = omega.cos();
        let beta = omega.sin() * a.sqrt() / q;
        let amc = am1 * coso;
        out([a * (ap1 + amc + beta), a * T::of(-2.0) * (am1 + ap1 * coso), a * (ap1 + amc - beta), ap1 - amc + beta, two::<T>() * (am1 - ap1 * coso), ap1 - amc - beta])
    }
    fn pk<T: Real>(sr: f64, f: T, q: T, gain: T) -> Raw {
        let a = floor(gain).sqrt();
        let omega = (two::<T>() * T::pi() * mx(f, T::of(2.0))) / T::of(sr);
        let alpha = omega.sin() / (q * two());
        let c2 = T::of(-2.0) * omega.cos();
        let ata = alpha * a;
        let aoa = alpha / a;
        out([one::<T>() + ata, c2, one::<T>() - ata, one::<T>() + aoa, c2, one::<T>() - aoa])
    }
    fn lp1<T: Real>(sr: f64, f: T) -> Raw {
        let n = (T::pi() * f / T::of(sr)).tan();
        out([n, n, T::of(0.0), n + one(), n - one(), T::of(0.0)])
    }
    fn hp1<T: Real>(sr: f64, f: T) -> Raw {
        let n = (T::pi() * f / T::of(sr)).tan();
        out([one(), T::of(-1.0), T::of(0.0), n + one(), n - one(), T::of(0.0)])
    }

    macro_rules! pick {
        ($name:ident, $g:ident, ($($a:ident),*)) => {
            pub fn $name(sr: f64, $($a: f64,)* fl: bool) -> Raw {
                if fl { $g::<f32>(sr, $($a as f32),*) } else { $g::<f64>(sr, $($a),*) }
            }
        };
    }
    pick!(low_pass, lp, (f, q));
    pick!(high_pass, hp, (f, q));
    pick!(band_pass, bp, (f, q));
    pick!(notch, nt, (f, q));
    pick!(all_pass, ap, (f, q));
    pick!(low_shelf, ls, (f, q, g));
    pick!(high_shelf, hs, (f, q, g));
    pick!(peak, pk, (f, q, g));
    pick!(first_order_low_pass, lp1, (f));
    pick!(first_order_high_pass, hp1, (f));
}

pub fn impulse_invariant_low_pass(sample_rate: f64, frequency: f32, q: f32) -> Raw {
    let omega = 2.0 * PI * frequency as f64;
    let zeta = 0.5 / q as f64;
    let period = 1.0 / sample_rate;
    let r = (-zeta * omega * period).exp();
    let theta = omega * (1.0 - zeta * zeta).sqrt() * period;
    let a1 = -2.0 * r * theta.cos();
    let a2 = r * r;
    let b1 = 1.0 + a1 + a2;
    [0.0, b1, 0.0, 1.0, a1, a2]
}

fn impulse_low_pass_cascade_magnitude(sample_rate: f64, frequency: f64, qs: &[f64], scale: f64) -> f64 {
    let mut magnitude = 1.0;
    for &q in qs {
        let cc = impulse_invariant_low_pass(sample_rate, (frequency * scale) as f32, q as f32);
        let z_inv = polar(1.0, -2.0 * PI * frequency / sample_rate);
        let response = z_inv * cc[1] / (real(1.0) + z_inv * cc[4] + z_inv * cc[5] * z_inv);
        magnitude *= response.norm();
    }
    magnitude
}

#[derive(Clone, Copy, Debug)]
pub struct DesignedBand {
    pub ty: FilterType,
    pub frequency: f32,
    pub gain_db: f32,
    pub q: f32,
    pub slope_db: i32,
    pub stage_count: usize,
    pub raw: [Raw; MAX_STAGES],
}

impl Default for DesignedBand {
    fn default() -> Self {
        Self { ty: FilterType::Bell, frequency: 1000.0, gain_db: 0.0, q: 1.0, slope_db: 12, stage_count: 0, raw: [[0.0; 6]; MAX_STAGES] }
    }
}

struct FittedStage(u8, f64, f64, f64);

fn build_fitted_cascade(d: &mut DesignedBand, sr: f64, reference: f64, stages: &[FittedStage], gain_db: f32, fl: bool) {
    for (i, st) in stages.iter().enumerate().take(MAX_STAGES) {
        let frequency = clamp_frequency((reference * 2f64.powf(st.1)) as f32, sr) as f64;
        let linear = db_to_gain((st.3 * gain_db as f64) as f32);
        d.raw[i] = match st.0 {
            b'L' => coeffs::low_shelf(sr, frequency, st.2 as f32 as f64, linear, fl),
            b'H' => coeffs::high_shelf(sr, frequency, st.2 as f32 as f64, linear, fl),
            b'P' => coeffs::high_pass(sr, frequency, st.2 as f32 as f64, fl),
            b'Q' => coeffs::low_pass(sr, frequency, st.2 as f32 as f64, fl),
            _ => coeffs::peak(sr, frequency, st.2 as f32 as f64, linear, fl),
        };
    }
    d.stage_count = stages.len().min(MAX_STAGES);
}

fn biquads_to_raw(d: &mut DesignedBand, sections: &[Biquad]) {
    for (i, s) in sections.iter().enumerate() {
        d.raw[i] = [s.b0, s.b1, s.b2, 1.0, s.a1, s.a2];
    }
}

const fn fs(k: u8, o: f64, q: f64, f: f64) -> FittedStage {
    FittedStage(k, o, q, f)
}
static EQ250_LOW: [FittedStage; 3] = [fs(b'L', 2.9218, 1.0351, -0.0440), fs(b'B', -0.0170, 0.2005, 1.0068), fs(b'H', 1.7977, 1.0938, 0.0284)];
static EQ250_HIGH: [FittedStage; 3] = [fs(b'L', 3.4258, 1.1647, 0.0110), fs(b'B', -0.0809, 0.2030, 0.8171), fs(b'H', 1.1638, 0.7193, 0.0455)];
static E_HIGH_BELL: [FittedStage; 3] = [fs(b'B', 1.9916, 0.0520, 0.1404), fs(b'B', -0.0223, 0.2982, 0.8721), fs(b'H', 2.3232, 0.7071, 0.0748)];
static E_HIGH_SHELF: [FittedStage; 3] = [fs(b'L', -0.1149, 1.1364, -0.0081), fs(b'B', 2.2222, 0.2845, 0.1236), fs(b'H', -0.6572, 0.4902, 0.9835)];
static E_LOW_BELL: [FittedStage; 1] = [fs(b'B', -0.0690, 0.2956, 1.0020)];
static BRITN_LOW: [FittedStage; 3] = [fs(b'L', 1.4000, 0.6381, 0.8131), fs(b'B', -3.7966, 0.1135, 0.1921), fs(b'H', 0.0925, 1.6072, -0.0482)];
static BRITN_HIGH: [FittedStage; 3] = [fs(b'L', -0.0379, 1.1411, -0.1100), fs(b'B', 0.2354, 0.6795, -0.1600), fs(b'H', -1.0403, 0.6086, 1.0216)];
static FLAT_TOP: [FittedStage; 2] = [fs(b'B', 0.2183, 1.1289, 0.2475), fs(b'B', -0.0693, 1.0216, 0.7841)];
static G_LMF: [FittedStage; 1] = [fs(b'B', 0.0053, 0.3474, 1.0004)];
static E_HIGH_PASS: [FittedStage; 2] = [fs(b'P', 0.1872, 0.7538, 0.0), fs(b'P', -6.9283, 0.7372, 0.0)];
static VT_HIGH_PASS: [FittedStage; 2] = [fs(b'P', -0.0523, 0.6828, 0.0), fs(b'P', -6.6508, 0.7073, 0.0)];
static G_LOW_SHELF: [FittedStage; 3] = [fs(b'L', 0.7375, 0.4724, 0.7671), fs(b'B', -3.1104, 0.0778, 0.2419), fs(b'H', -3.7309, 1.1020, -0.0036)];
static G_HIGH_SHELF: [FittedStage; 3] = [fs(b'L', -0.3110, 1.1597, -0.0508), fs(b'B', -0.4015, 0.5501, -0.1713), fs(b'H', -1.2205, 0.5862, 0.9925)];

/// The double design of one band (the audio path). `design_band` rounds it for the graph.
pub fn design_band_t(ty: FilterType, frequency: f32, gain_db: f32, q: f32, slope_db: i32, sr: f64) -> DesignedBand {
    design_band_impl(ty, frequency, gain_db, q, slope_db, sr, false)
}

fn design_band_impl(ty: FilterType, frequency: f32, gain_db: f32, q: f32, slope_db: i32, sr: f64, fl: bool) -> DesignedBand {
    use FilterType as F;
    let mut d = DesignedBand { ty, frequency: clamp_frequency(frequency, sr), gain_db, q: clamp_q(q), slope_db, stage_count: 1, ..Default::default() };
    if sr <= 0.0 {
        return d;
    }
    let fr = d.frequency as f64;

    if is_encoded_slope(slope_db) && is_generic_filter(ty) {
        let shape = match ty {
            F::LowShelf => Shape::LowShelf,
            F::HighShelf => Shape::HighShelf,
            F::Notch => Shape::Notch,
            F::BandPass => Shape::BandPass,
            F::LowCut => Shape::HighPass,
            F::HighCut => Shape::LowPass,
            _ => Shape::Bell,
        };
        let mut sections = [Biquad::default(); MAX_STAGES];
        let count = filter_design::design(shape, sr, fr, gain_db as f64, d.q as f64, decode_slope_norm(slope_db), &mut sections);
        if count == 0 {
            d.raw[0] = UNITY;
            d.stage_count = 1;
            return d;
        }
        biquads_to_raw(&mut d, &sections[..count]);
        d.stage_count = count;
        return d;
    }

    let vintage_type = match ty {
        F::BlueLow => Some(vintage::Type::BlueLow),
        F::BlueHigh => Some(vintage::Type::BlueHigh),
        F::GHighPass => Some(vintage::Type::GHighPass),
        F::ELowPass => Some(vintage::Type::ELowPass),
        F::GLowPass => Some(vintage::Type::GLowPass),
        F::VtLowPass => Some(vintage::Type::VtLowPass),
        F::BritNHighPass => Some(vintage::Type::BritNHighPass),
        F::VtLowShelf => Some(vintage::Type::VtLowShelf),
        F::ToneLow => Some(vintage::Type::ToneLow),
        F::ToneHigh => Some(vintage::Type::ToneHigh),
        _ => None,
    };
    if let Some(vt) = vintage_type {
        let mut cascade = AnalogCascade::default();
        let vslope = if is_encoded_slope(slope_db) { decode_slope_norm(slope_db) } else { 0.0 };
        if !vintage::design_analog(vt, fr, gain_db as f64, d.q as f64, &mut cascade, vslope) {
            d.raw[0] = UNITY;
            d.stage_count = 1;
            return d;
        }
        let mut sections = [Biquad::default(); MAX_STAGES];
        let count = filter_design::digitise(&cascade, sr, &mut sections);
        biquads_to_raw(&mut d, &sections[..count]);
        d.stage_count = count.max(1);
        return d;
    }

    if ty == F::VtAtten {
        let u = (-gain_db).max(0.0);
        let mut s = 0.0f32;
        if u > 0.0 && u <= 12.0 {
            s = -1.048_316_8 * u + 0.006_819_794 * u * u - 0.001_110_705 * u * u * u;
        } else if u > 12.0 {
            let s12 = -13.517f32;
            s = s12 + (u - 12.0) * (-18.246 - s12) / 3.0;
        }
        let s = s.clamp(-18.246, 0.0);
        let qs = (0.490_742_95 + 0.005_047_484 * u - 0.000_944_086 * u * u + 0.000_026_823 * u * u * u).clamp(0.02, 12.0);
        let ck = 934.552_4 - 102.560_885 * u + 12.617_993 * u * u - 0.330_062 * u * u * u;
        let knee = ck * (d.frequency / 1033.0).max(1.0);
        let mut written = 0;
        if s.abs() >= 1.0e-3 {
            d.raw[0] = coeffs::high_shelf(sr, clamp_frequency(knee, sr) as f64, qs as f64, db_to_gain(s), fl);
            written = 1;
        }
        if written == 0 {
            d.raw[0] = UNITY;
            written = 1;
        }
        d.stage_count = written;
        d.q = clamp_q(0.5);
        return d;
    }

    let fitted: Option<(&[FittedStage], f64, f32)> = match ty {
        F::Eq250LowShelf => Some((&EQ250_LOW, 1000.0f64.min(fr), 0.2)),
        F::Eq250HighShelf => Some((&EQ250_HIGH, 1000.0, 0.2)),
        F::EHighBell => Some((&E_HIGH_BELL, fr, 0.2)),
        F::EHighShelf => Some((&E_HIGH_SHELF, fr, 0.2)),
        F::ELowBell => Some((&E_LOW_BELL, fr, 0.3)),
        F::BritNLowShelf => Some((&BRITN_LOW, fr, 0.6)),
        F::BritNHighShelf => Some((&BRITN_HIGH, fr, 0.6)),
        F::FlatTop => Some((&FLAT_TOP, fr, 1.1)),
        F::GLmf => Some((&G_LMF, fr, 0.35)),
        F::GLowShelf => Some((&G_LOW_SHELF, fr, 0.5)),
        F::EHighPass => Some((&E_HIGH_PASS, fr, 0.74)),
        F::VtHighPass => Some((&VT_HIGH_PASS, fr, 0.7)),
        F::GHighShelf => Some((&G_HIGH_SHELF, fr, 0.6)),
        _ => None,
    };
    if let Some((stages, reference, qd)) = fitted {
        build_fitted_cascade(&mut d, sr, reference, stages, gain_db, fl);
        d.q = clamp_q(qd);
        return d;
    }

    let traits = type_traits(ty);
    if traits.base != ty {
        let mut gain = gain_db;
        if traits.gain_limit > 0 {
            gain = gain.max(0.0);
        } else if traits.gain_limit < 0 {
            gain = gain.min(0.0);
        }
        let q_used = effective_q(ty, q);
        let mut shape = design_band_impl(traits.base, frequency, gain, q_used, slope_db, sr, fl);
        shape.ty = ty;
        shape.gain_db = gain;
        shape.q = q_used;
        if traits.mirror {
            for r in &mut shape.raw[..shape.stage_count] {
                r[1] = -r[1];
                r[4] = -r[4];
            }
        }
        if traits.mid_sink && shape.stage_count < MAX_STAGES {
            shape.raw[shape.stage_count] = coeffs::peak(sr, clamp_frequency(shape.frequency * 3.0, sr) as f64, 0.7f32 as f64, db_to_gain(-0.25 * gain), fl);
            shape.stage_count += 1;
        }
        if traits.high_loss && shape.stage_count < MAX_STAGES {
            shape.raw[shape.stage_count] = coeffs::high_shelf(sr, clamp_frequency(4000.0, sr) as f64, 0.7f32 as f64, db_to_gain(-0.2 * gain.max(0.0)), fl);
            shape.stage_count += 1;
        }
        return shape;
    }

    let linear_gain = db_to_gain(d.gain_db);
    let dq = d.q as f64;
    match ty {
        F::Bell => d.raw[0] = coeffs::peak(sr, fr, dq, linear_gain, fl),
        F::LowShelf => d.raw[0] = coeffs::low_shelf(sr, fr, dq, linear_gain, fl),
        F::HighShelf => d.raw[0] = coeffs::high_shelf(sr, fr, dq, linear_gain, fl),
        F::TiltShelf => {
            let full = db_to_gain(d.gain_db) as f32 as f64;
            let inv = db_to_gain(-d.gain_db) as f32 as f64;
            d.stage_count = 2;
            d.raw[0] = coeffs::low_shelf(sr, fr, dq, inv, fl);
            d.raw[1] = coeffs::high_shelf(sr, fr, dq, full, fl);
        }
        F::Notch => d.raw[0] = coeffs::notch(sr, fr, dq, fl),
        F::BandPass => d.raw[0] = coeffs::band_pass(sr, fr, dq, fl),
        F::AllPass => d.raw[0] = coeffs::all_pass(sr, fr, dq, fl),
        F::SoftBell => {
            let q_eff = clamp_q(d.q * (1.0 + 0.15 * d.gain_db.abs() / 12.0));
            d.q = q_eff;
            d.raw[0] = coeffs::peak(sr, fr, q_eff as f64, linear_gain, fl);
        }
        F::FlatTilt => {
            const GAINS_AT_6: [f32; 15] = [
                -1.69327, -1.83087, -5.98842, -5.32816, 2.00866, 6.91748, 0.42315, 8.65194, 7.76851, 3.25589, -5.18791, -0.01847, -3.70616, -3.70616, -3.70616,
            ];
            const SHELF_Q: f32 = 0.15;
            let scale = d.gain_db / 6.0;
            let mut count = 0;
            for (k, g) in GAINS_AT_6.iter().enumerate() {
                let pivot = clamp_frequency(1000.0 * 2f32.powf(k as f32 - 7.0), sr);
                d.raw[count] = coeffs::high_shelf(sr, pivot as f64, SHELF_Q as f64, db_to_gain(g * scale), fl);
                count += 1;
            }
            let offset_db = scale * (1000.0 / d.frequency).log2();
            d.raw[count] = [db_to_gain(offset_db), 0.0, 0.0, 1.0, 0.0, 0.0];
            count += 1;
            d.stage_count = count;
            d.q = SHELF_Q;
        }
        F::NarrowResonance => {
            let q_eff = clamp_q(d.q * 4.0);
            d.q = q_eff;
            d.raw[0] = coeffs::peak(sr, fr, q_eff as f64, linear_gain, fl);
        }
        F::LowCut | F::HighCut | F::BrickwallLowCut | F::BrickwallHighCut => {
            let high_pass = matches!(ty, F::LowCut | F::BrickwallLowCut);
            if is_brickwall(ty) {
                const RATIOS: [f64; 15] = [1.0287, 0.9848, 0.5000, 1.7615, 0.8422, 1.8274, 3.2683, 1.5256, 2.4631, 2.3359, 0.6815, 1.7172, 2.3688, 1.7555, 2.3451];
                const QS: [f64; 15] = [21.3706, 13.7389, 1.0297, 0.3525, 6.0471, 0.3053, 5.1587, 0.3295, 0.5592, 0.3681, 2.2832, 0.3298, 0.3889, 0.3759, 0.2564];
                d.stage_count = 15;
                for i in 0..15 {
                    let sf = clamp_frequency((fr * if high_pass { 1.0 / RATIOS[i] } else { RATIOS[i] }) as f32, sr) as f64;
                    let q = QS[i] as f32 as f64;
                    d.raw[i] = if high_pass { coeffs::high_pass(sr, sf, q, fl) } else { coeffs::low_pass(sr, sf, q, fl) };
                }
            } else {
                let poles = ((slope_db as f32 / 6.0).round() as i32).clamp(1, MAX_STAGES as i32 * 2);
                if poles <= 1 {
                    d.raw[0] = if high_pass { coeffs::first_order_high_pass(sr, fr, fl) } else { coeffs::first_order_low_pass(sr, fr, fl) };
                } else {
                    let sections = ((poles / 2).max(0) as usize).min(MAX_STAGES);
                    let mut qs = [0.0f64; MAX_STAGES];
                    for k in 1..=sections {
                        let theta = PI * (2.0 * k as f64 - 1.0) / (2.0 * poles as f64);
                        qs[k - 1] = 1.0 / (2.0 * theta.cos());
                    }
                    d.stage_count = sections;
                    let mut scale = 1.0;
                    if !high_pass {
                        let target = 1.0 / 2f64.sqrt();
                        let (mut low, mut high) = (0.9, 1.1);
                        for _ in 0..40 {
                            let mid = 0.5 * (low + high);
                            let value = impulse_low_pass_cascade_magnitude(sr, fr, &qs[..sections], mid);
                            if value > target {
                                high = mid;
                            } else {
                                low = mid;
                            }
                        }
                        scale = 0.5 * (low + high);
                    }
                    for i in 0..sections {
                        let sq = qs[i] as f32;
                        d.raw[i] = if high_pass {
                            coeffs::high_pass(sr, fr, sq as f64, fl)
                        } else {
                            impulse_invariant_low_pass(sr, d.frequency * scale as f32, sq)
                        };
                    }
                }
            }
        }
        _ => {}
    }
    d
}

/// Float design for the graph, linear-phase kernels and tests.
pub fn design_band(ty: FilterType, frequency: f32, gain_db: f32, q: f32, slope_db: i32, sr: f64) -> DesignedBand {
    let mut d = design_band_impl(ty, frequency, gain_db, q, slope_db, sr, true);
    for r in &mut d.raw {
        for v in r.iter_mut() {
            *v = *v as f32 as f64;
        }
    }
    d
}

/// Divide by a0 and drop it (juce Coefficients::assignImpl).
pub fn normalize_biquad(raw: &Raw) -> NormalizedStage {
    let a0 = raw[3] as f32;
    let inv = if a0.abs() > 1.0e-12 { 1.0 / a0 } else { 0.0 };
    NormalizedStage { order: 2, c: [raw[0] as f32 * inv, raw[1] as f32 * inv, raw[2] as f32 * inv, raw[4] as f32 * inv, raw[5] as f32 * inv] }
}

fn stage_response(stage: &NormalizedStage, frequency: f64, sr: f64) -> Option<C> {
    if stage.order <= 0 || sr <= 0.0 || !frequency.is_finite() {
        return None;
    }
    let nyq = sr * 0.5;
    let f = frequency.clamp(0.0, nyq * 0.999);
    let jw = c(0.0, -2.0 * PI * f / sr).exp();
    let order = stage.order as usize;
    let mut num = C::default();
    let mut factor = real(1.0);
    for n in 0..=order {
        num += factor * stage.c[n] as f64;
        factor *= jw;
    }
    let mut den = real(1.0);
    factor = jw;
    for n in 0..order {
        den += factor * stage.c[order + 1 + n] as f64;
        factor *= jw;
    }
    Some(num / den)
}

pub fn stage_magnitude(stage: &NormalizedStage, frequency: f64, sr: f64) -> f64 {
    match stage_response(stage, frequency, sr) {
        Some(h) => {
            let m = h.norm();
            if m.is_finite() {
                m
            } else {
                1.0
            }
        }
        None => 1.0,
    }
}

pub fn stage_phase(stage: &NormalizedStage, frequency: f64, sr: f64) -> f64 {
    stage_response(stage, frequency, sr).map(|h| h.arg()).unwrap_or(0.0)
}

pub fn designed_magnitude(d: &DesignedBand, frequency: f64, sr: f64) -> f64 {
    let mut mag = 1.0;
    for r in &d.raw[..d.stage_count] {
        mag *= stage_magnitude(&normalize_biquad(r), frequency, sr);
    }
    mag
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct GraphBand {
    pub commanded_active: bool,
    pub audible: bool,
    pub ty: FilterType,
    pub stereo_mode: StereoMode,
    pub target_frequency: f32,
    pub target_gain_db: f32,
    pub applied_frequency: f32,
    pub applied_gain_db: f32,
    pub applied_q: f32,
    pub slope_db: i32,
    pub stage_count: usize,
    pub pan: f32,
    pub split_on: bool,
    pub split_trans_db: f32,
    pub split_tail_db: f32,
    pub stages: [NormalizedStage; MAX_STAGES],
    pub tail_stages: [NormalizedStage; MAX_STAGES],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphSnapshot {
    pub sample_rate: f64,
    pub bands: [GraphBand; GRAPH_BAND_COUNT],
}

impl Default for GraphSnapshot {
    fn default() -> Self {
        Self { sample_rate: 44100.0, bands: [GraphBand::default(); GRAPH_BAND_COUNT] }
    }
}

pub fn has_split_bands(s: &GraphSnapshot) -> bool {
    s.bands.iter().any(|b| b.audible && b.split_on)
}

pub fn band_tonal_magnitude(b: &GraphBand, f: f64, sr: f64) -> f64 {
    let src = if b.split_on { &b.tail_stages } else { &b.stages };
    let mut m = 1.0;
    for st in &src[..b.stage_count] {
        m *= stage_magnitude(st, f, sr);
    }
    if m.is_finite() {
        m
    } else {
        1.0
    }
}

pub fn band_magnitude(b: &GraphBand, f: f64, sr: f64) -> f64 {
    let mut m = 1.0;
    for st in &b.stages[..b.stage_count] {
        m *= stage_magnitude(st, f, sr);
    }
    if m.is_finite() {
        m
    } else {
        1.0
    }
}

pub fn band_transient_magnitude(b: &GraphBand, f: f64, sr: f64) -> f64 {
    band_magnitude(b, f, sr)
}

pub fn split_transient_magnitude(s: &GraphSnapshot, f: f64) -> f32 {
    let mut m = 1.0;
    for b in s.bands.iter().filter(|b| b.audible) {
        m *= band_transient_magnitude(b, f, s.sample_rate);
    }
    if m.is_finite() {
        m as f32
    } else {
        1.0
    }
}

pub fn split_tonal_magnitude(s: &GraphSnapshot, f: f64) -> f32 {
    let mut m = 1.0;
    for b in s.bands.iter().filter(|b| b.audible) {
        m *= band_tonal_magnitude(b, f, s.sample_rate);
    }
    if m.is_finite() {
        m as f32
    } else {
        1.0
    }
}

pub fn total_magnitude(s: &GraphSnapshot, f: f64) -> f32 {
    let mut m = 1.0;
    for b in s.bands.iter().filter(|b| b.audible) {
        for st in &b.stages[..b.stage_count] {
            m *= stage_magnitude(st, f, s.sample_rate);
        }
    }
    if m.is_finite() {
        m as f32
    } else {
        1.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RealMatrix {
    pub ll: f64,
    pub lr: f64,
    pub rl: f64,
    pub rr: f64,
}

impl Default for RealMatrix {
    fn default() -> Self {
        Self { ll: 1.0, lr: 0.0, rl: 0.0, rr: 1.0 }
    }
}

pub fn pan_weights(pan: f32) -> (f64, f64) {
    let p = (pan as f64).clamp(-1.0, 1.0);
    ((1.0 - p).min(1.0), (1.0 + p).min(1.0))
}

pub fn band_matrix(linear_gain: f64, mode: StereoMode, pan: f32) -> RealMatrix {
    let h = if linear_gain.is_finite() { linear_gain } else { 1.0 };
    let (wa, wb) = pan_weights(pan);
    match mode {
        StereoMode::MidSide => {
            let mid = wa * h + (1.0 - wa);
            let side = wb * h + (1.0 - wb);
            RealMatrix { ll: 0.5 * (mid + side), lr: 0.5 * (mid - side), rl: 0.5 * (mid - side), rr: 0.5 * (mid + side) }
        }
        StereoMode::Left => RealMatrix { ll: h, lr: 0.0, rl: 0.0, rr: 1.0 },
        StereoMode::Right => RealMatrix { ll: 1.0, lr: 0.0, rl: 0.0, rr: h },
        StereoMode::Mid => {
            let a = 0.5 * h + 0.5;
            let b = 0.5 * h - 0.5;
            RealMatrix { ll: a, lr: b, rl: b, rr: a }
        }
        StereoMode::Side => {
            let a = 0.5 + 0.5 * h;
            let b = 0.5 - 0.5 * h;
            RealMatrix { ll: a, lr: b, rl: b, rr: a }
        }
        StereoMode::Stereo => RealMatrix { ll: wa * h + (1.0 - wa), lr: 0.0, rl: 0.0, rr: wb * h + (1.0 - wb) },
    }
}

pub fn multiply(n: RealMatrix, o: RealMatrix) -> RealMatrix {
    RealMatrix {
        ll: n.ll * o.ll + n.lr * o.rl,
        lr: n.ll * o.lr + n.lr * o.rr,
        rl: n.rl * o.ll + n.rr * o.rl,
        rr: n.rl * o.lr + n.rr * o.rr,
    }
}

pub fn response_matrix(s: &GraphSnapshot, f: f64) -> RealMatrix {
    let mut m = RealMatrix::default();
    for b in s.bands.iter() {
        if !b.audible || b.stage_count == 0 {
            continue;
        }
        m = multiply(band_matrix(band_magnitude(b, f, s.sample_rate), b.stereo_mode, b.pan), m);
    }
    m
}

pub fn has_mixed_routing(s: &GraphSnapshot) -> bool {
    s.bands.iter().any(|b| b.audible && (b.stereo_mode != StereoMode::Stereo || b.pan.abs() > 1.0e-6))
}

const DP_LOW_RATIO: f64 = 0.5;
const DP_HIGH_RATIO: f64 = 2.0;
const DP_CANDIDATES: usize = 15 * 9;
/// The candidates and a pad to fill whole vectors of two. The pad's phases are NaN, so its error is
/// NaN and no search picks it.
const DP_SLOTS: usize = DP_CANDIDATES + 1;

fn all_pass_phase(d1: f64, d2: f64, z: C) -> f64 {
    ((real(d2) + z * d1 + z * z) / (real(1.0) + z * d1 + z * d2 * z)).arg()
}

/// polar(1, theta) with its cosine and sine from separate calls, as the search has always been
/// compiled: on some targets the compiler fuses the pair into one sincos call, whose sine can
/// differ in the last bit, so the fusion must not depend on where this ends up inlined.
fn unit_phasor(theta: f64) -> C {
    if !theta.is_finite() {
        return polar(1.0, theta);
    }
    c(theta.cos(), std::hint::black_box(theta).sin())
}

/// Digital+ phase compensation: second-order all-passes grid-fitted to a section's phase over
/// 0.5..2 times the band frequency. The grid, the fit frequencies and the candidates' phases there
/// depend only on the band frequency and the rate, so a band keeps them across the redesigns of a
/// dynamic gain; a search then costs five section phases and the fits.
#[derive(Clone)]
pub struct DigitalPlusGrid {
    key: Option<(u32, u64)>,
    freqs: [f64; 5],
    z: [C; 5],
    sf: f64,
    den: f64,
    candidates: [(f64, f64); DP_CANDIDATES],
    phases: [[f64; 5]; DP_CANDIDATES],
    /// `phases` by fit frequency (`by_freq[k][c] == phases[c][k]`), then the NaN pad.
    by_freq: [[f64; DP_SLOTS]; 5],
}

impl Default for DigitalPlusGrid {
    fn default() -> Self {
        Self {
            key: None,
            freqs: [0.0; 5],
            z: [C::default(); 5],
            sf: 0.0,
            den: 0.0,
            candidates: [(0.0, 0.0); DP_CANDIDATES],
            phases: [[0.0; 5]; DP_CANDIDATES],
            by_freq: [[f64::NAN; DP_SLOTS]; 5],
        }
    }
}

/// A grid point's squared distance from the line fitted through its unwrapped phases `p` at
/// `freqs` (sum `sf`, fit denominator `den`).
#[cfg(any(test, not(target_arch = "aarch64")))]
fn fit_error(mut p: [f64; 5], freqs: &[f64; 5], sf: f64, den: f64) -> f64 {
    for k in 1..5 {
        while p[k] - p[k - 1] > PI {
            p[k] -= 2.0 * PI;
        }
        while p[k] - p[k - 1] < -PI {
            p[k] += 2.0 * PI;
        }
    }
    let (mut sp, mut sfp) = (0.0, 0.0);
    for k in 0..5 {
        sp += p[k];
        sfp += freqs[k] * p[k];
    }
    let slope = if den > 1.0e-12 { (5.0 * sfp - sf * sp) / den } else { 0.0 };
    let intercept = (sp - slope * sf) / 5.0;
    let mut error = 0.0;
    for k in 0..5 {
        let dd = p[k] - (slope * freqs[k] + intercept);
        error += dd * dd;
    }
    error
}

/// The search with two grid points per vector, each lane doing the scalar search's operations in
/// its order.
#[cfg(target_arch = "aarch64")]
mod neon_search {
    use super::{DigitalPlusGrid, DP_SLOTS, PI};
    use std::arch::aarch64::*;

    /// `fit_error`'s two unwrap loops for one phase against the one before it: a step happens in
    /// the lanes whose test holds, and the loop repeats while one still does.
    #[inline(always)]
    unsafe fn unwrap(mut x: float64x2_t, prev: float64x2_t) -> float64x2_t {
        unsafe {
            let (pi, neg_pi, two_pi) = (vdupq_n_f64(PI), vdupq_n_f64(-PI), vdupq_n_f64(2.0 * PI));
            loop {
                let m = vcgtq_f64(vsubq_f64(x, prev), pi);
                if vmaxvq_u32(vreinterpretq_u32_u64(m)) == 0 {
                    break;
                }
                x = vbslq_f64(m, vsubq_f64(x, two_pi), x);
            }
            loop {
                let m = vcltq_f64(vsubq_f64(x, prev), neg_pi);
                if vmaxvq_u32(vreinterpretq_u32_u64(m)) == 0 {
                    break;
                }
                x = vbslq_f64(m, vaddq_f64(x, two_pi), x);
            }
            x
        }
    }

    /// The largest step between neighbouring phases, per lane. Max-number skips a NaN step,
    /// whose unwrap tests fail too.
    #[inline(always)]
    unsafe fn max_step(p: &[float64x2_t; 5]) -> float64x2_t {
        unsafe { vmaxnmq_f64(vmaxnmq_f64(vabdq_f64(p[1], p[0]), vabdq_f64(p[2], p[1])), vmaxnmq_f64(vabdq_f64(p[3], p[2]), vabdq_f64(p[4], p[3]))) }
    }

    /// The phases of the two points from column `c`: the section's (`base`), the point's, then the
    /// placed all-passes' in order.
    #[inline(always)]
    unsafe fn phases(grid: &DigitalPlusGrid, base: &[float64x2_t; 5], placed: &[[f64; 5]], c: usize) -> [float64x2_t; 5] {
        unsafe {
            // SAFETY: the caller keeps c + 1 < DP_SLOTS, so each load reads two elements of its row.
            let mut p: [float64x2_t; 5] = std::array::from_fn(|k| vaddq_f64(base[k], vld1q_f64(grid.by_freq[k].as_ptr().add(c))));
            for e in placed {
                for k in 0..5 {
                    p[k] = vaddq_f64(p[k], vld1q_dup_f64(&e[k]));
                }
            }
            p
        }
    }

    /// `fit_error` after the unwraps.
    #[inline(always)]
    unsafe fn fit(p: &[float64x2_t; 5], f: &[float64x2_t; 5], sf: float64x2_t, den: Option<float64x2_t>) -> float64x2_t {
        unsafe {
            let zero = vdupq_n_f64(0.0);
            let five = vdupq_n_f64(5.0);
            let (mut sp, mut sfp) = (zero, zero);
            for k in 0..5 {
                sp = vaddq_f64(sp, p[k]);
                sfp = vaddq_f64(sfp, vmulq_f64(f[k], p[k]));
            }
            let slope = match den {
                Some(den) => vdivq_f64(vsubq_f64(vmulq_f64(five, sfp), vmulq_f64(sf, sp)), den),
                None => zero,
            };
            let intercept = vdivq_f64(vsubq_f64(sp, vmulq_f64(slope, sf)), five);
            let mut error = zero;
            for k in 0..5 {
                let dd = vsubq_f64(p[k], vaddq_f64(vmulq_f64(slope, f[k]), intercept));
                error = vaddq_f64(error, vmulq_f64(dd, dd));
            }
            error
        }
    }

    #[target_feature(enable = "neon")]
    pub(super) unsafe fn search(grid: &DigitalPlusGrid, base: &[f64; 5], placed: &[[f64; 5]], mut errors: Option<&mut [f64; DP_SLOTS]>) -> Option<usize> {
        let splat = |x: &[f64; 5]| [vdupq_n_f64(x[0]), vdupq_n_f64(x[1]), vdupq_n_f64(x[2]), vdupq_n_f64(x[3]), vdupq_n_f64(x[4])];
        let (f, base) = (splat(&grid.freqs), splat(base));
        let sf = vdupq_n_f64(grid.sf);
        let den = (grid.den > 1.0e-12).then(|| vdupq_n_f64(grid.den));
        let mut best = vdupq_n_f64(1.0e300);
        let mut best_at = vdupq_n_u64(u64::MAX);
        let mut at = vcombine_u64(vcreate_u64(0), vcreate_u64(1));
        let two = vdupq_n_u64(2);
        const { assert!(DP_SLOTS.is_multiple_of(4)) };
        for c in (0..DP_SLOTS).step_by(4) {
            // SAFETY: c + 3 < DP_SLOTS.
            let (mut a, mut b) = unsafe { (phases(grid, &base, placed, c), phases(grid, &base, placed, c + 2)) };
            // One test for both vectors: an unwrap step is rare.
            if vmaxnmvq_f64(vmaxnmq_f64(unsafe { max_step(&a) }, unsafe { max_step(&b) })) > PI {
                for k in 1..5 {
                    // SAFETY: NEON only.
                    unsafe {
                        a[k] = unwrap(a[k], a[k - 1]);
                        b[k] = unwrap(b[k], b[k - 1]);
                    }
                }
            }
            // Two fits side by side: each is one long dependency chain.
            // SAFETY: NEON only.
            let fits = unsafe { [fit(&a, &f, sf, den), fit(&b, &f, sf, den)] };
            for (j, error) in fits.into_iter().enumerate() {
                if let Some(e) = errors.as_deref_mut() {
                    // SAFETY: c + 2 * j + 1 < DP_SLOTS.
                    unsafe { vst1q_f64(e.as_mut_ptr().add(c + 2 * j), error) };
                }
                // Per lane, the scalar scan over that lane's points: strictly less replaces.
                let less = vcltq_f64(error, best);
                best = vbslq_f64(less, error, best);
                best_at = vbslq_u64(less, at, best_at);
                at = vaddq_u64(at, two);
            }
        }
        // The first of equals over both lanes is the lower index. A lane that found nothing keeps
        // 1e300 and u64::MAX.
        let (e0, e1) = (vgetq_lane_f64::<0>(best), vgetq_lane_f64::<1>(best));
        let (i0, i1) = (vgetq_lane_u64::<0>(best_at), vgetq_lane_u64::<1>(best_at));
        let at = if e1 < e0 {
            i1
        } else if e0 < e1 {
            i0
        } else {
            i0.min(i1)
        };
        (at != u64::MAX).then_some(at as usize)
    }
}

impl DigitalPlusGrid {
    fn prepare(&mut self, frequency: f32, sr: f64) {
        let key = (frequency.to_bits(), sr.to_bits());
        if self.key == Some(key) {
            return;
        }
        let (mut sf, mut sff) = (0.0, 0.0);
        for k in 0..5 {
            let ratio = DP_LOW_RATIO + (DP_HIGH_RATIO - DP_LOW_RATIO) * k as f64 / 4.0;
            let f = (frequency as f64 * ratio).clamp(1.0, sr * 0.49);
            let w = 2.0 * PI * f / sr;
            self.freqs[k] = f;
            self.z[k] = unit_phasor(-w);
            sf += f;
            sff += f * f;
        }
        self.sf = sf;
        self.den = 5.0 * sff - sf * sf;
        for ri in 0..15 {
            let r = 0.1 + 0.06 * ri as f64;
            for ti in 0..9 {
                let theta = 0.15 + 0.0875 * ti as f64;
                let d1 = -2.0 * r * (theta * PI).cos();
                let d2 = r * r;
                self.candidates[ri * 9 + ti] = (d1, d2);
                self.phases[ri * 9 + ti] = std::array::from_fn(|k| all_pass_phase(d1, d2, self.z[k]));
            }
        }
        for k in 0..5 {
            for c in 0..DP_CANDIDATES {
                self.by_freq[k][c] = self.phases[c][k];
            }
        }
        self.key = Some(key);
    }

    /// The grid point whose phases, added to the section's (`base`) and then to the placed
    /// all-passes' in order, lie nearest a line: the first of equals, none when no error is below
    /// 1e300. Stores every point's error in `errors` if given.
    #[cfg(target_arch = "aarch64")]
    fn search(&self, base: &[f64; 5], placed: &[[f64; 5]], errors: Option<&mut [f64; DP_SLOTS]>) -> Option<usize> {
        // SAFETY: NEON is part of every aarch64 target.
        unsafe { neon_search::search(self, base, placed, errors) }
    }

    #[cfg(not(target_arch = "aarch64"))]
    fn search(&self, base: &[f64; 5], placed: &[[f64; 5]], mut errors: Option<&mut [f64; DP_SLOTS]>) -> Option<usize> {
        let mut best = None;
        let mut best_error = 1.0e300;
        for c in 0..DP_CANDIDATES {
            let p = std::array::from_fn(|k| placed.iter().fold(base[k] + self.by_freq[k][c], |s, e| s + e[k]));
            let error = fit_error(p, &self.freqs, self.sf, self.den);
            if let Some(e) = errors.as_deref_mut() {
                e[c] = error;
            }
            if error < best_error {
                best_error = error;
                best = Some(c);
            }
        }
        best
    }

    /// Each grid point's distance from a linear phase, its phase added to the section's (`base`)
    /// and the placed all-passes' in the search's order: section, candidate, placed.
    #[cfg(test)]
    fn errors(&self, base: &[f64; 5], placed: &[[f64; 5]], out: &mut [f64; DP_CANDIDATES]) {
        let mut all = [0.0; DP_SLOTS];
        self.search(base, placed, Some(&mut all));
        out.copy_from_slice(&all[..DP_CANDIDATES]);
    }

    /// Fills `out` with all-pass coefficients (d1, d2) for the section `raw` of a band at
    /// `frequency`, each fitted with the ones before it in place.
    pub fn all_passes(&mut self, raw: &Raw, frequency: f32, sr: f64, out: &mut [(f64, f64)]) {
        self.prepare(frequency, sr);
        let section = normalize_biquad(raw);
        let base: [f64; 5] = std::array::from_fn(|k| stage_phase(&section, self.freqs[k], sr));
        let mut placed = [[0.0; 5]; MAX_STAGES];
        for (step, o) in out.iter_mut().enumerate().take(MAX_STAGES) {
            let best = self.search(&base, &placed[..step], None);
            *o = (0.0, 0.0);
            placed[step] = match best {
                Some(c) => {
                    *o = self.candidates[c];
                    self.phases[c]
                }
                None => std::array::from_fn(|k| all_pass_phase(0.0, 0.0, self.z[k])),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The search as first written, one grid point and one section at a time: the reference.
    /// Also returns every grid point's error. Its polar takes cos and sin from separate calls, as
    /// the plugin's build of it did (unit_phasor).
    fn reference_all_pass(raw: &Raw, frequency: f32, sr: f64, existing_d1: &[f64], existing_d2: &[f64]) -> ((f64, f64), Vec<f64>) {
        let section = normalize_biquad(raw);
        let (mut out_d1, mut out_d2) = (0.0, 0.0);
        let mut best_error = 1.0e300;
        let mut errors = Vec::new();
        let ap_phase = |d1: f64, d2: f64, w: f64| -> f64 {
            let z = unit_phasor(-w);
            ((real(d2) + z * d1 + z * z) / (real(1.0) + z * d1 + z * d2 * z)).arg()
        };
        for ri in 0..15 {
            let r = 0.1 + 0.06 * ri as f64;
            for ti in 0..9 {
                let theta = 0.15 + 0.0875 * ti as f64;
                let d1 = -2.0 * r * (theta * PI).cos();
                let d2 = r * r;
                let mut phases = [0.0; 5];
                let mut freqs = [0.0; 5];
                for k in 0..5 {
                    let ratio = 0.5 + (2.0 - 0.5) * k as f64 / 4.0;
                    let f = (frequency as f64 * ratio).clamp(1.0, sr * 0.49);
                    let w = 2.0 * PI * f / sr;
                    let mut phase = stage_phase(&section, f, sr) + ap_phase(d1, d2, w);
                    for (e1, e2) in existing_d1.iter().zip(existing_d2) {
                        phase += ap_phase(*e1, *e2, w);
                    }
                    phases[k] = phase;
                    freqs[k] = f;
                }
                for k in 1..5 {
                    while phases[k] - phases[k - 1] > PI {
                        phases[k] -= 2.0 * PI;
                    }
                    while phases[k] - phases[k - 1] < -PI {
                        phases[k] += 2.0 * PI;
                    }
                }
                let (mut sf, mut sp, mut sff, mut sfp) = (0.0, 0.0, 0.0, 0.0);
                for k in 0..5 {
                    sf += freqs[k];
                    sp += phases[k];
                    sff += freqs[k] * freqs[k];
                    sfp += freqs[k] * phases[k];
                }
                let den = 5.0 * sff - sf * sf;
                let slope = if den > 1.0e-12 { (5.0 * sfp - sf * sp) / den } else { 0.0 };
                let intercept = (sp - slope * sf) / 5.0;
                let mut error = 0.0;
                for k in 0..5 {
                    let dd = phases[k] - (slope * freqs[k] + intercept);
                    error += dd * dd;
                }
                errors.push(error);
                if error < best_error {
                    best_error = error;
                    out_d1 = d1;
                    out_d2 = d2;
                }
            }
        }
        ((out_d1, out_d2), errors)
    }

    #[test]
    fn digital_plus_grid_matches_the_reference_search_bit_for_bit() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut grid = DigitalPlusGrid::default();
        for case in 0..400 {
            let sr = [22050.0, 44100.0, 48000.0, 96000.0, 192000.0][case % 5];
            let ty = FilterType::from_index((next() * FILTER_TYPE_COUNT as f64) as i32);
            let frequency = clamp_frequency((10.0 * 2000f64.powf(next())) as f32, sr);
            // Repeated frequencies reuse the grid, as a dynamic band's redesigns do.
            let gains = if case % 3 == 0 { 4 } else { 1 };
            for _ in 0..gains {
                let gain = (next() * 48.0 - 24.0) as f32;
                let slope = if case % 2 == 0 { encode_slope_norm(next() as f32) } else { [6, 12, 24, 48][case % 4] };
                let d = design_band_t(ty, frequency, gain, (0.1 + 8.0 * next()) as f32, slope, sr);
                let mut raws = d.raw[..d.stage_count].to_vec();
                if case == 7 {
                    raws.push([f64::NAN, 0.0, 0.0, 1.0, 0.0, 0.0]);
                }
                for raw in &raws {
                    let mut got = [(0.0, 0.0); 4];
                    grid.all_passes(raw, d.frequency, sr, &mut got);
                    let section = normalize_biquad(raw);
                    let base: [f64; 5] = std::array::from_fn(|k| stage_phase(&section, grid.freqs[k], sr));
                    let (mut e1, mut e2, mut placed) = (Vec::new(), Vec::new(), Vec::new());
                    for g in got {
                        let (want, want_errors) = reference_all_pass(raw, d.frequency, sr, &e1, &e2);
                        let mut errors = [0.0; DP_CANDIDATES];
                        grid.errors(&base, &placed, &mut errors);
                        assert_eq!(errors.map(f64::to_bits).to_vec(), want_errors.iter().map(|e| e.to_bits()).collect::<Vec<_>>(), "{ty:?} {frequency} Hz at {sr}");
                        assert_eq!((g.0.to_bits(), g.1.to_bits()), (want.0.to_bits(), want.1.to_bits()), "{ty:?} {frequency} Hz at {sr}");
                        let c = grid.candidates.iter().position(|&(x, y)| x.to_bits() == want.0.to_bits() && y.to_bits() == want.1.to_bits());
                        placed.push(c.map(|c| grid.phases[c]).unwrap_or_else(|| std::array::from_fn(|k| all_pass_phase(0.0, 0.0, grid.z[k]))));
                        e1.push(want.0);
                        e2.push(want.1);
                    }
                }
            }
        }
    }

    /// `search` against the section-candidate-placed fold, `fit_error` and the first strictly
    /// smaller error, one grid point at a time: phases that send the unwrap loops several times
    /// round either way, signed zeros, NaN points, equal best errors on both vector lanes, grids
    /// where no point qualifies, and up to three placed all-passes.
    #[test]
    fn search_matches_the_scalar_fit_bit_for_bit() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut grid = DigitalPlusGrid::default();
        for case in 0..3000 {
            let sr = [44100.0, 48000.0, 96000.0][case % 3];
            grid.prepare(clamp_frequency((20.0 * 1000f64.powf(next())) as f32, sr), sr);
            let spread = [0.5, 2.0, 7.0, 20.0][case % 4] * PI;
            let mut value = |kind: usize| match kind {
                0 => 0.0,
                1 => -0.0,
                _ => (next() - 0.5) * spread,
            };
            let kind = case % 5;
            let base: [f64; 5] = std::array::from_fn(|_| value(kind));
            let placed: Vec<[f64; 5]> = (0..case % 4).map(|_| std::array::from_fn(|_| value(kind))).collect();
            for c in 0..DP_CANDIDATES {
                let line = (next() - 0.5) * 1.0e-3;
                for k in 0..5 {
                    grid.by_freq[k][c] = match kind {
                        // Near a line, then wrapped by whole turns: the loops undo it exactly or not.
                        0 => line * grid.freqs[k] + 2.0 * PI * ((next() * 7.0) as i32 - 3) as f64,
                        1 => -0.0,
                        _ => (next() - 0.5) * spread,
                    };
                }
                if next() < 0.02 {
                    grid.by_freq[(next() * 5.0) as usize][c] = f64::NAN;
                }
            }
            if case % 7 == 0 {
                // Equal points on both lanes: the lower index wins.
                let (a, b) = ((next() * 130.0) as usize, (next() * 130.0) as usize);
                for row in grid.by_freq.iter_mut() {
                    row[b] = row[a];
                    row[a + 3] = row[a];
                }
            }
            if case % 11 == 0 {
                for row in grid.by_freq.iter_mut() {
                    row[..DP_CANDIDATES].fill(f64::NAN);
                }
            }
            let (mut want, mut best_error) = (None, 1.0e300);
            let mut want_errors = [0.0; DP_CANDIDATES];
            for (c, e) in want_errors.iter_mut().enumerate() {
                let p = std::array::from_fn(|k| placed.iter().fold(base[k] + grid.by_freq[k][c], |s, e| s + e[k]));
                *e = fit_error(p, &grid.freqs, grid.sf, grid.den);
                if *e < best_error {
                    best_error = *e;
                    want = Some(c);
                }
            }
            let mut errors = [0.0; DP_SLOTS];
            assert_eq!(grid.search(&base, &placed, Some(&mut errors)), want, "case {case}");
            assert_eq!(errors[..DP_CANDIDATES].iter().map(|e| e.to_bits()).collect::<Vec<_>>(), want_errors.map(f64::to_bits).to_vec(), "case {case}");
            assert_eq!(grid.search(&base, &placed, None), want, "case {case}");
        }
    }
}
