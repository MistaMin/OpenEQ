//! std::complex<double> as the JUCE build's standard library (libc++) computes it. The filter design
//! pairs poles and zeros by frequency, and with equal frequencies the tie falls on the last bit, so
//! the port follows libc++ exactly: sqrt and exp through polar, division with logb scaling,
//! pow as exp(y log x).

use std::ops::{Add, AddAssign, Div, Mul, MulAssign, Neg, Sub, SubAssign};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct C {
    pub re: f64,
    pub im: f64,
}

pub const fn c(re: f64, im: f64) -> C {
    C { re, im }
}
pub const fn real(re: f64) -> C {
    C { re, im: 0.0 }
}

/// std::norm: squared magnitude.
pub fn norm(z: C) -> f64 {
    z.re * z.re + z.im * z.im
}

/// std::polar.
pub fn polar(rho: f64, theta: f64) -> C {
    if rho.is_nan() || rho.is_sign_negative() {
        return c(f64::NAN, f64::NAN);
    }
    if theta.is_nan() {
        return if rho.is_infinite() { c(rho, theta) } else { c(theta, theta) };
    }
    if theta.is_infinite() {
        return if rho.is_infinite() { c(rho, f64::NAN) } else { c(f64::NAN, f64::NAN) };
    }
    let mut x = rho * theta.cos();
    if x.is_nan() {
        x = 0.0;
    }
    let mut y = rho * theta.sin();
    if y.is_nan() {
        y = 0.0;
    }
    c(x, y)
}

impl C {
    /// std::abs.
    pub fn norm(self) -> f64 {
        self.re.hypot(self.im)
    }
    pub fn arg(self) -> f64 {
        self.im.atan2(self.re)
    }
    pub fn conj(self) -> C {
        c(self.re, -self.im)
    }
    pub fn sqrt(self) -> C {
        if self.im.is_infinite() {
            return c(f64::INFINITY, self.im);
        }
        if self.re.is_infinite() {
            if self.re > 0.0 {
                return c(self.re, if self.im.is_nan() { self.im } else { 0f64.copysign(self.im) });
            }
            return c(if self.im.is_nan() { self.im } else { 0.0 }, self.re.copysign(self.im));
        }
        polar(self.norm().sqrt(), self.arg() / 2.0)
    }
    pub fn exp(self) -> C {
        let i = self.im;
        if i == 0.0 {
            return c(self.re.exp(), 0f64.copysign(self.im));
        }
        let e = self.re.exp();
        c(e * i.cos(), e * i.sin())
    }
    pub fn ln(self) -> C {
        c(self.norm().ln(), self.arg())
    }
    /// std::pow(complex, double).
    pub fn powf(self, y: f64) -> C {
        (real(y) * self.ln()).exp()
    }
}

impl Add for C {
    type Output = C;
    fn add(self, o: C) -> C {
        c(self.re + o.re, self.im + o.im)
    }
}
impl Add<f64> for C {
    type Output = C;
    fn add(self, o: f64) -> C {
        c(self.re + o, self.im)
    }
}
impl Sub for C {
    type Output = C;
    fn sub(self, o: C) -> C {
        c(self.re - o.re, self.im - o.im)
    }
}
impl Sub<f64> for C {
    type Output = C;
    fn sub(self, o: f64) -> C {
        c(self.re - o, self.im)
    }
}
impl Neg for C {
    type Output = C;
    fn neg(self) -> C {
        c(-self.re, -self.im)
    }
}
impl Mul for C {
    type Output = C;
    fn mul(self, o: C) -> C {
        let (a, b, cc, d) = (self.re, self.im, o.re, o.im);
        let (ac, bd, ad, bc) = (a * cc, b * d, a * d, b * cc);
        let x = ac - bd;
        let y = ad + bc;
        if x.is_nan() && y.is_nan() {
            return mul_recover(a, b, cc, d, ac, bd, ad, bc);
        }
        c(x, y)
    }
}
impl Mul<f64> for C {
    type Output = C;
    fn mul(self, o: f64) -> C {
        c(self.re * o, self.im * o)
    }
}
impl Div for C {
    type Output = C;
    fn div(self, o: C) -> C {
        let (a, b) = (self.re, self.im);
        let (mut cc, mut d) = (o.re, o.im);
        let mut ilogbw = 0i32;
        let logbw = logb(cc.abs().max(d.abs()));
        if logbw.is_finite() {
            ilogbw = logbw as i32;
            cc = scalbn(cc, -ilogbw);
            d = scalbn(d, -ilogbw);
        }
        let denom = cc * cc + d * d;
        let mut x = scalbn((a * cc + b * d) / denom, -ilogbw);
        let mut y = scalbn((b * cc - a * d) / denom, -ilogbw);
        if x.is_nan() && y.is_nan() {
            if denom == 0.0 && (!a.is_nan() || !b.is_nan()) {
                x = f64::INFINITY.copysign(cc) * a;
                y = f64::INFINITY.copysign(cc) * b;
            } else if (a.is_infinite() || b.is_infinite()) && cc.is_finite() && d.is_finite() {
                let a2 = (if a.is_infinite() { 1.0f64 } else { 0.0 }).copysign(a);
                let b2 = (if b.is_infinite() { 1.0f64 } else { 0.0 }).copysign(b);
                x = f64::INFINITY * (a2 * cc + b2 * d);
                y = f64::INFINITY * (b2 * cc - a2 * d);
            } else if logbw.is_infinite() && logbw > 0.0 && a.is_finite() && b.is_finite() {
                let c2 = (if cc.is_infinite() { 1.0f64 } else { 0.0 }).copysign(cc);
                let d2 = (if d.is_infinite() { 1.0f64 } else { 0.0 }).copysign(d);
                x = 0.0 * (a * c2 + b * d2);
                y = 0.0 * (b * c2 - a * d2);
            }
        }
        c(x, y)
    }
}
impl Div<f64> for C {
    type Output = C;
    fn div(self, o: f64) -> C {
        c(self.re / o, self.im / o)
    }
}
impl AddAssign for C {
    fn add_assign(&mut self, o: C) {
        *self = *self + o;
    }
}
impl SubAssign for C {
    fn sub_assign(&mut self, o: C) {
        *self = *self - o;
    }
}
impl MulAssign for C {
    fn mul_assign(&mut self, o: C) {
        *self = *self * o;
    }
}
impl MulAssign<f64> for C {
    fn mul_assign(&mut self, o: f64) {
        *self = *self * o;
    }
}

