//! Drawing helpers over the GoodLookin DRI scene, in the JUCE editor's terms (rectangles, paths,
//! justified text).

use super::theme::{self, lerp, Palette};
use goodlookindri_shell::text;
use openplugin::dri::goodlookindri::color::Color as C;
use openplugin::dri::goodlookindri::scene::{Point, Rect, Scene};

pub type R = (f32, f32, f32, f32);

pub fn rect(r: R) -> Rect {
    Rect::new(r.0, r.1, r.2, r.3)
}

pub fn inside(r: R, x: f32, y: f32) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

pub fn reduced(r: R, dx: f32, dy: f32) -> R {
    (r.0 + dx, r.1 + dy, (r.2 - 2.0 * dx).max(0.0), (r.3 - 2.0 * dy).max(0.0))
}

pub fn expanded(r: R, d: f32) -> R {
    reduced(r, -d, -d)
}

/// A rectangle cut from the left of `r`, which keeps the rest.
pub fn take_left(r: &mut R, w: f32) -> R {
    let w = w.min(r.2);
    let out = (r.0, r.1, w, r.3);
    r.0 += w;
    r.2 -= w;
    out
}
pub fn take_right(r: &mut R, w: f32) -> R {
    let w = w.min(r.2);
    r.2 -= w;
    (r.0 + r.2, r.1, w, r.3)
}
pub fn take_top(r: &mut R, h: f32) -> R {
    let h = h.min(r.3);
    let out = (r.0, r.1, r.2, h);
    r.1 += h;
    r.3 -= h;
    out
}
pub fn take_bottom(r: &mut R, h: f32) -> R {
    let h = h.min(r.3);
    r.3 -= h;
    (r.0, r.1 + r.3, r.2, h)
}
pub fn centred(r: R, w: f32, h: f32) -> R {
    (r.0 + (r.2 - w) * 0.5, r.1 + (r.3 - h) * 0.5, w, h)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Centre,
    Right,
}

pub fn text_width(s: &str, size: f32) -> f32 {
    text::width(s, size)
}

/// Text in a box, vertically centred, cut with an ellipsis when it does not fit.
pub fn text(s: &mut Scene, r: R, label: &str, size: f32, colour: C, align: Align) {
    if label.is_empty() {
        return;
    }
    let shown = if text::width(label, size) > r.2 + 0.5 { text::ellipsize(label, size, r.2) } else { label.to_string() };
    let w = text::width(&shown, size);
    let y = r.1 + r.3 * 0.5;
    match align {
        Align::Left => s.text(Point::new(r.0, y), shown, colour, size, false),
        Align::Centre => s.text(Point::new(r.0 + r.2 * 0.5, y), shown, colour, size, true),
        Align::Right => s.text(Point::new(r.0 + r.2 - w, y), shown, colour, size, false),
    }
}

/// `text`, drawn smaller (down to `min`) when it does not fit the box at `size`, and left out
/// where not even its ellipsis fits, so it never leaves the box.
pub fn fit_text(s: &mut Scene, r: R, label: &str, size: f32, min: f32, colour: C, align: Align) {
    let w = text::width(label, size);
    if w <= r.2 + 0.5 {
        return text(s, r, label, size, colour, align);
    }
    let fit = ((size * r.2 / w * 16.0).floor() / 16.0).max(min);
    if text::width(label, fit).min(text::width("...", fit)) <= r.2 + 0.5 {
        text(s, r, label, fit, colour, align);
    }
}

pub fn fill(s: &mut Scene, r: R, colour: C) {
    s.fill_rect(rect(r), colour, colour, true);
}

pub fn fill_round(s: &mut Scene, r: R, radius: f32, colour: C) {
    s.fill_round(rect(r), radius, colour, colour, true);
}

pub fn stroke_round(s: &mut Scene, r: R, radius: f32, colour: C, width: f32) {
    s.stroke_round(rect(r), radius, colour, width);
}

/// A filled round rect with its edge stroked inside its bounds, on whole points so a 1px edge is crisp.
pub fn plate(s: &mut Scene, r: R, radius: f32, fill: C, edge: C, width: f32) {
    let (x, y) = (r.0.round(), r.1.round());
    let r = reduced((x, y, (r.0 + r.2).round() - x, (r.1 + r.3).round() - y), width * 0.5, width * 0.5);
    fill_round(s, r, radius, fill);
    stroke_round(s, r, radius, edge, width);
}

