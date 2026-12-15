//! Shortest-column layout. Store geometry, not rows or pixels, for visited
//! pages. An unvisited page costs only one offset and an empty vector.
use crate::{paint::Rect, worker::PAGE};
use std::{collections::BTreeMap, ops::Range};
use yuoclip::model::{Kind, Row};

const MAX_HEIGHT: i32 = 340;

#[derive(Default)]
struct Block {
    top: i32,
    cards: Vec<Rect>,
}
#[derive(Default)]
pub struct Flow {
    blocks: Vec<Block>,
    total: usize,
    width: i32,
    gap: i32,
    columns: usize,
    pub height: i32,
}

pub fn swatch(text: &str) -> Option<u32> {
    let hex = text.trim().strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        3 => Some(hex.bytes().fold(0, |rgb, b| {
            rgb * 256 + (b as char).to_digit(16).unwrap() * 17
        })),
        6 | 8 => u32::from_str_radix(&hex[hex.len() - 6..], 16).ok(),
        _ => None,
    }
}

fn natural(row: &Row, width: i32, quick: bool, numbered: bool) -> i32 {
    if row.kind == Kind::Image {
        let ratio = row
            .image
            .map_or(0.68, |img| img.height as f64 / img.width.max(1) as f64);
        let h = (f64::from(width - 6) * ratio).round() as i32;
        return h
            .saturating_add(6)
            .clamp(48, if quick { 220 } else { MAX_HEIGHT });
    }
    if swatch(&row.title).is_some() {
        return if quick { 46 } else { 58 };
    }
    // Estimate one to three lines once per layout. DrawText performs actual
    // word breaking and ellipsis in the fixed box, including long URLs.
    let em = if quick { 12 } else { 14 };
    let available =
        (width - if numbered { 44 } else { 24 } - if quick && row.pinned { 16 } else { 0 }).max(em);
    let (mut lines, mut x) = (1, 0);
    for ch in row.title.chars() {
        let advance = if ch.is_ascii() { em / 2 } else { em };
        if ch == '\n' || x + advance > available {
            lines += 1;
            x = 0;
            if lines == 3 {
                break;
            }
        }
        if ch != '\n' {
            x += advance;
        }
    }
    if quick {
        22 + lines * 17
    } else {
        38 + lines * 20
    }
}

