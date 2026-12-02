use crate::{Dir, Point};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicI32, Ordering};

static GAP: AtomicI32 = AtomicI32::new(8);

pub fn set_gap(gap: i32) {
    GAP.store(gap.max(0), Ordering::Relaxed);
}

fn gap() -> i32 {
    GAP.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutKind {
    #[default]
    Grid,
    Master,
    Monocle,
}

impl LayoutKind {
    pub fn next(self) -> Self {
        match self {
            Self::Grid => Self::Master,
            Self::Master => Self::Monocle,
            Self::Monocle => Self::Grid,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Grid => crate::locale::text("Grid layout", "格子配置"),
            Self::Master => crate::locale::text("Main and stack layout", "メイン＋スタック配置"),
            Self::Monocle => crate::locale::text("One window at a time", "1 枚ずつ表示"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tile {
    pub offset: Point,
    pub size: Point,
}

impl Tile {
    pub(crate) fn inset(self, minimum: Point) -> Self {
        let gap = gap();
        let horizontal = gap.min((self.size.0 - minimum.0).max(0) / 2);
        let vertical = gap.min((self.size.1 - minimum.1).max(0) / 2);
        Self {
            offset: (self.offset.0 + horizontal, self.offset.1 + vertical),
            size: (self.size.0 - 2 * horizontal, self.size.1 - 2 * vertical),
        }
    }

    pub(crate) fn center(self) -> (i64, i64) {
        (
            i64::from(self.offset.0) + i64::from(self.size.0) / 2,
            i64::from(self.offset.1) + i64::from(self.size.1) / 2,
        )
    }

    fn right(self) -> i32 {
        self.offset.0.saturating_add(self.size.0)
    }

    fn bottom(self) -> i32 {
        self.offset.1.saturating_add(self.size.1)
    }

    /// The overlap of two rectangles, if any.
    pub(crate) fn intersect(self, other: Self) -> Option<Self> {
        let left = self.offset.0.max(other.offset.0);
        let top = self.offset.1.max(other.offset.1);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        (right > left && bottom > top).then_some(Self {
            offset: (left, top),
            size: (right - left, bottom - top),
        })
    }
}

fn segment(length: i32, parts: usize, index: usize) -> (i32, i32) {
    let (length, parts, index) = (i64::from(length), parts as i64, index as i64);
    let gap = i64::from(gap()).min((length - parts).max(0) / (parts - 1).max(1));
    let available = length - gap * (parts - 1);
    let start = available * index / parts;
    let end = available * (index + 1) / parts;
    ((start + gap * index) as i32, (end - start).max(1) as i32)
}

fn grid(area: Tile, count: usize) -> Vec<Tile> {
    let square_root = count.isqrt();
    let columns = square_root + usize::from(square_root * square_root < count);
    let columns = columns
        .max(count.div_ceil(area.size.1.max(1) as usize))
        .clamp(1, area.size.0.max(1) as usize);
    let area = area.inset((
        columns as i32,
        count.div_ceil(columns).min(i32::MAX as usize) as i32,
    ));
    (0..columns)
        .flat_map(move |column| {
            let (x, width) = segment(area.size.0, columns, column);
            let rows = count / columns + usize::from(column < count % columns);
            (0..rows).map(move |row| {
                let (y, height) = segment(area.size.1, rows, row);
                Tile {
                    offset: (area.offset.0 + x, area.offset.1 + y),
                    size: (width, height),
                }
            })
        })
        .collect()
}

fn master(area: Tile, count: usize, ratio: f32) -> Vec<Tile> {
    let stack = count.saturating_sub(1);
    if count < 2 || area.size.0 < 3 || stack > area.size.1.max(0) as usize {
        return grid(area, count);
    }
    let area = area.inset((2, stack.min(i32::MAX as usize) as i32));
    let gap = gap().min((area.size.0 - 2).max(0));
    let usable = (area.size.0 - gap).max(2);
    let main_width = ((usable as f32 * ratio.clamp(0.1, 0.9)).round() as i32).clamp(1, usable - 1);
    let mut tiles = vec![Tile {
        offset: area.offset,
        size: (main_width, area.size.1),
    }];
    let stack_x = area.offset.0 + main_width + gap;
    let stack_width = (area.size.0 - main_width - gap).max(1);
    tiles.extend((0..stack).map(|row| {
        let (y, height) = segment(area.size.1, stack, row);
        Tile {
            offset: (stack_x, area.offset.1 + y),
            size: (stack_width, height),
        }
    }));
    tiles
}

/// Places `count` windows inside `area` (already excluding the panel and layer surfaces).
pub(crate) fn tiles(area: Tile, count: usize, kind: LayoutKind, ratio: f32) -> Vec<Tile> {
    match kind {
        _ if count == 0 => Vec::new(),
        LayoutKind::Grid => grid(area, count),
        LayoutKind::Master => master(area, count, ratio),
        LayoutKind::Monocle => vec![area.inset((1, 1)); count],
    }
}

/// Picks the candidate closest to `from` in `direction`, preferring windows that overlap it
/// on the other axis. Coordinates are global so this also crosses outputs.
pub(crate) fn neighbor<K: Clone>(
    from: Tile,
    candidates: &[(K, Tile)],
    direction: Dir,
) -> Option<K> {
    let (cx, cy) = from.center();
    candidates
        .iter()
        .filter_map(|(key, tile)| {
            let (x, y) = tile.center();
            let (primary, overlap, cross) = match direction {
                Dir::Left => (
                    cx - x,
                    tile.offset.1 < from.bottom() && tile.bottom() > from.offset.1,
                    (cy - y).abs(),
                ),
                Dir::Right => (
                    x - cx,
                    tile.offset.1 < from.bottom() && tile.bottom() > from.offset.1,
                    (cy - y).abs(),
                ),
                Dir::Up => (
                    cy - y,
                    tile.offset.0 < from.right() && tile.right() > from.offset.0,
                    (cx - x).abs(),
                ),
                Dir::Down => (
                    y - cy,
                    tile.offset.0 < from.right() && tile.right() > from.offset.0,
                    (cx - x).abs(),
                ),
            };
            (primary > 0).then_some(((!overlap, primary + cross), key))
        })
        .min_by_key(|(score, _)| *score)
        .map(|(_, key)| key.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Tile {
        Tile {
            offset: (0, 48),
            size: (1279, 673),
        }
    }

    #[test]
    fn reflows_from_a_grid_to_one_full_tile() {
        let full = area().inset((1, 1));
        assert!(tiles(area(), 0, LayoutKind::Grid, 0.5).is_empty());
        assert_eq!(tiles(area(), 1, LayoutKind::Grid, 0.5), [full]);
        let pair = tiles(area(), 2, LayoutKind::Grid, 0.5);
        assert_eq!(pair[0].offset, full.offset);
        assert_eq!(pair[0].size.1, full.size.1);
        assert_eq!(pair[0].size.0 + gap() + pair[1].size.0, full.size.0);
        assert_eq!(pair[1].offset.0, full.offset.0 + pair[0].size.0 + gap());
    }

    #[test]
    fn tiles_stay_inside_the_work_area_without_overlapping() {
        for area in [
            area(),
            Tile {
                offset: (0, 48),
                size: (21, 16),
            },
            Tile {
                offset: (0, 48),
                size: (1, 16),
            },
            Tile {
                offset: (0, 0),
                size: (16, 1),
            },
        ] {
            for kind in [LayoutKind::Grid, LayoutKind::Master] {
                for count in 1..=16 {
                    let layout = tiles(area, count, kind, 0.6);
                    assert_eq!(layout.len(), count);
                    for (index, tile) in layout.iter().enumerate() {
                        let (x, y) = tile.offset;
                        let (width, height) = tile.size;
                        assert!(width > 0 && height > 0, "{kind:?} {count} {tile:?}");
                        assert!(x >= area.offset.0 && y >= area.offset.1);
                        assert!(x + width <= area.offset.0 + area.size.0.max(1));
                        assert!(y + height <= area.offset.1 + area.size.1.max(1));
                        for other in &layout[..index] {
                            assert!(tile.intersect(*other).is_none(), "{kind:?} {count}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn master_layout_gives_the_first_window_the_ratio() {
        let layout = tiles(area(), 3, LayoutKind::Master, 0.6);
        let full = area().inset((2, 2));
        assert_eq!(layout[0].offset, full.offset);
        assert_eq!(layout[0].size.1, full.size.1);
        assert!((layout[0].size.0 as f32 / (full.size.0 - gap()) as f32 - 0.6).abs() < 0.01);
        assert_eq!(layout[1].offset.0, layout[2].offset.0);
        assert!(layout[1].offset.1 < layout[2].offset.1);
        let monocle = tiles(area(), 3, LayoutKind::Monocle, 0.6);
        assert!(monocle.iter().all(|tile| *tile == area().inset((1, 1))));
    }

    #[test]
    fn finds_neighbors_in_each_direction() {
        let tile = |x, y| Tile {
            offset: (x, y),
            size: (100, 100),
        };
        let grid = [
            ("a", tile(0, 0)),
            ("b", tile(110, 0)),
            ("c", tile(0, 110)),
            ("d", tile(110, 110)),
            ("far", tile(500, 400)),
        ];
        assert_eq!(neighbor(tile(0, 0), &grid, Dir::Right), Some("b"));
        assert_eq!(neighbor(tile(0, 0), &grid, Dir::Down), Some("c"));
        assert_eq!(neighbor(tile(110, 110), &grid, Dir::Up), Some("b"));
        assert_eq!(neighbor(tile(110, 110), &grid, Dir::Left), Some("c"));
        assert_eq!(neighbor(tile(0, 0), &grid, Dir::Left), None);
        assert_eq!(neighbor(tile(110, 110), &grid, Dir::Right), Some("far"));
    }
}
