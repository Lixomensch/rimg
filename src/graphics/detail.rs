use egui::{Rect, pos2};

use super::Preview;
use crate::document::Size;

// One texel of overlap on each side keeps linear filtering correct at seams.
// A padded tile is at most 512 × 512 RGBA8 texels, or 1 MiB.
pub(super) const TILE_EDGE: u32 = 510;
const FIT_DETAIL_BUDGET: usize = 64;
pub(super) const TILES_PER_FRAME: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TileKey {
    x: u32,
    y: u32,
}

impl TileKey {
    pub fn bounds(self, source: Size) -> ([u32; 2], [u32; 2]) {
        let min = [self.x * TILE_EDGE, self.y * TILE_EDGE];
        let max = [
            (min[0] + TILE_EDGE).min(source.width),
            (min[1] + TILE_EDGE).min(source.height),
        ];
        (min, max)
    }

    pub fn padded(self, source: Size) -> ([u32; 2], Size) {
        let (min, max) = self.bounds(source);
        let origin = min.map(|value| value.saturating_sub(1));
        let size = Size {
            width: (max[0] + 1).min(source.width) - origin[0],
            height: (max[1] + 1).min(source.height) - origin[1],
        };
        (origin, size)
    }

    pub fn screen_rect(self, preview: &Preview, source: Size, snap: bool) -> Rect {
        let project = |[x, y]: [u32; 2]| {
            let geo = preview.geometry;
            let [x, y] = geo.document_point(f64::from(x), f64::from(y));
            let [x, y] = if snap { [x.round(), y.round()] } else { [x, y] };
            pos2(
                preview.rect.min.x + (x / f64::from(geo.size.width)) as f32 * preview.rect.width(),
                preview.rect.min.y
                    + (y / f64::from(geo.size.height)) as f32 * preview.rect.height(),
            )
        };
        let (min, max) = self.bounds(source);
        Rect::from_two_pos(project(min), project(max))
    }
}

// Document edits map axes to axes, so opposite corners determine the source rectangle.
#[derive(Default)]
pub(super) struct VisibleTiles {
    bounds: Option<(TileKey, TileKey, bool)>,
    pub keys: Vec<TileKey>,
}

impl VisibleTiles {
    pub fn update(&mut self, preview: &Preview, source: Size, zoom: f32) -> bool {
        let clipped = preview.clip.intersect(preview.rect);
        if !clipped.is_positive() {
            self.keys.clear();
            return self.bounds.take().is_some();
        }
        let geo = preview.geometry;
        let source_at = |point: egui::Pos2, edge: fn(f64) -> f64| {
            let x = f64::from(point.x - preview.rect.min.x) * f64::from(geo.size.width)
                / f64::from(preview.rect.width());
            let y = f64::from(point.y - preview.rect.min.y) * f64::from(geo.size.height)
                / f64::from(preview.rect.height());
            if zoom > 1.0 && geo.resampled() {
                // Include the entire output pixel at each edge of a clipped tile.
                geo.source_point(edge(x), edge(y))
            } else {
                geo.source_point(x, y)
            }
        };
        let a = source_at(clipped.min, f64::floor);
        let b = source_at(clipped.max, f64::ceil);
        let first = |axis: usize| a[axis].min(b[axis]).floor() as u32 / TILE_EDGE;
        let last = |axis: usize, length: u32| {
            (a[axis].max(b[axis]).ceil() as u32)
                .min(length)
                .div_ceil(TILE_EDGE)
        };
        let min = TileKey {
            x: first(0),
            y: first(1),
        };
        let max = TileKey {
            x: last(0, source.width),
            y: last(1, source.height),
        };
        let limited = zoom < 1.0 - 1e-5;
        let bounds = (min, max, limited);
        if self.bounds == Some(bounds) {
            return false;
        }
        self.bounds = Some(bounds);
        let tiles = &mut self.keys;
        tiles.clear();
        for y in min.y..max.y {
            for x in min.x..max.x {
                tiles.push(TileKey { x, y });
            }
        }
        let center = source_at(clipped.center(), |v| v);
        let distance = |tile: &TileKey| {
            let (min, max) = tile.bounds(source);
            let dx = f64::from(min[0] + max[0]) * 0.5 - center[0];
            let dy = f64::from(min[1] + max[1]) * 0.5 - center[1];
            dx * dx + dy * dy
        };
        tiles.sort_unstable_by(|a, b| distance(a).total_cmp(&distance(b)));
        // At actual size every visible source pixel must be available. The decoded
        // image's pixel limit bounds this case, including on very large displays.
        if limited {
            tiles.truncate(FIT_DETAIL_BUDGET);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Geometry;

    #[test]
    fn actual_size_keeps_every_tile_on_large_outputs() {
        let source = Size::checked(7680, 4320).unwrap();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(7680.0, 4320.0));
        let preview = Preview {
            rect,
            clip: rect,
            geometry: Geometry::new(source),
            adjustments: Default::default(),
        };
        let mut tiles = VisibleTiles::default();
        assert!(tiles.update(&preview, source, 0.75));
        assert_eq!(tiles.keys.len(), FIT_DETAIL_BUDGET);
        assert!(tiles.update(&preview, source, 1.0));
        assert_eq!(tiles.keys.len(), 144);
        assert!(!tiles.update(&preview, source, 1.0));
    }

    #[test]
    fn oversized_rotated_preview_selects_adjacent_tiles_with_a_filter_border() {
        let source = Size::checked(20_000, 800).unwrap();
        let preview = Preview {
            rect: Rect::from_min_max(pos2(0.0, -9000.0), pos2(800.0, 11_000.0)),
            clip: Rect::from_min_max(pos2(300.0, 150.0), pos2(400.0, 550.0)),
            adjustments: Default::default(),
            geometry: Geometry {
                size: Size::checked(800, 20_000).unwrap(),
                origin: [0.0, 800.0],
                dx: [0.0, -1.0],
                dy: [1.0, 0.0],
            },
        };
        let mut visible = VisibleTiles::default();
        assert!(visible.update(&preview, source, 1.0));
        let tiles = visible.keys;
        assert_eq!(tiles.len(), 2);
        assert!(tiles.contains(&TileKey { x: 17, y: 0 }));
        assert!(tiles.contains(&TileKey { x: 18, y: 0 }));
        let left = TileKey { x: 17, y: 0 };
        let right = TileKey { x: 18, y: 0 };
        let (origin, padded) = right.padded(source);
        assert_eq!(origin, [9179, 0]);
        assert_eq!(padded, Size::checked(512, 511).unwrap());
        assert_eq!(
            left.screen_rect(&preview, source, false).max.y,
            right.screen_rect(&preview, source, false).min.y
        );
    }
}
