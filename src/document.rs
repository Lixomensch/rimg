#[cfg(target_arch = "x86_64")]
mod simd;

use std::{borrow::Cow, sync::Arc};

use crate::annotation::Annotation;

pub const MAX_PIXELS: u64 = 64_000_000;
pub const MAX_DIMENSION: u32 = 32_768;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl Size {
    pub fn checked(width: u32, height: u32) -> Result<Self, String> {
        if width == 0
            || height == 0
            || width > MAX_DIMENSION
            || height > MAX_DIMENSION
            || u64::from(width) * u64::from(height) > MAX_PIXELS
        {
            return Err(format!(
                "Image dimensions exceed the supported limits ({width} × {height})"
            ));
        }
        Ok(Self { width, height })
    }

    pub fn bytes(self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    pub size: Size,
}

impl Crop {
    pub fn full(size: Size) -> Self {
        Self { x: 0, y: 0, size }
    }

    pub fn from_points(a: [f32; 2], b: [f32; 2], size: Size) -> Self {
        fn bounds(a: f32, b: f32, limit: u32) -> (u32, u32) {
            let start = a.min(b).round().clamp(0.0, (limit - 1) as f32) as u32;
            let end = (a.max(b).round().clamp(0.0, limit as f32) as u32).max(start + 1);
            (start, end - start)
        }
        let (x, width) = bounds(a[0], b[0], size.width);
        let (y, height) = bounds(a[1], b[1], size.height);
        Self {
            x,
            y,
            size: Size { width, height },
        }
    }

    pub fn moved(self, dx: i32, dy: i32, bounds: Size) -> Self {
        Self {
            x: (self.x as i32 + dx).clamp(0, (bounds.width - self.size.width) as i32) as u32,
            y: (self.y as i32 + dy).clamp(0, (bounds.height - self.size.height) as i32) as u32,
            ..self
        }
    }

    pub fn resized(self, dx: i32, dy: i32, bounds: Size) -> Self {
        Self {
            size: Size {
                width: (self.size.width as i32 + dx).clamp(1, (bounds.width - self.x) as i32)
                    as u32,
                height: (self.size.height as i32 + dy).clamp(1, (bounds.height - self.y) as i32)
                    as u32,
            },
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AspectRatio {
    width: u32,
    height: u32,
}

impl AspectRatio {
    pub const PRESETS: [(&'static str, Self); 3] = [
        (
            "1:1",
            Self {
                width: 1,
                height: 1,
            },
        ),
        (
            "4:3",
            Self {
                width: 4,
                height: 3,
            },
        ),
        (
            "16:9",
            Self {
                width: 16,
                height: 9,
            },
        ),
    ];

    pub fn factor(self) -> f64 {
        f64::from(self.width) / f64::from(self.height)
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        let error = || "Enter an aspect ratio such as 16:9 or 1:1.".to_owned();
        let (width, height) = input.split_once(':').ok_or_else(error)?;
        let width = width
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(error)?;
        let height = height
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(error)?;
        let (mut a, mut b) = (width, height);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        Ok(Self {
            width: width / a,
            height: height / a,
        })
    }

    fn steps(self, width: u32, height: u32) -> u32 {
        (width / self.width).min(height / self.height)
    }

    fn size(self, steps: u32) -> Size {
        Size {
            width: self.width * steps,
            height: self.height * steps,
        }
    }
}

impl std::fmt::Display for AspectRatio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.width, self.height)
    }
}

#[derive(Clone, Copy)]
pub struct CropSelection {
    pub rect: Crop,
    pub ratio: Option<AspectRatio>,
    awaiting_draw: bool,
}

impl CropSelection {
    pub fn new(bounds: Size, ratio: Option<AspectRatio>) -> Result<Self, String> {
        let rect = if let Some(ratio) = ratio {
            let steps = ratio.steps(bounds.width, bounds.height);
            if steps == 0 {
                return Err(format!("The image is too small for a {ratio} crop."));
            }
            let size = ratio.size(steps);
            Crop {
                x: (bounds.width - size.width) / 2,
                y: (bounds.height - size.height) / 2,
                size,
            }
        } else {
            Crop::full(bounds)
        };
        Ok(Self {
            rect,
            ratio,
            awaiting_draw: true,
        })
    }

    pub fn set_ratio(&mut self, ratio: Option<AspectRatio>, bounds: Size) -> Result<(), String> {
        if self.ratio == ratio {
            return Ok(());
        }
        if self.awaiting_draw {
            *self = Self::new(bounds, ratio)?;
            return Ok(());
        }
        if let Some(ratio) = ratio {
            let max_steps = ratio.steps(bounds.width, bounds.height);
            if max_steps == 0 {
                return Err(format!("The image is too small for a {ratio} crop."));
            }
            let previous = self.rect.size;
            let size = ratio.size(
                ratio
                    .steps(previous.width, previous.height)
                    .clamp(1, max_steps),
            );
            let center = |start: u32, old: u32, new: u32, extent: u32| {
                (start as i32 + (old as i32 - new as i32) / 2).clamp(0, (extent - new) as i32)
                    as u32
            };
            self.rect = Crop {
                x: center(self.rect.x, previous.width, size.width, bounds.width),
                y: center(self.rect.y, previous.height, size.height, bounds.height),
                size,
            };
        }
        self.ratio = ratio;
        Ok(())
    }

    pub fn awaiting_draw(self) -> bool {
        self.awaiting_draw
    }

    pub fn redraw(&mut self) {
        self.awaiting_draw = true;
    }

    pub fn drag(&mut self, anchor: [u32; 2], pointer: [f32; 2], bounds: Size) {
        self.awaiting_draw = false;
        let a = anchor.map(|n| n as f32);
        let Some(ratio) = self.ratio else {
            self.rect = Crop::from_points(a, pointer, bounds);
            return;
        };
        let fixed_edge = |at: u32, toward: f32, minimum: u32, limit: u32| {
            if toward < at as f32 {
                (at.max(minimum), true)
            } else {
                (at.min(limit - minimum), false)
            }
        };
        let (x, left) = fixed_edge(anchor[0], pointer[0], ratio.width, bounds.width);
        let (y, up) = fixed_edge(anchor[1], pointer[1], ratio.height, bounds.height);
        let available_x = if left { x } else { bounds.width - x };
        let available_y = if up { y } else { bounds.height - y };
        let requested = ((pointer[0] - x as f32).abs() / ratio.width as f32)
            .max((pointer[1] - y as f32).abs() / ratio.height as f32);
        let size =
            ratio.size((requested.round() as u32).clamp(1, ratio.steps(available_x, available_y)));
        self.rect = Crop {
            x: if left { x - size.width } else { x },
            y: if up { y - size.height } else { y },
            size,
        };
    }

    pub fn nudge(&mut self, dx: i32, dy: i32, bounds: Size, resize: bool, multiplier: i32) {
        self.awaiting_draw = false;
        if !resize {
            self.rect = self.rect.moved(dx * multiplier, dy * multiplier, bounds);
        } else if let Some(ratio) = self.ratio {
            let (delta, unit) = if dx != 0 {
                (dx, ratio.width)
            } else {
                (dy, ratio.height)
            };
            let step = delta.unsigned_abs().div_ceil(unit) as i32 * delta.signum();
            let current = (self.rect.size.width / ratio.width) as i32;
            let max_steps = ratio.steps(bounds.width - self.rect.x, bounds.height - self.rect.y);
            self.rect.size =
                ratio.size((current + step * multiplier).clamp(1, max_steps as i32) as u32);
        } else {
            self.rect = self.rect.resized(dx * multiplier, dy * multiplier, bounds);
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Edit {
    RotateClockwise,
    RotateCounterclockwise,
    FlipHorizontal,
    FlipVertical,
    Crop(Crop),
    Resize(Size),
}

/// Maps document pixel edges to source pixel edges. Preview and export share this geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geometry {
    pub size: Size,
    pub origin: [f64; 2],
    pub dx: [f64; 2],
    pub dy: [f64; 2],
}

impl Geometry {
    pub fn new(size: Size) -> Self {
        Self {
            size,
            origin: [0.0, 0.0],
            dx: [1.0, 0.0],
            dy: [0.0, 1.0],
        }
    }

    pub fn source_point(self, x: f64, y: f64) -> [f64; 2] {
        [
            self.origin[0] + x * self.dx[0] + y * self.dy[0],
            self.origin[1] + x * self.dx[1] + y * self.dy[1],
        ]
    }

    pub fn document_point(self, x: f64, y: f64) -> [f64; 2] {
        let x = x - self.origin[0];
        let y = y - self.origin[1];
        let determinant = self.dx[0] * self.dy[1] - self.dx[1] * self.dy[0];
        [
            (x * self.dy[1] - y * self.dy[0]) / determinant,
            (y * self.dx[0] - x * self.dx[1]) / determinant,
        ]
    }

    fn apply(self, edit: Edit) -> Option<Self> {
        let Size { width, height } = self.size;
        let (w, h) = (f64::from(width), f64::from(height));
        let swapped = Size {
            width: height,
            height: width,
        };
        let negative = |axis: [f64; 2]| axis.map(|value| -value);
        Some(match edit {
            Edit::RotateClockwise => Self {
                size: swapped,
                origin: self.source_point(0.0, h),
                dx: negative(self.dy),
                dy: self.dx,
            },
            Edit::RotateCounterclockwise => Self {
                size: swapped,
                origin: self.source_point(w, 0.0),
                dx: self.dy,
                dy: negative(self.dx),
            },
            Edit::FlipHorizontal => Self {
                origin: self.source_point(w, 0.0),
                dx: negative(self.dx),
                ..self
            },
            Edit::FlipVertical => Self {
                origin: self.source_point(0.0, h),
                dy: negative(self.dy),
                ..self
            },
            Edit::Crop(crop) => {
                Size::checked(crop.size.width, crop.size.height).ok()?;
                if crop.x.checked_add(crop.size.width)? > width
                    || crop.y.checked_add(crop.size.height)? > height
                {
                    return None;
                }
                Self {
                    size: crop.size,
                    origin: self.source_point(f64::from(crop.x), f64::from(crop.y)),
                    ..self
                }
            }
            Edit::Resize(size) => {
                Size::checked(size.width, size.height).ok()?;
                Self {
                    size,
                    dx: self.dx.map(|value| value * w / f64::from(size.width)),
                    dy: self.dy.map(|value| value * h / f64::from(size.height)),
                    ..self
                }
            }
        })
    }

    pub fn resampled(self) -> bool {
        [self.dx, self.dy]
            .iter()
            .any(|axis| (axis[0].abs() + axis[1].abs() - 1.0).abs() > 1e-9)
            || self.origin.iter().any(|v| (v - v.round()).abs() > 1e-9)
    }

    pub fn source_bounds(self, source: Size) -> [[f64; 2]; 2] {
        let opposite = self.source_point(f64::from(self.size.width), f64::from(self.size.height));
        let interval = |axis: usize, length: u32| {
            let min = self.origin[axis].min(opposite[axis]);
            let max = self.origin[axis].max(opposite[axis]);
            let inset = (max - min).min(1.0) / 2.0;
            let clamp = |x: f64| x.clamp(0.5, f64::from(length) - 0.5);
            [clamp(min + inset), clamp(max - inset)]
        };
        let x = interval(0, source.width);
        let y = interval(1, source.height);
        [[x[0], y[0]], [x[1], y[1]]]
    }
}

#[derive(Clone, Debug)]
pub struct Pixels {
    pub size: Size,
    pub rgba: Vec<u8>,
    // Set from the decoder or the existing transparency scan.
    pub known_opaque: bool,
}

#[derive(Clone, Copy)]
struct SampleAxis {
    low: usize,
    high: usize,
    fraction: f64,
}

impl SampleAxis {
    fn new(coordinate: f64, last: u32) -> Self {
        let low = coordinate as u32;
        Self {
            low: low as usize,
            high: (low + 1).min(last) as usize,
            fraction: coordinate.fract(),
        }
    }
}

impl Pixels {
    pub fn new(size: Size, rgba: Vec<u8>) -> Result<Self, String> {
        if rgba.len() != size.bytes() {
            return Err("Unexpected image buffer length".into());
        }
        Ok(Self {
            size,
            rgba,
            known_opaque: false,
        })
    }

    pub fn render(&self, geometry: Geometry) -> Self {
        self.render_rows(geometry, 0, geometry.size.height, Vec::new())
    }

    fn render_rows(&self, geometry: Geometry, top: u32, height: u32, mut buffer: Vec<u8>) -> Self {
        let size = Size {
            height,
            ..geometry.size
        };
        let strip = Geometry {
            origin: geometry.source_point(0.0, f64::from(top)),
            size,
            ..geometry
        };
        if self.copy_integer_geometry(strip, &mut buffer).is_some() {
            return Self {
                size,
                rgba: buffer,
                known_opaque: self.known_opaque,
            };
        }
        self.render_sampled(geometry, top, size, buffer)
    }

    fn copy_integer_geometry(&self, geometry: Geometry, rgba: &mut Vec<u8>) -> Option<()> {
        let [ox, oy] = geometry.origin;
        let axis = |a: [f64; 2]| match a {
            [1.0, 0.0] | [-1.0, 0.0] | [0.0, 1.0] | [0.0, -1.0] => Some(a.map(|v| v as isize)),
            _ => None,
        };
        let [xx, xy] = axis(geometry.dx)?;
        let [yx, yy] = axis(geometry.dy)?;
        let [end_x, end_y] = geometry.source_point(
            f64::from(geometry.size.width),
            f64::from(geometry.size.height),
        );
        if xx * yx + xy * yy != 0
            || ![ox, oy].into_iter().all(|v| v.fract() == 0.0)
            || ox.min(end_x) < 0.0
            || oy.min(end_y) < 0.0
            || ox.max(end_x) > f64::from(self.size.width)
            || oy.max(end_y) > f64::from(self.size.height)
        {
            return None;
        }
        let width = geometry.size.width as usize;
        let height = geometry.size.height as usize;
        let stride = self.size.width as usize;
        if width == 0 || height == 0 {
            rgba.clear();
            return Some(());
        }
        let start_x = ox as isize + (xx.min(0) + yx.min(0));
        let start_y = oy as isize + (xy.min(0) + yy.min(0));
        if xx != 0 {
            rgba.clear();
            rgba.reserve(geometry.size.bytes());
            let left = ox.min(end_x) as usize;
            if xx == 1 && yy == 1 && width == stride {
                let start = start_y as usize * stride * 4;
                rgba.extend_from_slice(&self.rgba[start..start + geometry.size.bytes()]);
                return Some(());
            }
            for y in 0..height {
                let row = (start_y + yy * y as isize) as usize;
                let start = (row * stride + left) * 4;
                let slice = &self.rgba[start..start + width * 4];
                if xx == 1 {
                    rgba.extend_from_slice(slice);
                } else {
                    for pixel in slice.as_chunks::<4>().0.iter().rev() {
                        rgba.extend_from_slice(pixel);
                    }
                }
            }
            return Some(());
        }

        let source = self.rgba.as_chunks::<4>().0;
        rgba.resize(geometry.size.bytes(), 0);
        let destination = rgba.as_chunks_mut::<4>().0;
        const TILE: usize = 32;
        for top in (0..height).step_by(TILE) {
            for left in (0..width).step_by(TILE) {
                for y in top..(top + TILE).min(height) {
                    let col = (start_x + yx * y as isize) as usize;
                    for x in left..(left + TILE).min(width) {
                        let row = (start_y + xy * x as isize) as usize;
                        destination[y * width + x] = source[row * stride + col];
                    }
                }
            }
        }
        Some(())
    }

    fn render_sampled(&self, geometry: Geometry, top: u32, size: Size, buffer: Vec<u8>) -> Self {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            // Feature detection covers both the calling thread and its scoped worker.
            let sample = |source: &Self, x, y| {
                source.sample_with(x, y, |pixels, fx, fy| unsafe {
                    simd::bilinear(pixels, fx, fy)
                })
            };
            if self.known_opaque {
                return self.render_sampled_with(geometry, top, size, buffer, sample);
            }
            return self.render_sampled_with(geometry, top, size, buffer, |source, x, y| {
                source.sample_with(x, y, |pixels, fx, fy| {
                    alpha_bilinear(pixels, fx, fy, |p, x, y| unsafe { simd::bilinear(p, x, y) })
                })
            });
        }
        self.render_sampled_with(geometry, top, size, buffer, Self::sample)
    }

    fn render_sampled_with(
        &self,
        geometry: Geometry,
        top: u32,
        size: Size,
        mut buffer: Vec<u8>,
        sample: impl Fn(&Self, SampleAxis, SampleAxis) -> [u8; 4] + Sync,
    ) -> Self {
        let bounds = geometry.source_bounds(self.size);
        let sample_axis = |axis: usize, value: f64| {
            let coordinate = value.clamp(bounds[0][axis], bounds[1][axis]) - 0.5;
            let last = [self.size.width - 1, self.size.height - 1][axis];
            SampleAxis::new(coordinate, last)
        };
        let rgba = if let Some(transposed) = Self::separable_axes(geometry) {
            let column_axis = usize::from(transposed);
            let row_axis = 1 - column_axis;
            let columns: Vec<_> = (0..geometry.size.width)
                .map(|x| {
                    sample_axis(
                        column_axis,
                        geometry.source_point(f64::from(x) + 0.5, 0.5)[column_axis],
                    )
                })
                .collect();
            let fill = |first_row: usize, destination: &mut [u8]| {
                for (y, row) in destination.chunks_exact_mut(columns.len() * 4).enumerate() {
                    let y = (top as usize + first_row + y) as f64 + 0.5;
                    let row_sample = sample_axis(row_axis, geometry.source_point(0.5, y)[row_axis]);
                    for (&column, pixel) in columns.iter().zip(row.as_chunks_mut::<4>().0) {
                        let (x, y) = if transposed {
                            (row_sample, column)
                        } else {
                            (column, row_sample)
                        };
                        *pixel = sample(self, x, y);
                    }
                }
            };
            buffer.resize(size.bytes(), 0);
            fill_sampled_rows(&mut buffer, size, fill);
            buffer
        } else {
            self.render_scalar(geometry, top..top + size.height, sample_axis)
        };
        Self {
            size,
            rgba,
            known_opaque: self.known_opaque,
        }
    }

    fn separable_axes(geometry: Geometry) -> Option<bool> {
        if geometry.dx[1] == 0.0 && geometry.dy[0] == 0.0 {
            Some(false)
        } else if geometry.dx[0] == 0.0 && geometry.dy[1] == 0.0 {
            Some(true)
        } else {
            None
        }
    }

    fn render_scalar(
        &self,
        geometry: Geometry,
        rows: std::ops::Range<u32>,
        sample_axis: impl Fn(usize, f64) -> SampleAxis,
    ) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(rows.len() * geometry.size.width as usize * 4);
        for y in rows {
            for x in 0..geometry.size.width {
                let [x, y] = geometry.source_point(f64::from(x) + 0.5, f64::from(y) + 0.5);
                rgba.extend_from_slice(&self.sample(sample_axis(0, x), sample_axis(1, y)));
            }
        }
        rgba
    }

    fn sample(&self, x: SampleAxis, y: SampleAxis) -> [u8; 4] {
        self.sample_with(x, y, |pixels, fx, fy| {
            alpha_bilinear(pixels, fx, fy, |[a, b, c, d], fx, fy| {
                std::array::from_fn(|channel| {
                    let upper = f64::from(a[channel]) * (1.0 - fx) + f64::from(b[channel]) * fx;
                    let lower = f64::from(c[channel]) * (1.0 - fx) + f64::from(d[channel]) * fx;
                    (upper * (1.0 - fy) + lower * fy).round() as u8
                })
            })
        })
    }

    fn sample_with(
        &self,
        x: SampleAxis,
        y: SampleAxis,
        interpolate: impl FnOnce([[u8; 4]; 4], f64, f64) -> [u8; 4],
    ) -> [u8; 4] {
        let pixels = self.rgba.as_chunks::<4>().0;
        let pixel = |x, y| pixels[y * self.size.width as usize + x];
        let a = pixel(x.low, y.low);
        let (fx, fy) = (x.fraction, y.fraction);
        if fx == 0.0 && fy == 0.0 {
            return a;
        }
        interpolate(
            [
                a,
                pixel(x.high, y.low),
                pixel(x.low, y.high),
                pixel(x.high, y.high),
            ],
            fx,
            fy,
        )
    }
}

fn alpha_bilinear(
    pixels: [[u8; 4]; 4],
    fx: f64,
    fy: f64,
    uniform_alpha: impl FnOnce([[u8; 4]; 4], f64, f64) -> [u8; 4],
) -> [u8; 4] {
    if pixels[1..].iter().all(|p| p[3] == pixels[0][3]) {
        return uniform_alpha(pixels, fx, fy);
    }
    // Interpolate associated colors, then return straight RGBA for the document.
    let weights = [
        (1.0 - fx) * (1.0 - fy),
        fx * (1.0 - fy),
        (1.0 - fx) * fy,
        fx * fy,
    ];
    let mut rgb = [0.0; 3];
    let mut alpha = 0.0;
    for (pixel, weight) in pixels.into_iter().zip(weights) {
        let contribution = weight * f64::from(pixel[3]);
        alpha += contribution;
        for i in 0..3 {
            rgb[i] += contribution * f64::from(pixel[i]);
        }
    }
    if alpha == 0.0 {
        return [0; 4];
    }
    let [r, g, b] = rgb.map(|sum| (sum / alpha).round() as u8);
    [r, g, b, alpha.round() as u8]
}

fn fill_sampled_rows(rgba: &mut [u8], size: Size, fill: impl Fn(usize, &mut [u8]) + Sync) {
    if rgba.is_empty() {
        return;
    }
    // Share one extra worker across concurrent exports and preview jobs.
    static RESAMPLE_WORKER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    if rgba.len() >= 2_000_000 * 4
        && size.height > 1
        && std::thread::available_parallelism().is_ok_and(|count| count.get() >= 4)
        && let Ok(_worker) = RESAMPLE_WORKER.try_lock()
    {
        let middle = size.height as usize / 2;
        let (first, second) = rgba.split_at_mut(middle * size.width as usize * 4);
        std::thread::scope(|scope| {
            scope.spawn(|| fill(0, first));
            fill(middle, second);
        });
    } else {
        fill(0, rgba);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Adjustments {
    pub brightness: i8,
    pub contrast: i8,
}

impl Adjustments {
    pub const LIMIT: i8 = 100;

    pub fn coefficients(self) -> [f32; 4] {
        let gain = (f32::from(self.contrast) / 100.0).exp2();
        let offset = 0.5 + f32::from(self.brightness) / 100.0;
        [gain, offset, f32::from(self != Self::default()), 0.0]
    }

    fn apply(self, pixels: &mut Pixels) {
        if self == Self::default() {
            return;
        }
        let [gain, offset, ..] = self.coefficients();
        let lut: [u8; 256] = std::array::from_fn(|value| {
            let adjusted = (value as f32 / 255.0 - 0.5) * gain + offset;
            (adjusted.clamp(0.0, 1.0) * 255.0 + 0.5).floor() as u8
        });
        for pixel in pixels.rgba.as_chunks_mut::<4>().0 {
            for channel in &mut pixel[..3] {
                *channel = lut[usize::from(*channel)];
            }
        }
    }
}

pub struct ImageSnapshot {
    source: Arc<Pixels>,
    geometry: Geometry,
    adjustments: Adjustments,
    annotations: Vec<Arc<Annotation>>,
}

impl ImageSnapshot {
    fn unedited(&self) -> bool {
        self.geometry == Geometry::new(self.source.size)
            && self.annotations.is_empty()
            && self.adjustments == Adjustments::default()
    }

    pub fn large_edited_size(&self) -> Option<Size> {
        (self.geometry.size.bytes() > 32 * 1024 * 1024 && !self.unedited())
            .then_some(self.geometry.size)
    }

    pub fn write_strips(&self, writer: &mut impl std::io::Write) -> std::io::Result<()> {
        const HEIGHT: u32 = 64;
        let marks: Vec<_> = self
            .annotations
            .iter()
            .filter_map(|mark| mark.prepare(self.geometry))
            .collect();
        let rows = self.geometry.size.height;
        let mut buffer = Vec::new();
        for top in (0..rows).step_by(HEIGHT as usize) {
            let mut image =
                self.source
                    .render_rows(self.geometry, top, HEIGHT.min(rows - top), buffer);
            self.adjustments.apply(&mut image);
            for mark in &marks {
                mark.composite(&mut image, top, rows);
            }
            writer.write_all(&image.rgba)?;
            buffer = image.rgba;
        }
        Ok(())
    }

    pub fn render(&self) -> Cow<'_, Pixels> {
        if self.unedited() {
            return Cow::Borrowed(&self.source);
        }
        let mut image = self.source.render(self.geometry);
        self.adjustments.apply(&mut image);
        for mark in &self.annotations {
            if let Some(mark) = mark.prepare(self.geometry) {
                mark.composite(&mut image, 0, self.geometry.size.height);
            }
        }
        Cow::Owned(image)
    }
}

struct Revision {
    id: u64,
    geometry: Geometry,
    adjustments: Adjustments,
    annotation: Option<Arc<Annotation>>,
}

pub struct Document {
    pub source: Arc<Pixels>,
    history: Vec<Revision>,
    cursor: usize,
    next_revision: u64,
    saved_revision: u64,
}

impl Document {
    pub fn new(source: Pixels) -> Self {
        Self {
            history: vec![Revision {
                id: 0,
                geometry: Geometry::new(source.size),
                adjustments: Adjustments::default(),
                annotation: None,
            }],
            source: Arc::new(source),
            cursor: 0,
            next_revision: 1,
            saved_revision: 0,
        }
    }

    pub fn geometry(&self) -> Geometry {
        self.history[self.cursor].geometry
    }

    pub fn adjustments(&self) -> Adjustments {
        self.history[self.cursor].adjustments
    }

    pub fn adjust(&mut self, adjustments: Adjustments) {
        if self.adjustments() != adjustments {
            self.push_revision(self.geometry(), adjustments, None);
        }
    }
    pub fn revision(&self) -> u64 {
        self.history[self.cursor].id
    }
    pub fn modified(&self) -> bool {
        self.revision() != self.saved_revision
    }
    pub fn mark_saved(&mut self, revision: u64) {
        self.saved_revision = revision;
    }

    pub fn edit(&mut self, edit: Edit) -> bool {
        let previous = self.geometry();
        let Some(next) = previous
            .apply(edit)
            .filter(|geometry| *geometry != previous)
        else {
            return false;
        };
        self.push_revision(next, self.adjustments(), None);
        true
    }

    pub fn annotate(&mut self, annotation: Annotation) {
        self.push_revision(
            self.geometry(),
            self.adjustments(),
            Some(Arc::new(annotation)),
        );
    }

    pub fn annotations(&self) -> impl Iterator<Item = (u64, &Annotation)> + Clone {
        self.history[..=self.cursor].iter().filter_map(|revision| {
            revision
                .annotation
                .as_deref()
                .map(|annotation| (revision.id, annotation))
        })
    }

    pub fn snapshot(&self) -> ImageSnapshot {
        ImageSnapshot {
            source: self.source.clone(),
            geometry: self.geometry(),
            adjustments: self.adjustments(),
            annotations: self.history[..=self.cursor]
                .iter()
                .filter_map(|revision| revision.annotation.clone())
                .collect(),
        }
    }

    fn push_revision(
        &mut self,
        geometry: Geometry,
        adjustments: Adjustments,
        annotation: Option<Arc<Annotation>>,
    ) {
        self.history.truncate(self.cursor + 1);
        self.history.push(Revision {
            id: self.next_revision,
            geometry,
            adjustments,
            annotation,
        });
        self.next_revision += 1;
        self.cursor += 1;
    }

    pub fn undo(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor -= 1;
        true
    }

    pub fn redo(&mut self) -> bool {
        if self.cursor + 1 == self.history.len() {
            return false;
        }
        self.cursor += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_is_one_revision_preserves_alpha_and_runs_before_annotations() {
        use crate::annotation::Ink;
        use egui::{Color32, pos2};

        let size = Size::checked(8, 8).unwrap();
        let mut document = Document::new(Pixels::new(size, [0, 128, 255, 99].repeat(64)).unwrap());
        document.adjust(Adjustments::default());
        assert!(matches!(document.snapshot().render(), Cow::Borrowed(_)));
        assert_eq!(document.revision(), 0);

        let tone = Adjustments {
            brightness: 10,
            contrast: 100,
        };
        document.adjust(tone);
        let adjusted = document.revision();
        document.adjust(tone);
        assert_eq!(document.revision(), adjusted);
        assert_eq!(document.snapshot().render().rgba[..4], [0, 154, 255, 99]);

        let ink = Color32::from_rgb(12, 45, 78);
        document.annotate(
            Annotation::pen(
                document.geometry(),
                &[pos2(4.0, 4.0)],
                Ink {
                    color: ink,
                    size: 5.0,
                },
            )
            .unwrap(),
        );
        document.edit(Edit::RotateClockwise);
        assert_eq!(document.adjustments(), tone);
        let snapshot = document.snapshot();
        let center = (4 * 8 + 4) * 4;
        assert_eq!(
            snapshot.render().rgba[center..center + 4],
            [12, 45, 78, 255]
        );
        assert_eq!(snapshot.render().rgba[..4], [0, 154, 255, 99]);
        for _ in 0..3 {
            assert!(document.undo());
        }
        assert_eq!(document.adjustments(), Adjustments::default());
        assert!(document.redo());
        assert_eq!(document.adjustments(), tone);
        assert!(document.modified());
    }

    fn fixture() -> Document {
        let size = Size::checked(3, 2).unwrap();
        let pixels = (1..=6).flat_map(|n| [n, 0, 0, 255]).collect();
        Document::new(Pixels::new(size, pixels).unwrap())
    }

    fn scalar_reference(source: &Pixels, geometry: Geometry) -> Vec<u8> {
        let bounds = geometry.source_bounds(source.size);
        source.render_scalar(geometry, 0..geometry.size.height, |axis, value| {
            let last = [source.size.width - 1, source.size.height - 1][axis];
            SampleAxis::new(value.clamp(bounds[0][axis], bounds[1][axis]) - 0.5, last)
        })
    }

    #[test]
    fn crop_ratio_change_keeps_a_drawn_selection_in_bounds_and_free_preserves_it() {
        let bounds = Size::checked(120, 90).unwrap();
        let mut crop = CropSelection::new(bounds, None).unwrap();
        crop.drag([20, 20], [100.0, 75.0], bounds);
        crop.set_ratio(Some(AspectRatio::parse("1:1").unwrap()), bounds)
            .unwrap();
        assert_eq!(
            crop.rect,
            Crop {
                x: 32,
                y: 20,
                size: Size::checked(55, 55).unwrap()
            }
        );
        assert!(!crop.awaiting_draw());
        let rect = crop.rect;
        assert!(
            crop.set_ratio(Some(AspectRatio::parse("121:1").unwrap()), bounds)
                .is_err()
        );
        crop.set_ratio(None, bounds).unwrap();
        assert_eq!(crop.rect, rect);
    }

    #[test]
    fn resize_ignores_color_under_zero_alpha() {
        let source = Pixels::new(
            Size::checked(2, 1).unwrap(),
            vec![255, 0, 0, 255, 0, 0, 255, 0],
        )
        .unwrap();
        let small = Geometry::new(source.size)
            .apply(Edit::Resize(Size::checked(1, 1).unwrap()))
            .unwrap();
        assert_eq!(source.render(small).rgba, [255, 0, 0, 128]);
        assert_eq!(scalar_reference(&source, small), [255, 0, 0, 128]);
    }

    #[test]
    fn large_rotated_resize_matches_scalar_across_the_band_boundary() {
        let source = fixture().source;
        let geometry = Geometry::new(source.size)
            .apply(Edit::RotateClockwise)
            .unwrap()
            .apply(Edit::Resize(Size::checked(1001, 2001).unwrap()))
            .unwrap();
        assert_eq!(
            source.render(geometry).rgba,
            scalar_reference(&source, geometry)
        );
    }

    #[test]
    fn integer_transforms_match_the_sampler() {
        let size = Size::checked(39, 35).unwrap();
        let source = Pixels::new(
            size,
            (0..size.bytes()).map(|i| (i ^ (i >> 7)) as u8).collect(),
        )
        .unwrap();
        let mut geometry = Geometry::new(size);
        for _ in 0..4 {
            for transform in [geometry, geometry.apply(Edit::FlipHorizontal).unwrap()] {
                for (x, y) in [(0, 0), (2, 1), (transform.size.width - 1, 0)] {
                    let crop = Crop {
                        x,
                        y,
                        size: Size::checked(transform.size.width - x, transform.size.height - y)
                            .unwrap(),
                    };
                    let cropped = transform.apply(Edit::Crop(crop)).unwrap();
                    let mut fast = Vec::new();
                    source.copy_integer_geometry(cropped, &mut fast).unwrap();
                    assert_eq!(fast, scalar_reference(&source, cropped));
                    let resized = cropped
                        .apply(Edit::Resize(Size::checked(17, 23).unwrap()))
                        .unwrap();
                    assert_eq!(
                        source.render(resized).rgba,
                        scalar_reference(&source, resized)
                    );
                }
            }
            geometry = geometry.apply(Edit::RotateClockwise).unwrap();
        }
    }

    #[test]
    fn locked_crop_stays_in_bounds_and_preserves_ratio_when_dragged_or_resized() {
        let bounds = Size::checked(101, 87).unwrap();
        let ratio = AspectRatio::parse("16:9").unwrap();
        let mut selection = CropSelection::new(bounds, Some(ratio)).unwrap();
        assert_eq!(
            selection.rect,
            Crop {
                x: 2,
                y: 16,
                size: Size {
                    width: 96,
                    height: 54
                }
            }
        );
        assert!(CropSelection::new(Size::checked(15, 9).unwrap(), Some(ratio)).is_err());

        for (anchor, pointer) in [
            ([0, 0], [99.0, 86.0]),
            ([101, 87], [-10.0, -5.0]),
            ([100, 1], [106.0, -10.0]),
            ([30, 20], [30.0, 20.0]),
        ] {
            selection.drag(anchor, pointer, bounds);
            for (dx, dy, resize) in [
                (0, 0, false),
                (-10, -10, false),
                (1, 0, true),
                (0, -1, true),
            ] {
                selection.nudge(dx, dy, bounds, resize, 1);
                let crop = selection.rect;
                assert_eq!(crop.size.width * 9, crop.size.height * 16);
                assert!(crop.size.width >= 16 && crop.size.height >= 9);
                assert!(crop.x + crop.size.width <= bounds.width);
                assert!(crop.y + crop.size.height <= bounds.height);
            }
        }
    }

    #[test]
    fn acceleration_applies_to_whole_aspect_ratio_steps() {
        let bounds = Size::checked(400, 300).unwrap();
        let mut selection =
            CropSelection::new(bounds, Some(AspectRatio::parse("16:9").unwrap())).unwrap();
        selection.drag([0, 0], [32.0, 18.0], bounds);
        selection.nudge(1, 0, bounds, true, 4);
        assert_eq!(
            selection.rect.size,
            Size {
                width: 96,
                height: 54
            }
        );
        selection.nudge(-1, 0, bounds, true, 12);
        assert_eq!(
            selection.rect.size,
            Size {
                width: 16,
                height: 9
            }
        );
        selection.nudge(-1, 0, bounds, false, 12);
        assert_eq!(selection.rect.x, 0);
    }

    #[test]
    fn rotation_then_crop_uses_document_coordinates() {
        let mut doc = fixture();
        doc.edit(Edit::RotateClockwise);
        doc.edit(Edit::Crop(Crop {
            x: 0,
            y: 1,
            size: Size {
                width: 2,
                height: 2,
            },
        }));
        let result = doc.source.render(doc.geometry());
        assert_eq!(
            result
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| pixel[0])
                .collect::<Vec<_>>(),
            [5, 2, 6, 3]
        );
        assert!(doc.undo());
        assert_eq!(
            doc.geometry().size,
            Size {
                width: 2,
                height: 3
            }
        );
        assert!(doc.redo());
        assert_eq!(doc.geometry().size, result.size);
    }

    #[test]
    fn save_completion_does_not_mark_newer_edits_as_saved() {
        let mut doc = fixture();
        doc.edit(Edit::FlipHorizontal);
        let revision = doc.revision();
        doc.edit(Edit::FlipVertical);
        doc.mark_saved(revision);
        assert!(doc.modified());
        doc.undo();
        assert!(!doc.modified());
        doc.edit(Edit::FlipVertical);
        assert!(doc.modified());
        assert!(!doc.redo());
    }

    #[test]
    fn scaling_a_crop_does_not_sample_surrounding_pixels() {
        let mut doc = fixture();
        doc.edit(Edit::Crop(Crop {
            x: 1,
            y: 0,
            size: Size {
                width: 1,
                height: 1,
            },
        }));
        doc.edit(Edit::Resize(Size {
            width: 4,
            height: 2,
        }));
        assert!(
            doc.source
                .render(doc.geometry())
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [2, 0, 0, 255])
        );
    }
}
