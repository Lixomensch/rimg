use std::{
    io::{BufRead, Read},
    path::Path,
};

use image::ImageFormat;

use super::Format;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputFormat {
    Png,
    Jpeg,
    WebP,
    Bmp,
    Ico,
    Jxl,
    Tiff,
    Tga,
    Svg,
    Gif,
    Avif,
    Heif,
}

impl InputFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::WebP => "WebP",
            Self::Bmp => "BMP",
            Self::Ico => "ICO",
            Self::Jxl => "JPEG XL",
            Self::Tiff => "TIFF",
            Self::Tga => "TGA",
            Self::Svg => "SVG",
            Self::Gif => "GIF",
            Self::Avif => "AVIF",
            Self::Heif => "HEIF",
        }
    }

    pub fn export_default(self) -> Format {
        match self {
            Self::Jpeg => Format::Jpeg,
            Self::WebP => Format::WebP,
            _ => Format::Png,
        }
    }

    pub fn title_suffix(self) -> &'static str {
        match self {
            Self::Tiff => " [TIFF · Page 1]",
            Self::Avif => " [AVIF · Primary image]",
            Self::Heif => " [HEIF · Primary image]",
            Self::Gif => " [GIF · View only]",
            _ => "",
        }
    }

    pub fn raster(self) -> Option<ImageFormat> {
        Some(match self {
            Self::Png => ImageFormat::Png,
            Self::Jpeg => ImageFormat::Jpeg,
            Self::WebP => ImageFormat::WebP,
            Self::Bmp => ImageFormat::Bmp,
            Self::Ico => ImageFormat::Ico,
            Self::Tiff => ImageFormat::Tiff,
            Self::Tga => ImageFormat::Tga,
            _ => return None,
        })
    }
}

pub const MIME_TYPES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/bmp",
    "image/vnd.microsoft.icon",
    #[cfg(feature = "jxl")]
    "image/jxl",
    "image/tiff",
    "image/x-tga",
    "image/x-targa",
    "image/svg+xml",
    "image/gif",
    #[cfg(feature = "heif")]
    "image/avif",
    #[cfg(feature = "heif")]
    "image/heic",
    #[cfg(feature = "heif")]
    "image/heif",
    #[cfg(feature = "heif")]
    "image/avif-sequence",
    #[cfg(feature = "heif")]
    "image/heic-sequence",
    #[cfg(feature = "heif")]
    "image/heif-sequence",
];

const PROBE_BYTES: usize = 8192;

pub fn detect(reader: &mut impl BufRead, path: &Path) -> Result<InputFormat, String> {
    let head = reader.fill_buf().map_err(super::message)?;
    if head.starts_with(b"\xff\x0a") || head.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n") {
        return Ok(InputFormat::Jxl);
    }
    if head.starts_with(b"\0\0\x01\0") {
        return Ok(InputFormat::Ico);
    }
    if let Some(format) = detect_heif(head) {
        return Ok(format);
    }
    if head.starts_with(b"II+\0") || head.starts_with(b"MM\0+") {
        return Ok(InputFormat::Tiff);
    }
    if let Ok(format) = image::guess_format(head) {
        return match format {
            ImageFormat::Png => Ok(InputFormat::Png),
            ImageFormat::Jpeg => Ok(InputFormat::Jpeg),
            ImageFormat::WebP => Ok(InputFormat::WebP),
            ImageFormat::Bmp => Ok(InputFormat::Bmp),
            ImageFormat::Tiff => Ok(InputFormat::Tiff),
            ImageFormat::Gif => Ok(InputFormat::Gif),
            ImageFormat::Avif => Ok(InputFormat::Avif),
            _ => Err(format!("Unsupported image format: {format:?}.")),
        };
    }
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    if svg_root(&head[..head.len().min(PROBE_BYTES)]) || extension.eq_ignore_ascii_case("svg") {
        return Ok(InputFormat::Svg);
    }
    if extension.eq_ignore_ascii_case("tga") {
        return Ok(InputFormat::Tga);
    }
    Err("Unrecognized image format. Use rimg --mime-types to see supported inputs.".into())
}

