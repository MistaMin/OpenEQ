//! Value text as the JUCE editor printed it (port of Source/UI/ValueFormat.h). The parsers keep the
//! JUCE build's rules, including how a bare number is read.

/// juce::String (x, places): fixed decimals.
fn fixed(x: f32, places: usize) -> String {
    format!("{x:.places$}")
}

/// juce::roundToInt.
pub fn round_to_int(x: f32) -> i32 {
    (x + 0.5).floor() as i32
}

pub fn frequency(hz: f32) -> String {
    if hz < 1000.0 {
        return round_to_int(hz).to_string();
    }
    format!("{}k", fixed(hz / 1000.0, 1))
}

pub fn gain_db(db: f32) -> String {
    let sign = if db > 0.01 { "+" } else { "" };
    let body = fixed(db, 1);
    format!("{sign}{}", if body == "-0.0" { "0.0" } else { &body })
}

pub fn q_factor(q: f32) -> String {
    if q >= 100.0 {
        round_to_int(q).to_string()
    } else if q >= 10.0 {
        fixed(q, 1)
    } else {
        fixed(q, 2)
    }
}

pub fn side_db(db: f32) -> String {
    if db <= -99.9 {
        "-inf".into()
    } else {
        format!("{} dB", gain_db(db))
    }
}

pub fn pan(percent: f32) -> String {
    let amount = round_to_int(percent.abs());
    if amount == 0 {
        return "C".into();
    }
    format!("{}{amount}", if percent < 0.0 { "L" } else { "R" })
}

pub fn note_name(hz: f32) -> String {
    if !(hz > 0.0) {
        return String::new();
    }
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    let midi = round_to_int(69.0 + 12.0 * (hz / 440.0).log2());
    let octave = midi / 12 - 1;
    format!("{}{octave}", NAMES[midi.rem_euclid(12) as usize])
}

pub fn frequency_with_note(hz: f32) -> String {
    let n = note_name(hz);
    if n.is_empty() {
        format!("{} Hz", frequency(hz))
    } else {
        format!("{} Hz  {n}", frequency(hz))
    }
}

pub fn percent(v: f32) -> String {
    format!("{}%", round_to_int(v))
}

pub fn ratio(percent: f32) -> String {
    let s = percent / 100.0;
    if s <= 0.01 {
        return "1:1".into();
    }
    if (0.98..=1.02).contains(&s) {
        return "inf:1".into();
    }
    if s > 1.02 {
        return format!("{}:1", fixed(s, 1));
    }
    let r = 1.0 / (1.0 - s);
    if r >= 20.0 {
        format!("{}:1", round_to_int(r))
    } else if r >= 10.0 {
        format!("{}:1", fixed(r, 0))
    } else {
        format!("{}:1", fixed(r, 1))
    }
}

pub fn slope_label_db(slope_norm: f32) -> f32 {
    let s = slope_norm.clamp(0.0, 1.0);
    if s <= 0.5 {
        12.0 + 24.0 * s
    } else if s <= 0.75 {
        24.0 + 96.0 * (s - 0.5)
    } else {
        48.0 + 192.0 * (s - 0.75)
    }
}

pub fn slope(slope_norm: f32) -> String {
    format!("{} dB/oct", fixed(slope_label_db(slope_norm), 1))
}

pub fn slope_norm_for_label_db(db: f32) -> f32 {
    let d = db.clamp(12.0, 96.0);
    if d <= 24.0 {
        (d - 12.0) / 24.0
    } else if d <= 48.0 {
        0.5 + (d - 24.0) / 96.0
    } else {
        0.75 + (d - 48.0) / 192.0
    }
}

pub fn time_ms(ms: f32) -> String {
    if ms >= 1000.0 {
        format!("{} s", fixed(ms / 1000.0, 2))
    } else if ms < 1.0 {
        "<1 ms".into()
    } else {
        format!("{} ms", round_to_int(ms))
    }
}

/// juce::String::getFloatValue: the leading number, 0 when there is none.
pub fn float_value(s: &str) -> f32 {
    let t = s.trim_start();
    let mut end = 0;
    let b = t.as_bytes();
    if end < b.len() && (b[end] == b'+' || b[end] == b'-') {
        end += 1;
    }
    while end < b.len() && (b[end].is_ascii_digit() || b[end] == b'.') {
        end += 1;
    }
    if end < b.len() && (b[end] == b'e' || b[end] == b'E') {
        let mut e = end + 1;
        if e < b.len() && (b[e] == b'+' || b[e] == b'-') {
            e += 1;
        }
        if e < b.len() && b[e].is_ascii_digit() {
            while e < b.len() && b[e].is_ascii_digit() {
                e += 1;
            }
            end = e;
        }
    }
    t[..end].parse::<f32>().unwrap_or(0.0)
}

pub fn parse_frequency(text: &str) -> Option<f32> {
    let mut t = text.trim().to_lowercase();
    if t.ends_with("hz") {
        t = t[..t.len() - 2].trim().to_string();
    }
    if let Some(k) = t.strip_suffix('k') {
        let hz = float_value(k.trim()) * 1000.0;
        return (hz > 0.0).then_some(hz);
    }
    let chars: Vec<char> = t.chars().collect();
    if (2..=4).contains(&chars.len()) && chars[0].is_alphabetic() {
        let letter = chars[0].to_ascii_uppercase();
        let (accidental, oi) = match chars[1] {
            '#' => (1, 2),
            'b' => (-1, 2),
            _ => (0, 1),
        };
        let rest: String = chars[oi..].iter().collect();
        let octave = float_value(&rest) as i32;
        const SEMIS: [i32; 7] = [9, 11, 0, 2, 4, 5, 7];
        let li = letter as i32 - 'A' as i32;
        if (0..7).contains(&li) && rest.chars().all(|c| c.is_ascii_digit() || c == '-') {
            let midi = (octave + 1) * 12 + SEMIS[li as usize] + accidental;
            let hz = 440.0 * 2f32.powf((midi - 69) as f32 / 12.0);
            return (hz > 0.0).then_some(hz);
        }
    }
    let hz = float_value(&t);
    (hz > 0.0).then_some(hz)
}

pub fn parse_gain_db(text: &str) -> Option<f32> {
    let mut t = text.trim().to_lowercase();
    if t.ends_with("db") {
        t = t[..t.len() - 2].trim().to_string();
    }
    if t.is_empty() {
        return None;
    }
    Some(float_value(&t))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn texts_match_the_juce_editor() {
        assert_eq!(frequency(999.6), "1000");
        assert_eq!(frequency(1234.0), "1.2k");
        assert_eq!(gain_db(3.0), "+3.0");
        assert_eq!(gain_db(-0.004), "0.0");
        assert_eq!(gain_db(-0.02), "0.0");
        assert_eq!(q_factor(1.0), "1.00");
        assert_eq!(pan(-40.0), "L40");
        assert_eq!(note_name(440.0), "A4");
        assert_eq!(ratio(100.0), "inf:1");
        assert_eq!(ratio(50.0), "2.0:1");
        assert_eq!(parse_frequency("A4"), Some(440.0));
        assert_eq!(parse_frequency("2.5k"), Some(2500.0));
        assert_eq!(slope(0.5), "24.0 dB/oct");
    }
}