impl Flow {
    // Recompute on a width change, never on scroll or thumbnail arrival.
    pub fn resize(
        &mut self,
        width: i32,
        quick: bool,
        total: usize,
        pages: &BTreeMap<usize, Vec<Row>>,
    ) {
        let gap = if quick { 6 } else { 10 };
        let width = width.max(1);
        let columns = ((width - 12 - gap) / if quick { 136 } else { 200 }).max(1) as usize;
        if self.width == width && self.total == total && self.gap == gap {
            return;
        }
        *self = Self {
            width,
            total,
            gap,
            columns,
            ..Default::default()
        };
        self.blocks
            .resize_with(total.div_ceil(PAGE), Block::default);
        for (&off, rows) in pages {
            self.measure(off, rows);
        }
        self.arrange(0);
    }
    pub fn update(&mut self, off: usize, rows: &[Row]) {
        if self.measure(off, rows) {
            self.arrange(off / PAGE);
        }
    }
    fn measure(&mut self, off: usize, rows: &[Row]) -> bool {
        let w = (self.width - 12 - self.gap) / self.columns as i32 - self.gap;
        let Some(block) = self.blocks.get_mut(off / PAGE) else {
            return false;
        };
        let quick = self.gap == 6;
        let mut changed = rows.len() != block.cards.len();
        block.cards.resize(rows.len(), Rect::default());
        for (i, (card, row)) in block.cards.iter_mut().zip(rows).enumerate() {
            let h = natural(row, w, quick, quick && off + i < 9);
            if card.height() != h {
                *card = Rect(0, 0, 0, h);
                changed = true;
            }
        }
        changed
    }
    fn step(&self) -> i32 {
        if self.gap == 6 { 74 } else { 106 }
    }
    fn arrange(&mut self, start: usize) {
        let step = self.step();
        let mut tails = vec![self.gap; self.columns];
        let stride = self.width - 12 - self.gap;
        let cols = self.columns as i32;
        // Include the previous page so its last card in each column supplies
        // the exact skyline at a page seam. Unknown runs are estimated grids.
        let mut base = self.gap;
        if start > 0 {
            let prev = &self.blocks[start - 1];
            base = self.blocks[start].top;
            tails.fill(base);
            for r in &prev.cards {
                let col = ((r.0 - self.gap + 1) * cols - 1) / stride.max(1);
                tails[col as usize] = prev.top + r.3 + self.gap;
            }
        }
        for (n, block) in self.blocks.iter_mut().enumerate().skip(start) {
            if block.cards.is_empty() {
                base = *tails.iter().max().unwrap();
                block.top = base;
                let count = (self.total - n * PAGE).min(PAGE);
                base = base.saturating_add(count.div_ceil(self.columns) as i32 * step);
                tails.fill(base);
                continue;
            }
            block.top = base;
            for r in &mut block.cards {
                let (col, tail) = tails
                    .iter_mut()
                    .enumerate()
                    .min_by_key(|(_, y)| **y)
                    .unwrap();
                let i = col as i32;
                let y = *tail - base;
                *r = Rect(
                    self.gap + stride * i / cols,
                    y,
                    stride * (i + 1) / cols,
                    y + r.height(),
                );
                *tail = tail.saturating_add(r.height() + self.gap);
            }
            base = *tails.iter().min().unwrap();
        }
        self.height = *tails.iter().max().unwrap();
    }
    pub fn rect(&self, index: usize) -> Rect {
        let Some(block) = self.blocks.get(index / PAGE) else {
            return Rect::default();
        };
        if let Some(&Rect(x, y, right, bottom)) = block.cards.get(index % PAGE) {
            return Rect(
                x,
                block.top.saturating_add(y),
                right,
                block.top.saturating_add(bottom),
            );
        }
        let y = block
            .top
            .saturating_add((index % PAGE / self.columns) as i32 * self.step());
        Rect(0, y, 0, y.saturating_add(self.step() - self.gap))
    }
    fn lower_bound(&self, y: i32) -> usize {
        let (mut lo, mut hi) = (0, self.total);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.rect(mid).1 < y {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }
    pub fn visible(&self, top: i32, viewport: i32) -> Range<usize> {
        let mut start = self.lower_bound(top - MAX_HEIGHT);
        let end = self.lower_bound(top.saturating_add(viewport));
        while start < end && self.rect(start).3 <= top {
            start += 1;
        }
        start..end
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{hint::black_box, time::Instant};
    use yuoclip::model::ImageInfo;

    #[test]
    fn paged_waterfall_preserves_shortest_columns_and_visible_bounds() {
        let total = 10_000;
        let pages: BTreeMap<_, Vec<_>> = (0..total)
            .step_by(PAGE)
            .map(|off| {
                let rows = (off..(off + PAGE).min(total))
                    .map(|n| {
                        if n % 3 == 0 {
                            Row {
                                kind: Kind::Image,
                                image: Some(ImageInfo {
                                    width: 320,
                                    height: (n % 790 + 10) as u32,
                                    gif: false,
                                }),
                                ..Default::default()
                            }
                        } else {
                            Row {
                                title: "测试文字".repeat(n % 9 + 1),
                                ..Default::default()
                            }
                        }
                    })
                    .collect();
                (off, rows)
            })
            .collect();
        for (quick, width, columns) in [(false, 952, 4), (true, 480, 3), (true, 360, 2)] {
            let mut f = Flow::default();
            let t = Instant::now();
            f.resize(width, quick, total, &pages);
            let build = t.elapsed();
            assert_eq!(f.columns, columns);
            let mut incremental = Flow::default();
            incremental.resize(width, quick, total, &BTreeMap::new());
            for (&off, rows) in &pages {
                incremental.update(off, rows);
            }
            let mut tails = BTreeMap::new();
            for n in 0..total {
                let r = f.rect(n);
                assert_eq!(r, incremental.rect(n));
                if let Some(prev) = tails.insert(r.0, r.3 + f.gap) {
                    assert_eq!(prev, r.1);
                }
                assert!(n == 0 || r.1 >= f.rect(n - 1).1);
                assert!(r.2 < width && r.height() <= MAX_HEIGHT);
            }
            assert_eq!(tails.len(), columns);
            let t = Instant::now();
            for n in 0..10000 {
                let scroll = (n as i64 * i64::from(f.height - 640) / 10000) as i32;
                let visible = black_box(f.visible(scroll, 640));
                assert!(visible.len() < 100);
            }
            eprintln!(
                "{columns} columns, 10k mixed cards: layout {build:?}, 10k viewport queries {:?}",
                t.elapsed()
            );
            for y in (0..f.height).step_by(7031) {
                let range = f.visible(y, 640);
                for i in 0..total {
                    let r = f.rect(i);
                    assert!(range.contains(&i) || r.3 <= y || r.1 >= y + 640);
                }
            }
        }
    }
}