#[allow(clippy::too_many_arguments)]
#[cold]
fn mul_recover(mut a: f64, mut b: f64, mut cc: f64, mut d: f64, ac: f64, bd: f64, ad: f64, bc: f64) -> C {
    let mut recalc = false;
    let inf = |v: f64| if v.is_infinite() { 1.0f64 } else { 0.0 };
    if a.is_infinite() || b.is_infinite() {
        a = inf(a).copysign(a);
        b = inf(b).copysign(b);
        if cc.is_nan() {
            cc = 0f64.copysign(cc);
        }
        if d.is_nan() {
            d = 0f64.copysign(d);
        }
        recalc = true;
    }
    if cc.is_infinite() || d.is_infinite() {
        cc = inf(cc).copysign(cc);
        d = inf(d).copysign(d);
        if a.is_nan() {
            a = 0f64.copysign(a);
        }
        if b.is_nan() {
            b = 0f64.copysign(b);
        }
        recalc = true;
    }
    if !recalc && (ac.is_infinite() || bd.is_infinite() || ad.is_infinite() || bc.is_infinite()) {
        if a.is_nan() {
            a = 0f64.copysign(a);
        }
        if b.is_nan() {
            b = 0f64.copysign(b);
        }
        if cc.is_nan() {
            cc = 0f64.copysign(cc);
        }
        if d.is_nan() {
            d = 0f64.copysign(d);
        }
        recalc = true;
    }
    if recalc {
        return c(f64::INFINITY * (a * cc - b * d), f64::INFINITY * (a * d + b * cc));
    }
    c(ac - bd, ad + bc)
}

/// C logb: the unbiased exponent as a float.
fn logb(x: f64) -> f64 {
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if !x.is_finite() {
        return x.abs();
    }
    let bits = x.abs().to_bits();
    let exp = ((bits >> 52) & 0x7ff) as i64;
    if exp == 0 {
        // subnormal
        let m = bits & ((1u64 << 52) - 1);
        return (-1022 - (m.leading_zeros() as i64 - 12) - 1) as f64;
    }
    (exp - 1023) as f64
}

/// C scalbn: x * 2^n, exact.
fn scalbn(x: f64, n: i32) -> f64 {
    let mut y = x;
    let mut n = n;
    while n > 1023 {
        y *= f64::from_bits(0x7fe0_0000_0000_0000); // 2^1023
        n -= 1023;
    }
    while n < -1022 {
        y *= f64::from_bits(0x0010_0000_0000_0000) * f64::from_bits(0x4340_0000_0000_0000); // 2^-1022 * 2^53
        n += 1022 - 53;
    }
    y * f64::from_bits(((0x3ff + n as i64) as u64) << 52)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn division_and_sqrt_are_those_of_the_c_library() {
        let q = c(3.0, -4.0) / c(1.0e300, 2.0e299);
        assert!(q.re.is_finite() && q.re != 0.0);
        let s = real(-4.0).sqrt();
        assert!((s.im - 2.0).abs() < 1e-15 && s.re.abs() < 1e-15);
        assert_eq!(scalbn(3.0, 4), 48.0);
        assert_eq!(logb(48.0), 5.0);
        assert_eq!(logb(0.75), -1.0);
    }
}
