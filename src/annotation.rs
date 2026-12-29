use crate::document::{Geometry, Pixels};
use ab_glyph::{Font, FontRef, OutlineCurve, ScaleFont};
use egui::{Color32, Pos2, pos2};
use std::sync::OnceLock;
use tiny_skia::{FillRule, LineCap, LineJoin, Mask, Path, PathBuilder, Stroke, Transform};

#[derive(Clone, Copy)]
pub struct Ink {
    pub color: Color32,
    pub size: f32,
}

pub struct Annotation {
    frame: Geometry,
    path: Path,
    color: Color32,
}

impl Annotation {
    pub(crate) fn outline(&self) -> (&Path, Color32) {
        (&self.path, self.color)
    }

    pub fn pen(frame: Geometry, points: &[Pos2], ink: Ink) -> Option<Self> {
        let mut path = PathBuilder::new();
        let first = points.first()?;
        if points.len() == 1 {
            path.push_circle(first.x, first.y, ink.size / 2.0);
        } else {
            path.move_to(first.x, first.y);
            for p in &points[1..] {
                path.line_to(p.x, p.y);
            }
        }
        let path = path.finish()?;
        let path = if points.len() > 1 {
            path.stroke(
                &Stroke {
                    width: ink.size,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                },
                1.0,
            )?
        } else {
            path
        };
        Some(Self {
            frame,
            path,
            color: ink.color,
        })
    }

    pub fn text(frame: Geometry, at: Pos2, text: &str, ink: Ink) -> Option<Self> {
        let path = text_path(text, ink.size)?.transform(Transform::from_translate(at.x, at.y))?;
        Some(Self {
            frame,
            path,
            color: ink.color,
        })
    }

    pub(crate) fn project(&self, destination: Geometry, x: f32, y: f32) -> Pos2 {
        let [sx, sy] = self.frame.source_point(f64::from(x), f64::from(y));
        let [x, y] = destination.document_point(sx, sy);
        pos2(x as f32, y as f32)
    }

    pub(crate) fn transform(&self, destination: Geometry) -> Transform {
        let to_destination = |x, y| {
            let [sx, sy] = self.frame.source_point(x, y);
            destination.document_point(sx, sy)
        };
        let [ox, oy] = to_destination(0.0, 0.0);
        let [xx, xy] = to_destination(1.0, 0.0);
        let [yx, yy] = to_destination(0.0, 1.0);
        Transform::from_row(
            (xx - ox) as f32,
            (xy - oy) as f32,
            (yx - ox) as f32,
            (yy - oy) as f32,
            ox as f32,
            oy as f32,
        )
    }

    pub(crate) fn prepare(&self, geometry: Geometry) -> Option<PreparedMark> {
        Some(PreparedMark {
            path: self.path.clone().transform(self.transform(geometry))?,
            color: self.color,
        })
    }
}

pub(crate) struct PreparedMark {
    path: Path,
    color: Color32,
}

impl PreparedMark {
    pub fn composite(&self, output: &mut Pixels, top: u32, height: u32) {
        let path = &self.path;
        let bounds = path.bounds();
        let x = (bounds.left().floor() as u32).min(output.size.width);
        let y = (bounds.top().floor() as u32).min(height);
        let right = (bounds.right().ceil() as u32).min(output.size.width);
        let bottom = (bounds.bottom().ceil() as u32).min(height);
        let end = top + output.size.height;
        if right <= x || bottom <= top || y >= end {
            return;
        }
        // Anchor mask bands to the path, even when a strip cuts through one.
        let start = y + top.saturating_sub(y) / 64 * 64;
        for row in (start..bottom.min(end)).step_by(64) {
            let Some(mut mask) = Mask::new(right - x, (bottom - row).min(64)) else {
                return;
            };
            mask.fill_path(
                path,
                FillRule::Winding,
                true,
                Transform::from_translate(-(x as f32), -(row as f32)),
            );
            for (dy, coverage) in mask.data().chunks_exact(mask.width() as usize).enumerate() {
                let global_y = row + dy as u32;
                if !(top..end).contains(&global_y) {
                    continue;
                }
                let offset =
                    (((global_y - top) as usize) * output.size.width as usize + x as usize) * 4;
                for (&alpha, pixel) in coverage
                    .iter()
                    .zip(output.rgba[offset..].as_chunks_mut::<4>().0.iter_mut())
                {
                    if alpha == 0 {
                        continue;
                    }
                    let a = u32::from(alpha);
                    let under = u32::from(pixel[3]) * (255 - a);
                    let total = a * 255 + under;
                    for (channel, color) in pixel[..3].iter_mut().zip(self.color.to_array()) {
                        *channel =
                            ((u32::from(color) * a * 255 + u32::from(*channel) * under + total / 2)
                                / total) as u8;
                    }
                    pixel[3] = ((total + 127) / 255) as u8;
                }
            }
        }
    }
}

pub(crate) fn text_path(text: &str, size: f32) -> Option<Path> {
    static FONT: OnceLock<FontRef<'static>> = OnceLock::new();
    let font = FONT.get_or_init(|| {
        FontRef::try_from_slice(epaint_default_fonts::HACK_REGULAR).expect("bundled Hack font")
    });
    let font = font.as_scaled(size);
    let (mut x, mut y) = (0.0, font.ascent());
    let mut previous = None;
    let mut builder = PathBuilder::new();
    let sx = font.h_scale_factor();
    let sy = font.v_scale_factor();
    for ch in text.chars() {
        if ch == '\n' {
            x = 0.0;
            y += font.height() + font.line_gap();
            previous = None;
            continue;
        }
        let mut id = font.glyph_id(ch);
        if id.0 == 0 {
            id = font.glyph_id('?');
        }
        if let Some(last) = previous {
            x += font.kern(last, id);
        }
        if let Some(outline) = font.font().outline(id) {
            let mut last = None;
            for curve in outline.curves {
                let (start, end) = match curve {
                    OutlineCurve::Line(a, b) => (a, b),
                    OutlineCurve::Quad(a, _, b) | OutlineCurve::Cubic(a, _, _, b) => (a, b),
                };
                let to_xy = |p: ab_glyph::Point| (x + p.x * sx, y - p.y * sy);
                if last != Some(start) {
                    if last.is_some() {
                        builder.close();
                    }
                    let (px, py) = to_xy(start);
                    builder.move_to(px, py);
                }
                let (ex, ey) = to_xy(end);
                match curve {
                    OutlineCurve::Line(..) => builder.line_to(ex, ey),
                    OutlineCurve::Quad(_, control, _) => {
                        let (cx, cy) = to_xy(control);
                        builder.quad_to(cx, cy, ex, ey);
                    }
                    OutlineCurve::Cubic(_, a, b, _) => {
                        let (ax, ay) = to_xy(a);
                        let (bx, by) = to_xy(b);
                        builder.cubic_to(ax, ay, bx, by, ex, ey);
                    }
                }
                last = Some(end);
            }
            if last.is_some() {
                builder.close();
            }
        }
        x += font.h_advance(id);
        previous = Some(id);
    }
    builder.finish()
}
