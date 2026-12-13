//! Popup menus drawn inside the editor (the JUCE build used juce::PopupMenu): items with ticks,
//! disabled items, separators, section headers and cascading submenus.

use super::gfx::{self, Align, R};
use super::theme::{self, alpha, Palette};
use openplugin::dri::goodlookindri::color::Color as C;
use openplugin::dri::goodlookindri::scene::{Point, Scene};

#[derive(Clone, Debug)]
pub enum Item {
    Action { id: i32, label: String, ticked: bool, enabled: bool },
    Sub { label: String, menu: Menu, enabled: bool },
    Separator,
    Header(String),
}

#[derive(Clone, Debug, Default)]
pub struct Menu {
    pub items: Vec<Item>,
}

impl Menu {
    pub fn item(&mut self, id: i32, label: impl Into<String>) -> &mut Self {
        self.items.push(Item::Action { id, label: label.into(), ticked: false, enabled: true });
        self
    }
    pub fn item_full(&mut self, id: i32, label: impl Into<String>, enabled: bool, ticked: bool) -> &mut Self {
        self.items.push(Item::Action { id, label: label.into(), ticked, enabled });
        self
    }
    pub fn sub(&mut self, label: impl Into<String>, menu: Menu) -> &mut Self {
        self.items.push(Item::Sub { label: label.into(), menu, enabled: true });
        self
    }
    pub fn sub_enabled(&mut self, label: impl Into<String>, menu: Menu, enabled: bool) -> &mut Self {
        self.items.push(Item::Sub { label: label.into(), menu, enabled });
        self
    }
    pub fn separator(&mut self) -> &mut Self {
        if !matches!(self.items.last(), None | Some(Item::Separator)) {
            self.items.push(Item::Separator);
        }
        self
    }
    pub fn header(&mut self, label: impl Into<String>) -> &mut Self {
        self.items.push(Item::Header(label.into()));
        self
    }
}

const ROW: f32 = 24.0;
const SEP: f32 = 9.0;
const FONT: f32 = 12.0;

fn item_h(i: &Item) -> f32 {
    match i {
        Item::Separator => SEP,
        _ => ROW,
    }
}

struct Level {
    menu: Menu,
    rect: R,
    hover: Option<usize>,
}

/// An open menu: the root and the submenus opened from it.
pub struct Open {
    levels: Vec<Level>,
    bounds: R,
    /// What the menu belongs to (the editor's own number).
    pub tag: i32,
}

fn layout(menu: &Menu, x: f32, y: f32, bounds: R) -> R {
    let w = menu
        .items
        .iter()
        .map(|i| match i {
            Item::Action { label, .. } | Item::Sub { label, .. } | Item::Header(label) => gfx::text_width(label, FONT) + 56.0,
            Item::Separator => 0.0,
        })
        .fold(140.0f32, f32::max);
    let h: f32 = menu.items.iter().map(item_h).sum::<f32>() + 8.0;
    let x = x.min(bounds.0 + bounds.2 - w - 2.0).max(bounds.0 + 2.0);
    let y = if y + h > bounds.1 + bounds.3 { (bounds.1 + bounds.3 - h - 2.0).max(bounds.1 + 2.0) } else { y };
    (x, y, w, h.min(bounds.3 - 4.0))
}

fn draw_row(s: &mut Scene, p: &Palette, row: R, label: &str, ticked: bool, enabled: bool, sub: bool, hover: bool) {
    let h = row.3;
    let hot = hover && enabled;
    if hot {
        gfx::fill_round(s, row, 4.0, p.menu_hover);
    }
    let ink = if !enabled {
        p.menu_dim
    } else if hot {
        C(0xffffffff)
    } else {
        p.menu_text
    };
    if ticked {
        gfx::text(s, (row.0 + 6.0, row.1, 14.0, h), "\u{2713}", FONT, ink, Align::Left);
    }
    gfx::text(s, (row.0 + 24.0, row.1, row.2 - 44.0, h), label, FONT, ink, Align::Left);
    if sub {
        let (cx, cy) = (row.0 + row.2 - 12.0, row.1 + h * 0.5);
        s.fill_poly(vec![Point::new(cx - 2.5, cy - 4.0), Point::new(cx + 3.0, cy), Point::new(cx - 2.5, cy + 4.0)], ink, ink);
    }
}

