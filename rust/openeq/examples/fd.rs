use openeq::dsp::analog::AnalogCascade;
use openeq::dsp::filter_design::*;
fn main() {
    for (sh, g, q, sl) in [(Shape::Notch, 0.0, 1.0, 0.2), (Shape::BandPass, 0.0, 1.0, 0.2), (Shape::LowShelf, -7.0, 1.0, 0.62), (Shape::LowShelf, 6.0, 2.0, 0.5)] {
        let mut a = AnalogCascade::default();
        design_analog(sh, 400.0, g, q, sl, &mut a);
        println!("analog count {} gain {:.17}", a.count, a.gain);
        for s in &a.sections[..a.count] { println!(" a {:.17} {:.17} {:.17} / {:.17} {:.17} {:.17}", s.b0, s.b1, s.b2, s.a0, s.a1, s.a2); }
        let mut o = [Biquad::default(); 16];
        let n = design(sh, 48000.0, 400.0, g, q, sl, &mut o);
        for s in &o[..n] { println!(" d {:.17} {:.17} {:.17} {:.17} {:.17}", s.b0, s.b1, s.b2, s.a1, s.a2); }
    }
}