// ISO BMFF identifies its format with a major brand and optional compatible
// brands. Choose AVIF over generic HEIF when both appear.
fn detect_heif(head: &[u8]) -> Option<InputFormat> {
    if head.get(4..8)? != b"ftyp" {
        return None;
    }
    let size32 = u32::from_be_bytes(head[..4].try_into().ok()?);
    let (offset, size) = match size32 {
        0 => (8, head.len()),
        1 => (
            16,
            usize::try_from(u64::from_be_bytes(head.get(8..16)?.try_into().ok()?)).ok()?,
        ),
        n => (8, n as usize),
    };
    if size < offset + 8 {
        return None;
    }
    let major: &[u8; 4] = head.get(offset..offset + 4)?.try_into().ok()?;
    let compatible = head.get(offset + 8..size.min(head.len()))?;
    let brands = || std::iter::once(major).chain(compatible.as_chunks::<4>().0.iter());
    if brands().any(|b| matches!(b, b"avif" | b"avis")) {
        Some(InputFormat::Avif)
    } else if brands().any(|b| {
        matches!(
            b,
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1" | b"miaf"
        )
    }) {
        Some(InputFormat::Heif)
    } else {
        None
    }
}

fn svg_root(mut head: &[u8]) -> bool {
    head = head.strip_prefix(b"\xef\xbb\xbf").unwrap_or(head);
    // Keep the probe bounded and recognize XML declarations and comments.
    loop {
        head = head.trim_ascii_start();
        let (body, end): (&[u8], &[u8]) = if let Some(rest) = head.strip_prefix(b"<!--") {
            (rest, b"-->")
        } else if let Some(rest) = head.strip_prefix(b"<?") {
            (rest, b"?>")
        } else {
            break;
        };
        let Some(pos) = body.windows(end.len()).position(|bytes| bytes == end) else {
            return false;
        };
        head = &body[pos + end.len()..];
    }
    let Some(tag) = head.strip_prefix(b"<") else {
        return false;
    };
    let name_end = tag
        .iter()
        .position(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
        .unwrap_or(tag.len());
    tag[..name_end].rsplit(|b| *b == b':').next() == Some(b"svg")
}

pub fn read_bounded(mut reader: impl Read, max_bytes: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .by_ref()
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(super::message)?;
    if bytes.len() as u64 > max_bytes {
        return Err("The encoded file exceeds the input size limit.".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detection_prefers_signatures_and_identifies_xml_and_compatible_brands() {
        let mut png = &b"\x89PNG\r\n\x1a\n"[..];
        assert_eq!(
            detect(&mut png, Path::new("fake.tga")).unwrap(),
            InputFormat::Png
        );
        let mut bigtiff = &b"II+\0\x08\0\0\0"[..];
        assert_eq!(
            detect(&mut bigtiff, Path::new("big.tif")).unwrap(),
            InputFormat::Tiff
        );
        let mut xml = &b"\xef\xbb\xbf<?xml version='1.0'?><!-- x --><s:svg xmlns:s='http://www.w3.org/2000/svg'/>"[..];
        assert_eq!(
            detect(&mut xml, Path::new("no-extension")).unwrap(),
            InputFormat::Svg
        );
        let mut avif = &b"\0\0\0\x18ftypmif1\0\0\0\0heicavif"[..];
        assert_eq!(
            detect(&mut avif, Path::new("photo")).unwrap(),
            InputFormat::Avif
        );
        let mut generic_heif = &b"\0\0\0\x18ftypisom\0\0\0\0mp41mif1"[..];
        assert_eq!(
            detect(&mut generic_heif, Path::new("photo")).unwrap(),
            InputFormat::Heif
        );
    }
}