impl Open {
    pub fn new(menu: Menu, x: f32, y: f32, bounds: R, tag: i32) -> Self {
        let rect = layout(&menu, x, y, bounds);
        Self { levels: vec![Level { menu, rect, hover: None }], bounds, tag }
    }

    fn row_at(level: &Level, x: f32, y: f32) -> Option<usize> {
        if !gfx::inside(level.rect, x, y) {
            return None;
        }
        let mut top = level.rect.1 + 4.0;
        for (i, it) in level.menu.items.iter().enumerate() {
            let h = item_h(it);
            if y >= top && y < top + h {
                return Some(i);
            }
            top += h;
        }
        None
    }

    fn row_top(level: &Level, idx: usize) -> f32 {
        level.rect.1 + 4.0 + level.menu.items[..idx].iter().map(item_h).sum::<f32>()
    }

    pub fn mouse_move(&mut self, x: f32, y: f32) {
        // The deepest level under the pointer wins; levels deeper than it close.
        for d in (0..self.levels.len()).rev() {
            if let Some(i) = Self::row_at(&self.levels[d], x, y) {
                self.levels.truncate(d + 1);
                self.levels[d].hover = Some(i);
                if let Item::Sub { menu, enabled: true, .. } = &self.levels[d].menu.items[i] {
                    let lv = &self.levels[d];
                    let rect = layout(menu, lv.rect.0 + lv.rect.2 - 2.0, Self::row_top(lv, i) - 4.0, self.bounds);
                    let rect = if rect.0 < lv.rect.0 + lv.rect.2 - 4.0 { layout(menu, lv.rect.0 - rect.2 + 2.0, Self::row_top(lv, i) - 4.0, self.bounds) } else { rect };
                    self.levels.push(Level { menu: menu.clone(), rect, hover: None });
                }
                return;
            }
        }
    }

    /// A click: `Some(Some(id))` chose an item, `Some(None)` closed the menu, `None` kept it open.
    pub fn click(&mut self, x: f32, y: f32) -> Option<Option<i32>> {
        for d in (0..self.levels.len()).rev() {
            if let Some(i) = Self::row_at(&self.levels[d], x, y) {
                return match &self.levels[d].menu.items[i] {
                    Item::Action { id, enabled: true, .. } => Some(Some(*id)),
                    Item::Sub { .. } => {
                        self.mouse_move(x, y);
                        None
                    }
                    _ => None,
                };
            }
        }
        Some(None)
    }

    pub fn paint(&self, s: &mut Scene) {
        let p = theme::get();
        for lv in &self.levels {
            let r = lv.rect;
            s.shadow_round(gfx::rect((r.0, r.1 + 3.0, r.2, r.3)), 6.0, 10.0, alpha(C(0xff000000), if p.light { 0.18 } else { 0.4 }));
            gfx::plate(s, r, 6.0, p.menu_bg, p.menu_border, 1.0);
            let mut top = r.1 + 4.0;
            for (i, it) in lv.menu.items.iter().enumerate() {
                let h = item_h(it);
                let row = (r.0 + 4.0, top, r.2 - 8.0, h);
                match it {
                    Item::Separator => gfx::hline(s, (top + h * 0.5).floor(), r.0 + 8.0, r.0 + r.2 - 8.0, p.menu_border),
                    Item::Header(label) => gfx::text(s, (row.0 + 8.0, row.1, row.2 - 16.0, h), label, 11.0, p.menu_dim, Align::Left),
                    Item::Action { label, ticked, enabled, .. } => draw_row(s, &p, row, label, *ticked, *enabled, false, lv.hover == Some(i)),
                    Item::Sub { label, enabled, .. } => draw_row(s, &p, row, label, false, *enabled, true, lv.hover == Some(i)),
                }
                top += h;
            }
        }
    }
}
