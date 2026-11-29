//! Shared analogue-domain types (port of Source/AnalogModel.h). Section, with s in rad/s:
//! H(s) = (b2 s^2 + b1 s + b0) / (a2 s^2 + a1 s + a0).

pub const MAX_SECTIONS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnalogSection {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a0: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Default for AnalogSection {
    fn default() -> Self {
        Self { b0: 1.0, b1: 0.0, b2: 0.0, a0: 1.0, a1: 0.0, a2: 0.0 }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct AnalogCascade {
    pub sections: [AnalogSection; MAX_SECTIONS],
    pub count: usize,
    /// Overall linear gain applied to the cascade.
    pub gain: f64,
}

impl Default for AnalogCascade {
    fn default() -> Self {
        Self { sections: [AnalogSection::default(); MAX_SECTIONS], count: 0, gain: 1.0 }
    }
}
