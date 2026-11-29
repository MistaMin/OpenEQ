use openeq::dsp::{analog::AnalogCascade, filter_design::*};
fn main() { let mut a = AnalogCascade::default(); design_analog(Shape::LowShelf, 3333.0, 0.96, 1.0, 0.5, &mut a);
 for s in &a.sections[..a.count] { println!("{:?} {:?} {:?} / {:?} {:?} {:?}", s.b0, s.b1, s.b2, s.a0, s.a1, s.a2); } }
