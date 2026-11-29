use openeq::dsp::filter_design::*;
fn main() {
    let shapes = [Shape::LowShelf, Shape::HighShelf, Shape::Notch, Shape::BandPass];
    for (si, sh) in shapes.iter().enumerate() { for f in [60.0, 117.0, 400.0, 1000.0, 3333.0] { for g in [-7.0, -0.37, 0.96, 6.0] { for sl in [0.2, 0.5, 0.62, 0.9] {
        let mut o = [Biquad::default(); 16];
        let n = design(*sh, 48000.0, f, g, 1.0, sl, &mut o);
        print!("{si} {f} {g} {sl} {n}"); for s in &o[..n] { print!(" {:e} {:e} {:e} {:e} {:e}", s.b0, s.b1, s.b2, s.a1, s.a2); } println!();
    }}}}
}
