use openeq::dsp::filter_design::*;
fn main() {
    for k in 1..=60 { let g = 0.1 * (k * k) as f64 / 60.0;
        let mut o = [Biquad::default(); 16];
        let n = design(Shape::LowShelf, 48000.0, 60.0, g, 1.0, 0.5, &mut o);
        print!("{n}"); for s in &o[..n] { print!(" {} {} {} {} {}", s.b0, s.b1, s.b2, s.a1, s.a2); } println!(); }
}
