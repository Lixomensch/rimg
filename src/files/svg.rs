use std::{
    io::{Cursor, Read},
    sync::{Mutex, OnceLock},
};

use image::{ImageDecoder, ImageFormat, ImageReader};
use resvg::{tiny_skia, usvg};

use super::{input::read_bounded, message};
use crate::document::{Pixels, Size};

const MAX_SVG_BYTES: u64 = 16 * 1024 * 1024;
const MAX_EMBEDDED_PIXELS: u64 = 8_000_000;

pub fn decode(reader: impl Read) -> Result<Pixels, String> {
    let bytes = read_bounded(reader, MAX_SVG_BYTES)?;
    let xml = std::str::from_utf8(&bytes).map_err(message)?;
    static FONTS: OnceLock<usvg::FontdbResolver> = OnceLock::new();
    let used_pixels = Mutex::new(0_u64);
    let embedded = usvg::ImageHrefResolver::default_data_resolver();
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, data, options, resolvers| {
                let format = image::guess_format(&data).ok()?;
                let mime = match format {
                    ImageFormat::Png => "image/png",
                    ImageFormat::Jpeg => "image/jpeg",
                    ImageFormat::Gif => "image/gif",
                    ImageFormat::WebP => "image/webp",
                    _ => return None,
                };
                let decoder = ImageReader::with_format(Cursor::new(data.as_slice()), format)
                    .into_decoder()
                    .ok()?;
                let (width, height) = decoder.dimensions();
                let pixels = u64::from(width) * u64::from(height);
                Size::checked(width, height).ok()?;
                {
                    let mut used = used_pixels.lock().ok()?;
                    *used = used
                        .checked_add(pixels)
                        .filter(|total| *total <= MAX_EMBEDDED_PIXELS)?;
                }
                drop(decoder);
                embedded(mime, data, options, resolvers)
            }),
            resolve_string: Box::new(|_, _, _| None),
        },
        font: FONTS.get_or_init(|| {
            usvg::FontdbResolver::new(|| {
                let mut db = usvg::fontdb::Database::new();
                db.load_system_fonts();
                let families: Vec<_> = db
                    .faces()
                    .flat_map(|face| face.families.iter())
                    .map(|(name, _)| name.clone())
                    .collect();
                if let Some(fallback) = ["Noto Sans", "DejaVu Sans", "Liberation Sans"]
                    .into_iter()
                    .find(|name| families.iter().any(|family| family == name))
                    .or_else(|| families.first().map(String::as_str))
                {
                    db.set_sans_serif_family(fallback);
                    db.set_serif_family(fallback);
                }
                db
            })
        }),
    };
    // from_str intentionally accepts plain XML only. SVGZ requires a separate
    // bounded decompression path before it can be advertised.
    let tree = usvg::Tree::from_str(xml, &usvg::Options::default(), &resolvers).map_err(message)?;
    let size = tree.size().to_int_size();
    let size = Size::checked(size.width(), size.height())?;
    let mut canvas = tiny_skia::Pixmap::new(size.width, size.height)
        .ok_or("Could not allocate the SVG canvas.")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut canvas.as_mut(),
    );
    Pixels::new(size, canvas.take_demultiplied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_keeps_straight_alpha_and_ignores_external_images() {
        let fixture = tempfile::NamedTempFile::with_suffix(".svg").unwrap();
        std::fs::write(
            fixture.path(),
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="1">
            <rect width="2" height="1" fill="lime"/>
            </svg>"#,
        )
        .unwrap();
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="3" height="1">
            <rect width="1" height="1" fill="red" fill-opacity="0.5"/>
            <image x="1" width="2" height="1" href="{}"/>
            </svg>"#,
            fixture.path().display()
        );
        let pixels = decode(svg.as_bytes()).unwrap();
        assert_eq!(pixels.size, Size::checked(3, 1).unwrap());
        assert_eq!(pixels.rgba, [255, 0, 0, 128, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn oversized_svg_is_rejected() {
        assert!(
            decode(&b"<svg xmlns='http://www.w3.org/2000/svg' width='90000' height='90000'/>"[..])
                .is_err()
        );
    }
}
