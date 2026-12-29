#[cfg(test)]
use super::DEFAULT_JPEG_QUALITY;
use super::{
    Format, GifStream, InputFormat,
    color::{self, Embedded, PngColor, Still},
    input, message,
};
use crate::{
    document::{ImageSnapshot, MAX_DIMENSION, Pixels, Size},
    profile::Stage,
};
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageReader, Limits,
    codecs::{
        jpeg::JpegEncoder,
        png::{CompressionType, FilterType, PngEncoder},
        webp::WebPEncoder,
    },
};
use std::{
    borrow::Cow,
    fs::{File, Metadata},
    io::{BufReader, BufWriter, Seek, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

pub enum OpenedImage {
    Still(Pixels, SourceInfo),
    Gif(GifStream, SourceInfo),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alpha {
    Opaque,
    OpaqueChannel,
    Transparent,
}

pub struct SourceInfo {
    pub filename: String,
    pub format: InputFormat,
    pub dimensions: Size,
    pub oriented: Size,
    pub bytes: Option<u64>,
    pub alpha: Alpha,
    pub color: String,
}

pub fn open(path: &Path) -> Result<OpenedImage, String> {
    // A FIFO can wait forever for a writer, even before metadata is available.
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(message)?;
    let metadata = file.metadata().map_err(message)?;
    if !metadata.is_file() {
        return Err("Choose a regular image file.".into());
    }
    let bytes = Some(metadata.len());
    let mut reader = BufReader::new(file);
    let format = input::detect(&mut reader, path)?;
    let source = |dimensions, oriented, alpha, color| SourceInfo {
        filename: path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned(),
        format,
        dimensions,
        oriented,
        bytes,
        alpha,
        color,
    };
    let mut still = match format {
        InputFormat::Gif => {
            let stream = GifStream::open(reader)?;
            let size = stream.size();
            return Ok(OpenedImage::Gif(
                stream,
                source(
                    size,
                    size,
                    Alpha::Opaque,
                    "GIF palette · assumed sRGB".into(),
                ),
            ));
        }
        InputFormat::Svg => {
            let pixels = super::svg::decode(reader)?;
            Still {
                dimensions: pixels.size,
                pixels,
                has_alpha: true,
                color: "SVG rasterization (sRGB)".into(),
            }
        }
        InputFormat::Avif | InputFormat::Heif => {
            #[cfg(feature = "heif")]
            {
                super::heif::decode(reader, format)?
            }
            #[cfg(not(feature = "heif"))]
            return Err("This Rimg build lacks the optional HEIF/AVIF decoder.".into());
        }
        InputFormat::Jxl => {
            #[cfg(feature = "jxl")]
            {
                if bytes.is_some_and(|size| size > super::jxl::MAX_INPUT_BYTES) {
                    return Err("The encoded JPEG XL exceeds the input size limit.".into());
                }
                super::jxl::decode(reader)?
            }
            #[cfg(not(feature = "jxl"))]
            return Err("This Rimg build lacks JPEG XL support. Build with --features jxl.".into());
        }
        _ => decode_raster(reader, format)?,
    };
    let alpha = if !still.has_alpha {
        Alpha::Opaque
    } else if Stage::measure("alpha_scan", || color::has_transparency(&still.pixels)) {
        Alpha::Transparent
    } else if format == InputFormat::Svg {
        Alpha::Opaque
    } else {
        Alpha::OpaqueChannel
    };
    still.pixels.known_opaque = alpha != Alpha::Transparent;
    let info = source(still.dimensions, still.pixels.size, alpha, still.color);
    Ok(OpenedImage::Still(still.pixels, info))
}

#[cfg(test)]
fn decode(path: &Path) -> Result<(Pixels, Format), String> {
    match open(path)? {
        OpenedImage::Still(pixels, info) => Ok((pixels, info.format.export_default())),
        OpenedImage::Gif(..) => Err("Expected a still image.".into()),
    }
}

// Decode common JPEGs straight into the document buffer. Leave other color
// models and EXIF transforms to the generic path after probing the headers.
fn jpeg_rgba(reader: &mut BufReader<File>) -> Result<Option<Still>, String> {
    use image::metadata::Orientation;
    use zune_jpeg::{
        JpegDecoder,
        zune_core::{colorspace::ColorSpace, options::DecoderOptions},
    };

    let options = DecoderOptions::default()
        .set_strict_mode(false)
        .set_max_width(MAX_DIMENSION as usize)
        .set_max_height(MAX_DIMENSION as usize)
        .jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(reader, options);
    decoder.decode_headers().map_err(message)?;
    let info = decoder.info().ok_or("Missing JPEG header")?;
    let dimensions = Size::checked(info.width.into(), info.height.into())?;
    if info.pixel_density != 8
        || info.components != 3
        || decoder.input_colorspace() != Some(ColorSpace::YCbCr)
        || decoder
            .exif()
            .and_then(|data| Orientation::from_exif_chunk(data))
            .is_some_and(|orientation| orientation != Orientation::NoTransforms)
    {
        return Ok(None);
    }
    let (profile, color) = Stage::measure("color_profile", || {
        Ok::<_, String>(
            match decoder
                .icc_profile()
                .as_deref()
                .map(color::embedded_icc)
                .transpose()?
            {
                Some(Embedded::Profile(profile, label)) => (Some(profile), label),
                Some(Embedded::Srgb) => (None, "sRGB (ICC)".into()),
                Some(Embedded::Invalid) => (None, color::BAD_ICC.into()),
                None => (None, color::ASSUMED_SRGB.into()),
            },
        )
    })?;
    let mut rgba = vec![0; dimensions.bytes()];
    Stage::measure("codec_decode", || decoder.decode_into(&mut rgba)).map_err(message)?;
    let mut pixels = Pixels::new(dimensions, rgba)?;
    if let Some(profile) = profile {
        Stage::measure("color_normalize", || {
            color::normalize(&mut pixels, &profile, false)
        })?;
    }
    Ok(Some(Still {
        pixels,
        dimensions,
        has_alpha: false,
        color,
    }))
}

fn decode_raster(mut reader: BufReader<File>, format: InputFormat) -> Result<Still, String> {
    if format == InputFormat::Jpeg {
        if let Some(still) = jpeg_rgba(&mut reader)? {
            return Ok(still);
        }
        reader.rewind().map_err(message)?;
    }
    let png = (format == InputFormat::Png)
        .then(|| PngColor::read(&mut reader))
        .transpose()?;
    let mut reader =
        ImageReader::with_format(reader, format.raster().expect("raster input format"));
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    const MAX_DECODE_BYTES: u64 = 512 * 1024 * 1024;
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(message)?;
    let (width, height) = decoder.dimensions();
    let dimensions = Size::checked(width, height)?;
    if decoder.total_bytes() > MAX_DECODE_BYTES {
        return Err("The decoded image exceeds the working memory limit.".into());
    }
    let orientation = decoder.orientation().map_err(message)?;
    let source_type = decoder.color_type();
    let gray = matches!(
        source_type,
        image::ColorType::L8
            | image::ColorType::La8
            | image::ColorType::L16
            | image::ColorType::La16
    );
    let (profile, color) = Stage::measure("color_profile", || {
        if let Some((profile, label)) = png.as_ref().map(PngColor::cicp).transpose()?.flatten() {
            return Ok::<_, String>((profile.map(Box::new), label.to_owned()));
        }
        let invalid_icc = match decoder.icc_profile() {
            Ok(Some(bytes)) => match color::embedded_icc(&bytes)? {
                Embedded::Srgb => return Ok((None, "sRGB (ICC)".into())),
                Embedded::Profile(profile, label) => return Ok((Some(profile), label)),
                Embedded::Invalid => true,
            },
            Ok(None) => png.as_ref().is_some_and(PngColor::has_icc),
            Err(_) => true,
        };
        let (profile, label) = png
            .as_ref()
            .map(PngColor::legacy)
            .transpose()?
            .unwrap_or((None, color::ASSUMED_SRGB));
        let label = if invalid_icc && label == color::ASSUMED_SRGB {
            color::BAD_ICC.into()
        } else if invalid_icc {
            format!("Invalid ICC profile · using {label}")
        } else {
            label.into()
        };
        Ok((profile.map(Box::new), label))
    })?;
    let mut image =
        Stage::measure("codec_decode", || DynamicImage::from_decoder(decoder)).map_err(message)?;
    Stage::measure("orientation", || image.apply_orientation(orientation));
    let size = Size::checked(image.width(), image.height())?;
    let high_depth = matches!(
        source_type,
        image::ColorType::Rgb16
            | image::ColorType::Rgba16
            | image::ColorType::L16
            | image::ColorType::La16
    );
    let pixels = match (profile, high_depth) {
        (Some(profile), true) => {
            let rgba = Stage::measure("rgba_conversion", || image.into_rgba16().into_raw());
            let rgba = Stage::measure("color_normalize", || {
                color::normalize_16(rgba, size.width, &profile, gray)
            })?;
            Pixels::new(size, rgba)?
        }
        (profile, _) => {
            let rgba = Stage::measure("rgba_conversion", || into_rgba(image));
            let mut pixels = Pixels::new(size, rgba)?;
            if let Some(profile) = profile {
                Stage::measure("color_normalize", || {
                    color::normalize(&mut pixels, &profile, gray)
                })?;
            }
            pixels
        }
    };
    Ok(Still {
        pixels,
        dimensions,
        has_alpha: source_type.has_alpha(),
        color,
    })
}

fn into_rgba(image: DynamicImage) -> Vec<u8> {
    match image {
        DynamicImage::ImageRgb8(rgb) => {
            let source = rgb.into_raw();
            let mut rgba = vec![255; source.len() / 3 * 4];
            for (from, to) in source
                .as_chunks::<3>()
                .0
                .iter()
                .zip(rgba.as_chunks_mut::<4>().0)
            {
                to[..3].copy_from_slice(from);
            }
            rgba
        }
        other => other.into_rgba8().into_raw(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileVersion {
    device: u64,
    inode: u64,
    length: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl FileVersion {
    fn from_metadata(meta: Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            length: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }

    pub fn read(path: &Path) -> Result<Option<Self>, String> {
        match path.symlink_metadata() {
            Ok(meta) if meta.is_file() => Ok(Some(Self::from_metadata(meta))),
            Ok(_) => Err("Choose a regular file as the destination.".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(message(error)),
        }
    }
}

pub fn encode(
    path: &Path,
    source_path: &Path,
    image: &ImageSnapshot,
    format: Format,
    approved: Option<FileVersion>,
    quality: u8,
) -> Result<FileVersion, String> {
    if path == source_path
        || (path.exists()
            && path
                .canonicalize()
                .ok()
                .zip(source_path.canonicalize().ok())
                .is_some_and(|(output, source)| output == source))
    {
        return Err("Choose a different path to keep the original image".into());
    }
    let directory = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if approved.is_none() && path.symlink_metadata().is_ok() {
        return Err(destination_exists(path));
    }
    let mut temporary = tempfile::NamedTempFile::new_in(directory).map_err(message)?;
    write_rendered_image(temporary.as_file_mut(), image, format, quality)?;
    Stage::measure("export_sync", || temporary.as_file().sync_all()).map_err(message)?;
    let _publication = Stage::start("export_publish");
    publish(temporary, path, approved)
}

fn publish(
    temporary: tempfile::NamedTempFile,
    path: &Path,
    approved: Option<FileVersion>,
) -> Result<FileVersion, String> {
    let saved = if let Some(expected) = approved {
        // Serialize the check and rename across Rimg instances sharing this directory.
        let directory = File::open(temporary.path().parent().unwrap()).map_err(message)?;
        directory.try_lock().map_err(message)?;
        if FileVersion::read(path)? != Some(expected) {
            return Err("Destination changed. Use Save as to confirm the new destination.".into());
        }
        temporary.persist(path).map_err(message)?
    } else {
        temporary.persist_noclobber(path).map_err(|error| {
            if error.error.kind() == std::io::ErrorKind::AlreadyExists {
                destination_exists(path)
            } else {
                message(error)
            }
        })?
    };
    saved
        .metadata()
        .map(FileVersion::from_metadata)
        .map_err(message)
}

fn destination_exists(path: &Path) -> String {
    format!(
        "{} already exists. Choose a different filename.",
        path.display()
    )
}

#[cfg(test)]
thread_local! {
    static STREAMS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn stream_png(
    writer: impl Write,
    image: &ImageSnapshot,
    size: Size,
    filter: png::Filter,
) -> Result<(), String> {
    #[cfg(test)]
    STREAMS.set(STREAMS.get() + 1);
    let _stage = Stage::start("png_render_encode");
    let mut info = png::Info::with_size(size.width, size.height);
    info.icc_profile = Some(Cow::Borrowed(color::srgb_icc()));
    let mut output = BufWriter::new(writer);
    let mut encoder = png::Encoder::with_info(&mut output, info).map_err(message)?;
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder.set_filter(filter);
    let mut png = encoder.write_header().map_err(message)?;
    let mut stream = png.stream_writer_with_size(64 * 1024).map_err(message)?;
    image.write_strips(&mut stream).map_err(message)?;
    stream.finish().map_err(message)?;
    png.finish().map_err(message)?;
    output.flush().map_err(message)
}

fn write_rendered_image(
    writer: impl Write,
    image: &ImageSnapshot,
    format: Format,
    quality: u8,
) -> Result<(), String> {
    if format == Format::Png
        && let Some(size) = image.large_edited_size()
    {
        return stream_png(writer, image, size, png::Filter::Adaptive);
    }
    let rendered = Stage::measure("render_pixels", || image.render());
    write_image(BufWriter::new(writer), rendered, format, quality)
}

pub(super) fn write_clipboard_png(writer: impl Write, image: &ImageSnapshot) -> Result<(), String> {
    if let Some(size) = image.large_edited_size() {
        return stream_png(writer, image, size, png::Filter::Paeth);
    }
    let rendered = Stage::measure("render_pixels", || image.render());
    let mut writer = BufWriter::new(writer);
    let encoder =
        PngEncoder::new_with_quality(&mut writer, CompressionType::Fast, FilterType::Paeth);
    Stage::measure("clipboard_encode", || encode_png(encoder, &rendered)).map_err(message)?;
    Stage::measure("clipboard_flush", || writer.flush()).map_err(message)
}

fn encode_srgb(
    mut encoder: impl ImageEncoder,
    pixels: &[u8],
    size: Size,
    color_type: ExtendedColorType,
) -> image::ImageResult<()> {
    // The current PNG, JPEG, and WebP encoders all support ICC profiles.
    // Encoders without that capability still receive normalized sRGB samples.
    let _ = encoder.set_icc_profile(color::srgb_icc().to_vec());
    encoder.write_image(pixels, size.width, size.height, color_type)
}

fn encode_png(encoder: PngEncoder<impl Write>, image: &Pixels) -> image::ImageResult<()> {
    encode_srgb(encoder, &image.rgba, image.size, ExtendedColorType::Rgba8)
}

fn write_image(
    mut file: impl Write,
    image: Cow<'_, Pixels>,
    format: Format,
    quality: u8,
) -> Result<(), String> {
    let size = image.size;
    match format {
        Format::Png => Stage::measure("codec_encode", || {
            encode_png(PngEncoder::new(&mut file), &image)
        }),
        Format::WebP => Stage::measure("codec_encode", || {
            encode_srgb(
                WebPEncoder::new_lossless(&mut file),
                &image.rgba,
                size,
                ExtendedColorType::Rgba8,
            )
        }),
        Format::Jpeg => {
            let rgb = Stage::measure("jpeg_rgb", || jpeg_rgb(image));
            Stage::measure("codec_encode", || {
                encode_srgb(
                    JpegEncoder::new_with_quality(&mut file, quality),
                    &rgb,
                    size,
                    ExtendedColorType::Rgb8,
                )
            })
        }
        #[cfg(feature = "heif")]
        Format::Avif => {
            let bytes =
                Stage::measure("codec_encode", || super::heif::encode_avif(&image, quality))?;
            file.write_all(&bytes).map_err(message)?;
            return Stage::measure("export_flush", || file.flush()).map_err(message);
        }
    }
    .map_err(message)?;
    Stage::measure("export_flush", || file.flush()).map_err(message)
}

fn jpeg_rgb(image: Cow<'_, Pixels>) -> Vec<u8> {
    let flatten = |pixel: [u8; 4]| {
        let alpha = u16::from(pixel[3]);
        std::array::from_fn::<_, 3, _>(|channel| {
            ((u16::from(pixel[channel]) * alpha + 255 * (255 - alpha) + 127) / 255) as u8
        })
    };
    match image {
        Cow::Borrowed(image) => image
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .flat_map(flatten)
            .collect(),
        Cow::Owned(mut image) => {
            let pixels = image.rgba.len() / 4;
            // Consume the rendered RGBA buffer from front to back. Each RGB write
            // stays behind the next RGBA read, so a second image buffer is unnecessary.
            for i in 0..pixels {
                let rgb = flatten(image.rgba.as_chunks::<4>().0[i]);
                image.rgba.as_chunks_mut::<3>().0[i] = rgb;
            }
            image.rgba.truncate(pixels * 3);
            image.rgba
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        document::{Crop, Document, Edit},
        files::ExportSettings,
    };

    #[test]
    fn fifo_without_a_writer_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("image.png");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&pipe)
                .status()
                .unwrap()
                .success()
        );
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(open(&pipe).err()).unwrap());
        let err = rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap()
            .unwrap();
        assert!(err.contains("regular image"));
    }

    #[test]
    fn replacement_checks_the_selected_version_at_publication() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("copy.png");
        let save = |approved| {
            let mut pending = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
            pending.write_all(b"edited").unwrap();
            publish(pending, &path, approved)
        };
        let first = save(None).unwrap();
        let second = save(Some(first)).unwrap();
        assert_ne!(first, second);
        assert!(save(Some(first)).is_err());
        std::fs::write(&path, b"other editor").unwrap();
        assert!(save(Some(second)).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"other editor");
        let approved = FileVersion::read(&path).unwrap();
        let replacement = dir.path().join("replacement.png");
        std::fs::write(&replacement, b"new contents").unwrap();
        std::fs::rename(replacement, &path).unwrap();
        assert!(save(approved).is_err());
        assert!(save(None).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"new contents");
    }

    #[test]
    fn save_and_clipboard_stream_only_edited_images_above_the_limit() {
        for height in [1024, 1025] {
            let size = Size::checked(8192, height).unwrap();
            let mut doc = Document::new(Pixels::new(size, vec![255; size.bytes()]).unwrap());
            let dir = tempfile::tempdir().unwrap();
            for edited in [false, true] {
                if edited {
                    doc.edit(Edit::FlipVertical);
                }
                let image = doc.snapshot();
                let large = edited && height > 1024;
                assert_eq!(image.large_edited_size().is_some(), large);
                STREAMS.set(0);
                let path = dir.path().join(format!("{edited}.png"));
                encode(&path, Path::new("input.png"), &image, Format::Png, None, 92).unwrap();
                assert_eq!(STREAMS.get(), usize::from(large));
                write_clipboard_png(std::io::sink(), &image).unwrap();
                assert_eq!(STREAMS.get(), 2 * usize::from(large));
            }
        }
    }

    #[test]
    fn streamed_png_matches_full_render_across_mask_and_crop_boundaries() {
        use crate::{
            annotation::{Annotation, Ink},
            document::Adjustments,
        };
        use egui::{Color32, pos2};

        let size = Size::checked(317, 259).unwrap();
        let rgba = (0..size.bytes()).map(|v| v as u8).collect();
        let mut doc = Document::new(Pixels::new(size, rgba).unwrap());
        let ink = Ink {
            color: Color32::RED,
            size: 19.0,
        };
        doc.annotate(
            Annotation::pen(doc.geometry(), &[pos2(3.0, 4.0), pos2(280.0, 253.0)], ink).unwrap(),
        );
        doc.annotate(Annotation::text(doc.geometry(), pos2(123.0, 119.0), "test", ink).unwrap());
        doc.adjust(Adjustments {
            brightness: 9,
            contrast: -13,
        });
        for edit in [
            Edit::RotateClockwise,
            Edit::Crop(Crop {
                x: 3,
                y: 5,
                size: Size::checked(251, 309).unwrap(),
            }),
            Edit::Resize(Size::checked(263, 389).unwrap()),
        ] {
            assert!(doc.edit(edit));
            let snapshot = doc.snapshot();
            let expected = snapshot.render();
            for filter in [png::Filter::Adaptive, png::Filter::Paeth] {
                let mut bytes = Vec::new();
                stream_png(&mut bytes, &snapshot, expected.size, filter).unwrap();
                let mut decoder =
                    image::codecs::png::PngDecoder::new(std::io::Cursor::new(bytes)).unwrap();
                assert_eq!(
                    decoder.icc_profile().unwrap().as_deref(),
                    Some(color::srgb_icc())
                );
                let actual = DynamicImage::from_decoder(decoder).unwrap().into_rgba8();
                assert_eq!(actual.as_raw(), &expected.rgba);
            }
            let mut short = [0; 256];
            assert!(
                stream_png(
                    short.as_mut_slice(),
                    &snapshot,
                    expected.size,
                    png::Filter::Paeth
                )
                .is_err()
            );
        }
    }

    #[test]
    fn direct_jpeg_matches_rgb_decoder_on_odd_widths() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("odd.jpg");
        let image = image::RgbImage::from_fn(37, 23, |x, y| {
            image::Rgb([x as u8 * 6, y as u8 * 10, (x * y) as u8])
        });
        image.save(&path).unwrap();
        let mut reader = BufReader::new(File::open(&path).unwrap());
        let still = jpeg_rgba(&mut reader).unwrap().unwrap();
        assert!(!still.has_alpha);
        assert_eq!(
            still.pixels.rgba,
            image::open(path).unwrap().into_rgba8().into_raw()
        );
    }

    fn p3_reference(rgb: [u8; 3]) -> [u8; 3] {
        let linear = rgb.map(|channel| {
            let channel = f64::from(channel) / 255.0;
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        });
        // D65 Display P3 to linear sRGB, followed by sRGB encoding.
        [
            [1.224940, -0.224940, 0.0],
            [-0.042057, 1.042057, 0.0],
            [-0.019638, -0.078636, 1.098274],
        ]
        .map(|row| {
            let x = row
                .into_iter()
                .zip(linear)
                .map(|(a, b)| a * b)
                .sum::<f64>()
                .clamp(0.0, 1.0);
            let encoded = if x <= 0.0031308 {
                12.92 * x
            } else {
                1.055 * x.powf(1.0 / 2.4) - 0.055
            };
            (255.0 * encoded).round() as u8
        })
    }

    #[test]
    fn p3_import_matches_reference_and_exports_use_srgb_icc() {
        let dir = tempfile::tempdir().unwrap();
        let profile = moxcms::ColorProfile::new_display_p3().encode().unwrap();
        let raw = [161, 77, 39, 103, 245, 6, 12, 255];
        let png = dir.path().join("p3.JPG");
        let mut png_encoder = PngEncoder::new(File::create(&png).unwrap());
        png_encoder.set_icc_profile(profile.clone()).unwrap();
        png_encoder
            .write_image(&raw, 2, 1, ExtendedColorType::Rgba8)
            .unwrap();
        let OpenedImage::Still(pixels, info) = open(&png).unwrap() else {
            panic!("expected PNG")
        };
        assert_eq!(info.format, InputFormat::Png);
        assert_eq!(info.bytes, Some(std::fs::metadata(&png).unwrap().len()));
        assert_eq!(info.alpha, Alpha::Transparent);
        assert!(info.color.contains("Display P3"), "{}", info.color);
        for (before, after) in raw
            .as_chunks::<4>()
            .0
            .iter()
            .zip(pixels.rgba.as_chunks::<4>().0)
        {
            let expected = p3_reference(before[..3].try_into().unwrap());
            assert_eq!(after[3], before[3]);
            for (actual, expected) in after[..3].iter().zip(expected) {
                assert!(actual.abs_diff(expected) <= 1, "{actual} versus {expected}");
            }
        }
        let png_16 = dir.path().join("p3-16.png");
        let samples = [161 * 257u16, 77 * 257, 39 * 257, 103 * 257];
        let mut encoder = PngEncoder::new(File::create(&png_16).unwrap());
        encoder.set_icc_profile(profile.clone()).unwrap();
        encoder
            .write_image(
                bytemuck::cast_slice(&samples),
                1,
                1,
                ExtendedColorType::Rgba16,
            )
            .unwrap();
        let (high_depth, _) = decode(&png_16).unwrap();
        let expected = p3_reference([161, 77, 39]);
        for (actual, expected) in high_depth.rgba[..3].iter().zip(expected) {
            assert!(actual.abs_diff(expected) <= 1);
        }
        assert_eq!(high_depth.rgba[3], 103);

        let jpeg = dir.path().join("p3.jpg");
        let mut jpeg_encoder = JpegEncoder::new_with_quality(File::create(&jpeg).unwrap(), 100);
        jpeg_encoder.set_icc_profile(profile).unwrap();
        jpeg_encoder
            .write_image(&[161, 77, 39].repeat(64), 8, 8, ExtendedColorType::Rgb8)
            .unwrap();
        let raw_jpeg = image::open(&jpeg).unwrap().to_rgb8();
        let (jpeg_pixels, _) = decode(&jpeg).unwrap();
        let expected = p3_reference(raw_jpeg.get_pixel(0, 0).0);
        for (actual, expected) in jpeg_pixels.rgba[..3].iter().zip(expected) {
            assert!(actual.abs_diff(expected) <= 1);
        }

        let photo =
            Pixels::new(Size::checked(8, 8).unwrap(), [43, 121, 189, 255].repeat(64)).unwrap();
        for format in [Format::Png, Format::Jpeg, Format::WebP] {
            let destination = dir.path().join(format!("output.{}", format.extension()));
            write_image(
                File::create(&destination).unwrap(),
                Cow::Borrowed(&photo),
                format,
                100,
            )
            .unwrap();
            let OpenedImage::Still(reopened, info) = open(&destination).unwrap() else {
                panic!("expected still")
            };
            assert_eq!(info.color, "sRGB (ICC)");
            let tolerance = if format == Format::Jpeg { 2 } else { 0 };
            for (actual, expected) in reopened.rgba.iter().zip(&photo.rgba) {
                assert!(actual.abs_diff(*expected) <= tolerance);
            }
        }
    }

    #[test]
    fn metadata_preserves_source_orientation_and_reports_invalid_icc() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rotated.JpG");
        // Little-endian TIFF EXIF with Orientation=6 (90 degrees clockwise).
        let exif = b"II\x2a\x00\x08\x00\x00\x00\x01\x00\x12\x01\x03\x00\x01\x00\x00\x00\x06\x00\x00\x00\x00\x00\x00\x00";
        let mut encoder = JpegEncoder::new(File::create(&path).unwrap());
        encoder.set_exif_metadata(exif.to_vec()).unwrap();
        encoder.set_icc_profile(vec![0; 32]).unwrap();
        encoder
            .write_image(&[50; 2 * 3 * 3], 2, 3, ExtendedColorType::Rgb8)
            .unwrap();
        let OpenedImage::Still(pixels, info) = open(&path).unwrap() else {
            panic!("expected JPEG")
        };
        assert_eq!(info.filename, "rotated.JpG");
        assert_eq!(info.dimensions, Size::checked(2, 3).unwrap());
        assert_eq!(info.oriented, pixels.size);
        assert_eq!(pixels.size, Size::checked(3, 2).unwrap());
        assert_eq!(info.alpha, Alpha::Opaque);
        assert_eq!(info.color, color::BAD_ICC);
    }

    #[test]
    fn bmp_tiff_and_tga_open_as_stills_and_export_to_png() {
        let directory = tempfile::tempdir().unwrap();
        let source =
            image::RgbImage::from_fn(3, 2, |x, y| image::Rgb([x as u8 * 43, y as u8 * 89, 12]));
        for (format, name, input) in [
            (image::ImageFormat::Bmp, "bitmap", InputFormat::Bmp),
            (image::ImageFormat::Tiff, "photo.TIFF", InputFormat::Tiff),
            (image::ImageFormat::Tga, "photo.TGA", InputFormat::Tga),
        ] {
            let original = directory.path().join(name);
            source.save_with_format(&original, format).unwrap();
            let encoded = std::fs::read(&original).unwrap();
            let OpenedImage::Still(pixels, detected) = open(&original).unwrap() else {
                panic!("Expected still")
            };
            assert_eq!(detected.format, input);
            assert_eq!(detected.format.export_default(), Format::Png);
            let expected: Vec<_> = source
                .pixels()
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect();
            assert_eq!(pixels.rgba, expected);
            let mut document = Document::new(pixels);
            assert!(document.edit(Edit::RotateClockwise));
            let target = directory.path().join(format!("{name}-edited.png"));
            encode(
                &target,
                &original,
                &document.snapshot(),
                Format::Png,
                None,
                DEFAULT_JPEG_QUALITY,
            )
            .unwrap();
            let (decoded, _) = decode(&target).unwrap();
            assert_eq!(decoded.rgba, document.snapshot().render().rgba);
            assert_eq!(std::fs::read(original).unwrap(), encoded);
        }
    }

    #[test]
    fn tga_preserves_alpha_and_tiff_handles_sixteen_bit_grayscale() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("alpha.tga");
        let alpha = image::RgbaImage::from_raw(2, 1, vec![5, 9, 77, 100, 9, 1, 30, 255]).unwrap();
        alpha.save(&path).unwrap();
        assert_eq!(decode(&path).unwrap().0.rgba, alpha.into_raw());

        let path = dir.path().join("gray.tiff");
        let gray = image::ImageBuffer::<image::Luma<u16>, Vec<u16>>::from_raw(2, 1, vec![0, 65535])
            .unwrap();
        gray.save(&path).unwrap();
        assert_eq!(
            decode(&path).unwrap().0.rgba,
            [0, 0, 0, 255, 255, 255, 255, 255]
        );
    }

    #[test]
    fn clipboard_png_preserves_transparent_pixels() {
        let size = Size::checked(3, 1).unwrap();
        let rgba = vec![47, 0, 18, 0, 93, 44, 2, 128, 10, 95, 22, 255];
        let image = Document::new(Pixels::new(size, rgba.clone()).unwrap()).snapshot();
        let mut encoded = Vec::new();
        write_clipboard_png(&mut encoded, &image).unwrap();
        assert_eq!(
            image::load_from_memory(&encoded)
                .unwrap()
                .into_rgba8()
                .into_raw(),
            rgba
        );
    }

    #[test]
    fn rgb_expansion_matches_image_conversion() {
        let bytes = (0..519).map(|i| (i ^ (i >> 4)) as u8).collect();
        let rgb = DynamicImage::ImageRgb8(image::RgbImage::from_raw(173, 1, bytes).unwrap());
        assert_eq!(into_rgba(rgb.clone()), rgb.into_rgba8().into_raw());
    }

    #[test]
    fn jpeg_compaction_preserves_rgb_and_reuses_owned_storage() {
        let size = crate::document::Size::checked(3, 1).unwrap();
        let source =
            Pixels::new(size, vec![8, 2, 9, 0, 0, 128, 255, 128, 42, 99, 23, 255]).unwrap();
        let address = source.rgba.as_ptr();
        let expected = jpeg_rgb(Cow::Borrowed(&source));
        let compacted = jpeg_rgb(Cow::Owned(source));
        assert_eq!(expected, [255, 255, 255, 127, 191, 255, 42, 99, 23]);
        assert_eq!(compacted, expected);
        assert_eq!(compacted.as_ptr(), address);
    }

    #[test]
    fn annotated_history_is_preserved_in_rotated_and_cropped_png() {
        use crate::annotation::{Annotation, Ink};
        use egui::{Color32, pos2};

        let size = Size::checked(42, 32).unwrap();
        let mut doc = Document::new(Pixels::new(size, vec![0; size.bytes()]).unwrap());
        let geometry = doc.geometry();
        let red = Ink {
            color: Color32::RED,
            size: 4.0,
        };
        let white = Ink {
            color: Color32::WHITE,
            size: 12.0,
        };
        doc.annotate(Annotation::pen(geometry, &[pos2(6.0, 8.0), pos2(14.0, 8.0)], red).unwrap());
        assert!(doc.modified());
        doc.annotate(Annotation::text(geometry, pos2(20.0, 5.0), "Café", white).unwrap());
        assert!(doc.undo());
        assert_eq!(doc.annotations().count(), 1);
        assert!(doc.redo());
        assert_eq!(doc.annotations().count(), 2);

        assert!(doc.edit(Edit::RotateClockwise));
        let cropped = Size::checked(16, 36).unwrap();
        assert!(doc.edit(Edit::Crop(Crop {
            x: 16,
            y: 4,
            size: cropped
        })));
        let snapshot = doc.snapshot();
        let result = snapshot.render();
        let offset = (6 * 16 + 7) * 4;
        assert_eq!(&result.rgba[offset..offset + 4], &[255, 0, 0, 255]);
        assert!(
            result
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] == 255 && p[1] == 255 && p[3] != 0)
        );
        assert!(result.rgba.as_chunks::<4>().0.iter().any(|p| p[3] == 0));
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("annotated.png");
        encode(
            &target,
            &dir.path().join("original.png"),
            &snapshot,
            Format::Png,
            None,
            DEFAULT_JPEG_QUALITY,
        )
        .unwrap();
        let (decoded, _) = decode(&target).unwrap();
        assert_eq!(decoded.size, cropped);
        assert_eq!(decoded.rgba, result.rgba);

        // The captured export keeps its marks when the user changes the live history.
        for _ in 0..4 {
            assert!(doc.undo());
        }
        assert!(!doc.modified());
        assert!(
            doc.snapshot()
                .render()
                .rgba
                .iter()
                .all(|&channel| channel == 0)
        );
        assert_eq!(
            &snapshot.render().rgba[offset..offset + 4],
            &[255, 0, 0, 255]
        );
    }

    #[test]
    fn jpeg_export_applies_document_quality() {
        let dir = tempfile::tempdir().unwrap();
        let size = Size::checked(32, 32).unwrap();
        let rgba = (0..32 * 32)
            .flat_map(|i| [((i * 47) % 256) as u8, ((i * 89) % 256) as u8, 120, 255])
            .collect();
        let pixels = Pixels::new(size, rgba).unwrap();
        let source = dir.path().join("source.png");
        let default = ExportSettings::new(&source, Format::Jpeg);
        assert_eq!(default.quality(Format::Jpeg), DEFAULT_JPEG_QUALITY);
        let mut lengths = Vec::new();
        for quality in [1, 100] {
            let target = dir.path().join(format!("{quality}.jpg"));
            encode(
                &target,
                &source,
                &Document::new(pixels.clone()).snapshot(),
                Format::Jpeg,
                None,
                quality,
            )
            .unwrap();
            assert_eq!(decode(&target).unwrap().0.size, size);
            lengths.push(std::fs::metadata(target).unwrap().len());
        }
        assert!(lengths[1] > lengths[0]);
    }

    #[test]
    fn export_to_missing_directory_keeps_source_and_creates_no_destination() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.png");
        let output = dir.path().join("missing").join("copy.png");
        let size = Size::checked(1, 1).unwrap();
        let pixels = Pixels::new(size, vec![10, 20, 30, 255]).unwrap();
        write_image(
            File::create(&original).unwrap(),
            Cow::Borrowed(&pixels),
            Format::Png,
            DEFAULT_JPEG_QUALITY,
        )
        .unwrap();

        let result = encode(
            &output,
            &original,
            &Document::new(pixels.clone()).snapshot(),
            Format::Png,
            None,
            DEFAULT_JPEG_QUALITY,
        );
        assert!(result.is_err());
        assert!(!output.exists());
        assert_eq!(decode(&original).unwrap().0.rgba, pixels.rgba);
    }

    #[test]
    fn png_round_trip_exports_rotated_crop_and_preserves_source() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.png");
        let output = dir.path().join("copy.png");
        let size = Size::checked(3, 2).unwrap();
        let pixels = Pixels::new(size, (1..=6).flat_map(|n| [n, 0, 0, 100 + n]).collect()).unwrap();
        write_image(
            File::create(&original).unwrap(),
            Cow::Borrowed(&pixels),
            Format::Png,
            DEFAULT_JPEG_QUALITY,
        )
        .unwrap();
        let (decoded, format) = decode(&original).unwrap();
        assert_eq!(format, Format::Png);
        let mut doc = Document::new(decoded);
        doc.edit(Edit::RotateClockwise);
        doc.edit(Edit::Crop(Crop {
            x: 0,
            y: 1,
            size: Size {
                width: 2,
                height: 2,
            },
        }));
        assert!(
            encode(
                &original,
                &original,
                &doc.snapshot(),
                Format::Png,
                None,
                DEFAULT_JPEG_QUALITY,
            )
            .is_err()
        );
        encode(
            &output,
            &original,
            &doc.snapshot(),
            Format::Png,
            None,
            DEFAULT_JPEG_QUALITY,
        )
        .unwrap();
        let collision = encode(
            &output,
            &original,
            &doc.snapshot(),
            Format::Png,
            None,
            DEFAULT_JPEG_QUALITY,
        )
        .unwrap_err();
        assert!(collision.contains("already exists"));
        assert_eq!(decode(&original).unwrap().0.rgba, pixels.rgba);
        assert_eq!(
            decode(&output).unwrap().0.rgba,
            [5, 0, 0, 105, 2, 0, 0, 102, 6, 0, 0, 106, 3, 0, 0, 103]
        );
    }

    #[test]
    fn ico_uses_one_entry_and_keeps_transparency() {
        use image::codecs::ico::{IcoEncoder, IcoFrame};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("renamed.png");
        let rgba = [20, 40, 80, 127].repeat(16);
        let large = IcoFrame::as_png(&rgba, 4, 4, ExtendedColorType::Rgba8).unwrap();
        let small = IcoFrame::as_png(&[0, 0, 0, 255], 1, 1, ExtendedColorType::Rgba8).unwrap();
        IcoEncoder::new(File::create(&path).unwrap())
            .encode_images(&[large, small])
            .unwrap();
        let OpenedImage::Still(pixels, info) = open(&path).unwrap() else {
            panic!("expected an icon");
        };
        assert_eq!(info.format, InputFormat::Ico);
        assert_eq!(info.dimensions, Size::checked(4, 4).unwrap());
        assert_eq!(info.alpha, Alpha::Transparent);
        assert_eq!(pixels.rgba, rgba);
    }
}
