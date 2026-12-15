use super::*;
use crate::{flow::swatch, view::CardTool};

impl Scene<'_> {
    pub(super) fn history_card(&mut self, i: usize, r: Rect, row: &yuoclip::model::Row) {
        let (v, d, c) = (self.v, self.d, self.c);
        let quick = v.quick();
        let Rect(x, y, end, bottom) = r;
        let clip = |a: Rect| Rect(a.0, a.1.max(v.row_top()), a.2, a.3.min(v.bottom()));
        self.hit(clip(r), Row(i));
        let active = v.list.selected.contains_key(&i);
        let hot = matches!(v.hover, Row(n) | Card(n,_) if i == n);
        let tools = hot && self.cfg.hover_actions && !v.list.searching;
        let accent = type_color(c, row.kind);
        let edge = if active {
            c.accent
        } else if hot {
            mix(c.line, c.accent, 0.5)
        } else {
            c.line
        };
        let bg = if active {
            c.selected
        } else if hot {
            c.hover
        } else {
            c.panel
        };
        d.fill(r, edge, 8);
        let inset = if active { 2 } else { 1 };
        d.fill(r.pad(inset, inset), bg, 8 - inset);
        let numbered = quick && i < 9;
        let image = row.kind == Kind::Image;
        let left = x + if numbered { 32 } else { 12 };
        let right = end - if row.pinned && quick { 26 } else { 10 };
        if image {
            if let Some(Some(frame)) = self.thumbs.get(&row.id) {
                d.thumbnail(r.pad(3, 3), frame, self.scaled.entry(row.id).or_default());
            } else if let Some(std::option::Option::None) = self.thumbs.get(&row.id) {
                d.text(r.pad(12, 4), &row.title, Small, c.muted, DT_CENTER);
            } else {
                d.icon(r, glyph(row.kind), accent);
            }
            if row.image.is_some_and(|info| info.gif) {
                let tag = Rect(x + 7, bottom - 26, x + 39, bottom - 7);
                d.fill(tag, 0x242424, 4);
                d.text(tag, "GIF", Small, 0xffffff, DT_CENTER);
            }
        } else {
            let top = y + if quick { 10 } else { 8 };
            let base = bottom - if quick { 8 } else { 26 };
            if let Some(rgb) = swatch(&row.title) {
                let rect = Rect(left, top, left + 22, top + 22);
                d.fill(rect, c.line, 5);
                d.fill(rect.pad(1, 1), rgb, 4);
                d.text(
                    Rect(left + 29, top, right, top + 22),
                    &row.title,
                    if quick { Small } else { Bold },
                    c.fg,
                    0,
                );
            } else {
                if !numbered {
                    d.fill(
                        Rect(x + 4, y + 10, x + 7, bottom - 10),
                        mix(bg, accent, 0.75),
                        2,
                    );
                }
                let body = Rect(left, top, right, base);
                let face = if quick { Small } else { Regular };
                let ink = if row.kind == Kind::Link { accent } else { c.fg };
                if body.height() <= 24 {
                    d.text(body, &row.title, face, ink, 0);
                } else {
                    d.paragraph(body, &row.title, face, ink);
                }
            }
            if !quick {
                let meta = |a, b| Rect(a, bottom - 26, b, bottom - 4);
                d.symbol(meta(x + 11, x + 27), glyph(row.kind), accent, Tiny);
                let mut stop = end - 10;
                if !tools {
                    let t = time_label(row.created);
                    d.text(
                        meta(stop - 78, stop),
                        t.get(..12).unwrap_or(&t),
                        Small,
                        c.muted,
                        DT_RIGHT,
                    );
                    stop -= 82;
                    if row.pinned {
                        stop -= 21;
                    }
                } else {
                    stop -= 86;
                }
                let label = if row.source.is_empty() {
                    row.kind.label()
                } else {
                    row.source.trim_end_matches(".exe")
                };
                d.text(meta(x + 31, stop), label, Small, c.muted, 0);
            }
        }
        if numbered {
            let tag = Rect(x + 7, y + 8, x + 26, y + 27);
            let ink = if active { c.on_accent() } else { c.accent };
            d.fill(
                tag,
                if active {
                    c.accent
                } else {
                    mix(c.panel, c.accent, 0.1)
                },
                5,
            );
            d.text(tag, &(i + 1).to_string(), Small, ink, DT_CENTER);
        }
        if row.pinned && !tools {
            let tag = if image || quick {
                Rect(end - 26, y + 7, end - 6, y + 27)
            } else {
                Rect(end - 109, bottom - 26, end - 89, bottom - 4)
            };
            if image {
                d.fill(tag, c.panel, 5);
            }
            d.symbol(tag, 0xe718, c.accent, Tiny);
        }
        if tools {
            let y = (bottom - 31).min(v.bottom() - 30).max(y + 4);
            let bar = Rect(end - 91, y, end - 5, y + 27);
            d.fill(bar, c.line, 6);
            d.fill(bar.pad(1, 1), c.panel, 5);
            for (n, (tool, g)) in [
                (CardTool::Copy, 0xe8c8),
                (CardTool::Pin, if row.pinned { 0xe77a } else { 0xe718 }),
                (CardTool::Delete, 0xe74d),
            ]
            .into_iter()
            .enumerate()
            {
                let x = bar.0 + 2 + n as i32 * 28;
                let btn = Rect(x, y + 2, x + 26, y + 25);
                let act = Card(i, tool);
                let focus = v.hover == act;
                let color = if focus && tool == CardTool::Delete {
                    if c.dark { 0xff999a } else { 0xc42b1c }
                } else if focus || (tool == CardTool::Pin && row.pinned) {
                    c.accent
                } else {
                    c.muted
                };
                if focus {
                    d.fill(btn, mix(c.panel, color, 0.12), 4);
                }
                d.symbol(btn, g, color, Tiny);
                self.hit(clip(btn), act);
            }
        }
    }
}