pub fn line(s: &mut Scene, x0: f32, y0: f32, x1: f32, y1: f32, colour: C, width: f32) {
    s.line(Point::new(x0, y0), Point::new(x1, y1), colour, width);
}

pub fn hline(s: &mut Scene, y: f32, x0: f32, x1: f32, colour: C) {
    line(s, x0, y + 0.5, x1, y + 0.5, colour, 1.0);
}

pub fn vline(s: &mut Scene, x: f32, y0: f32, y1: f32, colour: C) {
    line(s, x + 0.5, y0, x + 0.5, y1, colour, 1.0);
}

pub fn ellipse(s: &mut Scene, r: R, colour: C) {
    s.fill_ellipse_solid(rect(r), colour);
}

pub fn stroke_ellipse(s: &mut Scene, r: R, colour: C, width: f32) {
    s.stroke_ellipse(rect(r), colour, width);
}

pub fn circle_r(cx: f32, cy: f32, r: f32) -> R {
    (cx - r, cy - r, 2.0 * r, 2.0 * r)
}

pub fn polyline(s: &mut Scene, pts: &[Point], colour: C, width: f32) {
    for pair in pts.windows(2) {
        line(s, pair[0].x, pair[0].y, pair[1].x, pair[1].y, colour, width);
    }
}

/// A path closed down to `base_y` and filled with a vertical gradient from `top` (at y = `y_top`)
/// to `bottom`.
pub fn fill_under(s: &mut Scene, pts: &[Point], base_y: f32, top: C, bottom: C) {
    if pts.len() < 2 {
        return;
    }
    let lo = pts.iter().fold(base_y, |v, p| v.min(p.y));
    let hi = pts.iter().fold(base_y, |v, p| v.max(p.y));
    let at = |y: f32| {
        lerp(
            top,
            bottom,
            ((y - lo) / (hi - lo).max(1.0e-3)).clamp(0.0, 1.0),
        )
    };
    for pair in pts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let local_lo = a.y.min(b.y).min(base_y);
        let local_hi = a.y.max(b.y).max(base_y);
        s.fill_poly(
            vec![a, b, Point::new(b.x, base_y), Point::new(a.x, base_y)],
            at(local_lo),
            at(local_hi),
        );
    }
}

/// A key on the top bar or the graph: a flat plate, edged in the theme's border colour.
pub fn key(s: &mut Scene, r: R, label: &str, on: bool, back: C, back_on: C, ink: C, ink_on: C) {
    let edge = if on { lerp(back_on, ink_on, 0.4) } else { theme::get().border_subtle };
    plate(s, r, 4.0, if on { back_on } else { back }, edge, 1.0);
    fit_text(s, reduced(r, 3.0, 0.0), label, 12.0, 9.0, if on { ink_on } else { ink }, Align::Centre);
}

/// A card (SectionPanel style): a flat plate in the theme's card colour.
pub fn panel(s: &mut Scene, p: &Palette, r: R) {
    plate(s, r, 6.0, p.surface_alt, p.border_subtle, 1.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use openplugin::dri::goodlookindri::scene::Cmd;

    #[test]
    fn plot_helpers_bound_each_segment_and_keep_the_full_gradient() {
        let pts = [
            Point::new(0.0, 10.0),
            Point::new(10.0, 30.0),
            Point::new(20.0, 20.0),
        ];
        let mut s = Scene::new();
        polyline(&mut s, &pts, C(0xffffffff), 1.0);
        assert_eq!(
            s.cmds
                .iter()
                .filter(|c| matches!(c, Cmd::Line { .. }))
                .count(),
            2
        );

        let mut s = Scene::new();
        let (top, bottom) = (C(0xff00_0000), C(0xffff_ffff));
        fill_under(&mut s, &pts, 40.0, top, bottom);
        let fills: Vec<_> = s
            .cmds
            .iter()
            .filter_map(|c| match c {
                Cmd::FillPoly {
                    pts, top, bottom, ..
                } => Some((pts, top, bottom)),
                _ => None,
            })
            .collect();
        assert_eq!(fills.len(), 2);
        assert!(fills.iter().all(|(p, ..)| p.len() == 4));
        assert_eq!(*fills[0].1, lerp(top, bottom, 0.0));
        assert_eq!(*fills[0].2, lerp(top, bottom, 1.0));
        assert_eq!(*fills[1].1, lerp(top, bottom, 1.0 / 3.0));
        assert_eq!(*fills[1].2, lerp(top, bottom, 1.0));
    }
}
