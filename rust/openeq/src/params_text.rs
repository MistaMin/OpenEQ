//! Host value text as the JUCE build printed it: a float shows as many decimals as its interval has
//! (seven when the range has no interval).

pub fn fmt0(v: f32) -> String { format!("{v:.0}") }
pub fn fmt1(v: f32) -> String { format!("{v:.1}") }
pub fn fmt2(v: f32) -> String { format!("{v:.2}") }
pub fn fmt3(v: f32) -> String { format!("{v:.3}") }
pub fn fmt4(v: f32) -> String { format!("{v:.4}") }
pub fn fmt7(v: f32) -> String { format!("{v:.7}") }

pub fn parse_num(text: &str) -> Option<f32> {
    let t = text.trim();
    let end = t.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E')).unwrap_or(t.len());
    t[..end].parse::<f32>().ok().filter(|v| v.is_finite())
}
