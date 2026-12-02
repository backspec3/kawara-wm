use crate::{Dir, Point};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicI32, Ordering},
};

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

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TileSizes {
    #[serde(default)]
    pub columns: BTreeMap<usize, f64>,
    #[serde(default)]
    rows: BTreeMap<usize, BTreeMap<usize, f64>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitAxis {
    Columns,
    Rows(usize),
}

#[derive(Clone, Copy, Debug)]
pub struct Divider {
    pub axis: SplitAxis,
    index: usize,
    start: i32,
    end: i32,
    cross: (i32, i32),
    before: i32,
    after: i32,
    cumulative: i64,
    total: i64,
}

impl Divider {
    pub fn contains(self, (x, y): Point) -> bool {
        let (along, cross) = match self.axis {
            SplitAxis::Columns => (x, y),
            SplitAxis::Rows(_) => (y, x),
        };
        along >= self.start && along < self.end && cross >= self.cross.0 && cross < self.cross.1
    }

    pub fn distance(self, tile: Tile, pointer: Point, edges: crate::Edges) -> Option<i64> {
        use crate::Edges;
        let edge = match self.axis {
            SplitAxis::Columns if self.start == tile.right() && edges.contains(Edges::Right) => {
                tile.right()
            }
            SplitAxis::Columns if self.end == tile.offset.0 && edges.contains(Edges::Left) => {
                tile.offset.0
            }
            SplitAxis::Rows(_)
                if self.cross.0 == tile.offset.0
                    && self.start == tile.bottom()
                    && edges.contains(Edges::Bottom) =>
            {
                tile.bottom()
            }
            SplitAxis::Rows(_)
                if self.cross.0 == tile.offset.0
                    && self.end == tile.offset.1
                    && edges.contains(Edges::Top) =>
            {
                tile.offset.1
            }
            _ => return None,
        };
        let along = match self.axis {
            SplitAxis::Columns => pointer.0,
            SplitAxis::Rows(_) => pointer.1,
        };
        Some((i64::from(along) - i64::from(edge)).abs())
    }
}

impl TileSizes {
    pub fn resize(&mut self, divider: Divider, (dx, dy): Point) {
        let delta = match divider.axis {
            SplitAxis::Columns => dx,
            SplitAxis::Rows(_) => dy,
        };
        let before = i64::from(divider.before);
        let after = i64::from(divider.after);
        // A tile that is already below the preferred minimum can still be grown.
        let delta = i64::from(delta).clamp(before.min(64) - before, after - after.min(64));
        let ratios = match divider.axis {
            SplitAxis::Columns => &mut self.columns,
            SplitAxis::Rows(column) => self.rows.entry(column).or_default(),
        };
        ratios.insert(
            divider.index,
            (divider.cumulative + delta) as f64 / divider.total as f64,
        );
    }

    pub fn apply(&self, tiles: &mut [Tile]) {
        let mut columns: Vec<_> = tiles
            .chunk_by_mut(|a, b| a.offset.0 == b.offset.0)
            .collect();
        let mut widths: Vec<_> = columns
            .iter()
            .map(|column| (column[0].offset.0, column[0].size.0))
            .collect();
        resize_axis(&mut widths, &self.columns);
        for (index, (column, (x, width))) in columns.iter_mut().zip(widths).enumerate() {
            for tile in column.iter_mut() {
                tile.offset.0 = x;
                tile.size.0 = width;
            }
            if let Some(ratios) = self.rows.get(&index) {
                let mut heights: Vec<_> = column
                    .iter()
                    .map(|tile| (tile.offset.1, tile.size.1))
                    .collect();
                resize_axis(&mut heights, ratios);
                for (tile, (y, height)) in column.iter_mut().zip(heights) {
                    tile.offset.1 = y;
                    tile.size.1 = height;
                }
            }
        }
    }
}

fn resize_axis(spans: &mut [(i32, i32)], ratios: &BTreeMap<usize, f64>) {
    if spans.len() < 2
        || ratios.is_empty()
        || spans
            .windows(2)
            .any(|pair| pair[0].0 + pair[0].1 > pair[1].0)
    {
        return;
    }
    let total: i64 = spans.iter().map(|&(_, length)| i64::from(length)).sum();
    let count = spans.len();
    let mut original_end = 0;
    let mut start = 0;
    for (index, (offset, length)) in spans.iter_mut().enumerate() {
        let original_start = original_end;
        original_end += i64::from(*length);
        let end = if index + 1 == count {
            total
        } else {
            ratios
                .get(&index)
                .filter(|value| value.is_finite())
                .map_or(original_end, |value| {
                    (total as f64 * value.clamp(0.0, 1.0)).round() as i64
                })
                .clamp(start + 1, total - (count - index - 1) as i64)
        };
        *offset += (start - original_start) as i32;
        *length = (end - start) as i32;
        start = end;
    }
}

pub fn dividers(tiles: &[Tile]) -> Vec<Divider> {
    fn along(spans: &[(i32, i32)], cross: (i32, i32), axis: SplitAxis) -> Vec<Divider> {
        let total = spans.iter().map(|&(_, length)| i64::from(length)).sum();
        let mut cumulative = 0;
        spans
            .windows(2)
            .enumerate()
            .filter_map(|(index, pair)| {
                let (offset, before) = pair[0];
                let (end, after) = pair[1];
                cumulative += i64::from(before);
                let start = offset + before;
                (end >= start).then_some(Divider {
                    axis,
                    index,
                    start,
                    end,
                    cross,
                    before,
                    after,
                    cumulative,
                    total,
                })
            })
            .collect()
    }
    let columns: Vec<_> = tiles.chunk_by(|a, b| a.offset.0 == b.offset.0).collect();
    let Some(first) = columns.first() else {
        return Vec::new();
    };
    let widths: Vec<_> = columns
        .iter()
        .map(|column| (column[0].offset.0, column[0].size.0))
        .collect();
    let mut result = along(
        &widths,
        (first[0].offset.1, first.last().unwrap().bottom()),
        SplitAxis::Columns,
    );
    for (index, column) in columns.iter().enumerate() {
        let heights: Vec<_> = column
            .iter()
            .map(|tile| (tile.offset.1, tile.size.1))
            .collect();
        result.extend(along(
            &heights,
            (column[0].offset.0, column[0].right()),
            SplitAxis::Rows(index),
        ));
    }
    result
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
    fn drags_keep_neighboring_tiles_aligned_and_leave_other_rows_alone() {
        let mut layout = tiles(area(), 4, LayoutKind::Grid, 0.5);
        let before = layout.clone();
        let mut sizes = TileSizes::default();
        let column = dividers(&layout)
            .into_iter()
            .find(|divider| divider.axis == SplitAxis::Columns)
            .unwrap();
        sizes.resize(column, (120, 0));
        sizes.apply(&mut layout);
        assert_eq!(layout[0].size.0, before[0].size.0 + 120);
        assert_eq!(layout[1].size.0, layout[0].size.0);
        assert_eq!(layout[2].size.0, before[2].size.0 - 120);

        let row = dividers(&layout)
            .into_iter()
            .find(|divider| divider.axis == SplitAxis::Rows(0))
            .unwrap();
        let right = [layout[2], layout[3]];
        sizes.resize(row, (0, 100));
        layout = tiles(area(), 4, LayoutKind::Grid, 0.5);
        sizes.apply(&mut layout);
        assert_eq!(layout[0].size.1, before[0].size.1 + 100);
        assert_eq!(layout[1].size.1, before[1].size.1 - 100);
        assert_eq!(layout[2..], right);
        assert!(layout[0].intersect(layout[1]).is_none());

        let smaller = Tile {
            size: (800, 500),
            ..area()
        };
        let mut scaled = tiles(smaller, 4, LayoutKind::Grid, 0.5);
        sizes.apply(&mut scaled);
        let fraction =
            |tiles: &[Tile]| tiles[0].size.0 as f64 / f64::from(tiles[0].size.0 + tiles[2].size.0);
        assert!((fraction(&scaled) - fraction(&layout)).abs() < 0.002);
    }

    #[test]
    fn large_drag_keeps_the_neighbor_available() {
        let mut layout = tiles(area(), 3, LayoutKind::Master, 0.6);
        let divider = dividers(&layout)[0];
        let mut sizes = TileSizes::default();
        sizes.resize(divider, (i32::MAX, 0));
        sizes.apply(&mut layout);
        assert_eq!(layout[1].size.0, 64);
        assert_eq!(layout[2].size.0, 64);
        assert!(layout[0].intersect(layout[1]).is_none());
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
