use crate::{Point, PANEL_HEIGHT};

const GAP: i32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tile {
    pub offset: Point,
    pub size: Point,
}

pub(crate) fn work_area((width, height): Point) -> Tile {
    let width = width.max(1);
    let height = height.max(1);
    let top = PANEL_HEIGHT.min(height - 1);
    Tile {
        offset: (0, top),
        size: (width, height - top),
    }
}

impl Tile {
    pub(crate) fn inset(self, minimum: Point) -> Self {
        let horizontal = GAP.min((self.size.0 - minimum.0).max(0) / 2);
        let vertical = GAP.min((self.size.1 - minimum.1).max(0) / 2);
        Self {
            offset: (self.offset.0 + horizontal, self.offset.1 + vertical),
            size: (self.size.0 - 2 * horizontal, self.size.1 - 2 * vertical),
        }
    }
}

fn segment(length: i32, parts: usize, index: usize) -> (i32, i32) {
    let (length, parts, index) = (i64::from(length), parts as i64, index as i64);
    let gap = i64::from(GAP).min((length - parts).max(0) / (parts - 1).max(1));
    let available = length - gap * (parts - 1);
    let start = available * index / parts;
    let end = available * (index + 1) / parts;
    ((start + gap * index) as i32, (end - start).max(1) as i32)
}

pub(crate) fn tiles(dimensions: Point, count: usize) -> impl Iterator<Item = Tile> {
    let area = work_area(dimensions);
    let square_root = count.isqrt();
    let columns = square_root + usize::from(square_root * square_root < count);
    let columns = columns
        .max(count.div_ceil(area.size.1 as usize))
        .clamp(1, area.size.0 as usize);
    let area = area.inset((
        columns as i32,
        count.div_ceil(columns).min(i32::MAX as usize) as i32,
    ));
    (0..columns).flat_map(move |column| {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reflows_from_a_grid_to_one_full_tile() {
        let dimensions = (1279, 721);
        let area = work_area(dimensions).inset((1, 1));
        assert_eq!(tiles(dimensions, 0).count(), 0);
        assert_eq!(tiles(dimensions, 1).collect::<Vec<_>>(), [area]);
        let pair: Vec<_> = tiles(dimensions, 2).collect();
        assert_eq!(pair[0].offset, area.offset);
        assert_eq!(pair[0].size.1, area.size.1);
        assert_eq!(pair[1].size.1, area.size.1);
        assert_eq!(pair[0].size.0 + GAP + pair[1].size.0, area.size.0);
        assert_eq!(pair[1].offset.0, area.offset.0 + pair[0].size.0 + GAP);
    }

    #[test]
    fn tiles_stay_inside_the_work_area_without_overlapping() {
        for dimensions in [
            (1279, 721),
            (21, PANEL_HEIGHT + 16),
            (1, PANEL_HEIGHT + 16),
            (16, 1),
        ] {
            let area = work_area(dimensions);
            for count in 1..=16 {
                let layout: Vec<_> = tiles(dimensions, count).collect();
                assert_eq!(layout.len(), count);
                for (index, tile) in layout.iter().enumerate() {
                    let (x, y) = tile.offset;
                    let (width, height) = tile.size;
                    assert!(width > 0 && height > 0);
                    assert!(x >= area.offset.0 && y >= area.offset.1);
                    assert!(x + width <= area.offset.0 + area.size.0);
                    assert!(y + height <= area.offset.1 + area.size.1);
                    for other in &layout[..index] {
                        let (ox, oy) = other.offset;
                        assert!(
                            x + width <= ox
                                || ox + other.size.0 <= x
                                || y + height <= oy
                                || oy + other.size.1 <= y
                        );
                    }
                }
            }
        }
    }
}
