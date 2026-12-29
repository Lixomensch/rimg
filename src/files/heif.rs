use std::{io::Read, sync::OnceLock};

use libheif_rs::{
    Channel, ColorPrimaries, ColorProfileRaw, ColorSpace, CompressionFormat, DecodingOptions,
    EncoderParameterValue, EncoderQuality, EncodingOptions, HeifContext, Image, LibHeif, RgbChroma,
    TransferCharacteristics, color_profile_types,
};
use moxcms::ColorProfile;

use super::{
    InputFormat,
    color::{self, Embedded, Still},
    input::read_bounded,
    message,
};
use crate::document::{MAX_PIXELS, Pixels, Size};

fn library() -> Result<&'static LibHeif, String> {
    static LIBHEIF: OnceLock<Result<LibHeif, String>> = OnceLock::new();
    LIBHEIF
        .get_or_init(|| LibHeif::new_checked().map_err(message))
        .as_ref()
        .map_err(Clone::clone)
}

pub(super) fn encode_avif(pixels: &Pixels, quality: u8) -> Result<Vec<u8>, String> {
    let lib = library()?;
    if lib
        .encoder_descriptors(1, Some(CompressionFormat::Av1), None)
        .is_empty()
    {
        return Err("The installed libheif has no AV1 encoder for AVIF export.".into());
    }
    let mut encoder = lib
        .encoder_for_format(CompressionFormat::Av1)
        .map_err(message)?;
    encoder
        .set_quality(EncoderQuality::Lossy(quality))
        .map_err(message)?;
    let parameters = encoder.parameters_names();
    for (name, value) in [
        ("threads", EncoderParameterValue::Int(2)),
        ("lossless-alpha", EncoderParameterValue::Bool(true)),
    ] {
        if parameters.iter().any(|parameter| parameter == name) {
            encoder.set_parameter_value(name, value).map_err(message)?;
        }
    }

    let Size { width, height } = pixels.size;
    let mut image = Image::new(width, height, ColorSpace::Rgb(RgbChroma::Rgba)).map_err(message)?;
    image
        .create_plane(Channel::Interleaved, width, height, 8)
        .map_err(message)?;
    let plane = image
        .planes_mut()
        .interleaved
        .ok_or("AVIF encoder returned no RGBA plane.")?;
    let row_bytes = width as usize * 4;
    if plane.stride < row_bytes
        || plane.data.len() < (height as usize - 1) * plane.stride + row_bytes
    {
        return Err("Invalid AVIF RGBA row stride.".into());
    }
    for (src, dst) in pixels
        .rgba
        .chunks_exact(row_bytes)
        .zip(plane.data.chunks_mut(plane.stride))
    {
        dst[..row_bytes].copy_from_slice(src);
    }
    image
        .set_color_profile_raw(&ColorProfileRaw::new(
            color_profile_types::PROF,
            color::srgb_icc().to_vec(),
        ))
        .map_err(message)?;
    let mut options = EncodingOptions::new().map_err(message)?;
    options.set_save_alpha_channel(true);
    let mut context = HeifContext::new().map_err(message)?;
    context
        .encode_image(&image, &mut encoder, Some(options))
        .map_err(message)?;
    context.write_to_bytes().map_err(message)
}

pub fn decode(reader: impl Read, format: InputFormat) -> Result<Still, String> {
    let bytes = read_bounded(reader, 128 * 1024 * 1024)?;
    let lib = library()?;
    let compression = if format == InputFormat::Avif {
        CompressionFormat::Av1
    } else {
        CompressionFormat::Hevc
    };
    if lib.decoder_descriptors(1, Some(compression)).is_empty() {
        return Err(format!(
            "The installed libheif has no {compression:?} decoder."
        ));
    }

    let mut context = HeifContext::new().map_err(message)?;
    let mut limits = context.security_limits();
    limits.set_max_image_size_pixels(MAX_PIXELS);
    limits.set_max_color_profile_size(4 * 1024 * 1024);
    limits.set_max_memory_block_size(384 * 1024 * 1024);
    context.set_security_limits(&limits).map_err(message)?;
    context.set_max_decoding_threads(2);
    context.read_bytes(&bytes).map_err(message)?;

    let handle = context
        .primary_image_handle()
        .map_err(|error| format!("No usable primary image: {error}"))?;
    let display_size = Size::checked(handle.width(), handle.height())?;
    let dimensions = match (handle.ispe_width(), handle.ispe_height()) {
        (width, height) if width > 0 && height > 0 => Size::checked(width as u32, height as u32)?,
        _ => display_size,
    };
    let profile = handle.color_profile_nclx();
    let transfer = profile
        .as_ref()
        .map(|profile| profile.transfer_characteristics());
    if matches!(
        transfer,
        Some(
            TransferCharacteristics::ITU_R_BT_2100_0_PQ
                | TransferCharacteristics::ITU_R_BT_2100_0_HLG
        )
    ) {
        return Err("HDR HEIF/AVIF requires a tone-mapping pipeline.".into());
    }

    let icc = handle
        .color_profile_raw()
        .map(|icc| color::embedded_icc(&icc.data))
        .transpose()?;
    let (input_profile, label) = match icc {
        Some(Embedded::Srgb) => (None, "sRGB (ICC)".into()),
        Some(Embedded::Profile(profile, label)) => (Some(profile), label),
        _ => {
            let bt709_transfer = matches!(
                transfer,
                Some(
                    TransferCharacteristics::ITU_R_BT_709_5
                        | TransferCharacteristics::ITU_R_BT_601_6
                )
            );
            if !bt709_transfer
                && !matches!(
                    transfer,
                    None | Some(
                        TransferCharacteristics::Unspecified
                            | TransferCharacteristics::IEC_61966_2_1
                    )
                )
            {
                return Err("Unsupported HEIF/AVIF color transfer function.".into());
            }
            let p3 = match profile.as_ref().map(|profile| profile.color_primaries()) {
                Some(ColorPrimaries::SMPTE_EG_432_1) => true,
                None | Some(ColorPrimaries::Unspecified | ColorPrimaries::ITU_R_BT_709_5) => false,
                _ => return Err("Unsupported HEIF/AVIF color primaries.".into()),
            };
            if handle.luma_bits_per_pixel() > 8
                && matches!(transfer, None | Some(TransferCharacteristics::Unspecified))
            {
                return Err("High-bit-depth HEIF/AVIF needs a known SDR color profile.".into());
            }
            let (mut input, label) = match (p3, bt709_transfer) {
                (true, true) => (
                    Some(ColorProfile::new_display_p3()),
                    "P3 D65 / BT.709 (NCLX)",
                ),
                (true, false) => (Some(ColorProfile::new_display_p3()), "Display P3 (NCLX)"),
                (false, true) => (Some(ColorProfile::new_srgb()), "BT.709 transfer (NCLX)"),
                (false, false) if transfer == Some(TransferCharacteristics::IEC_61966_2_1) => {
                    (None, "sRGB (NCLX)")
                }
                (false, false) => (None, color::ASSUMED_SRGB),
            };
            if bt709_transfer && let Some(profile) = &mut input {
                color::bt709_curve(profile);
            }
            let label = if matches!(icc, Some(Embedded::Invalid)) {
                if label == color::ASSUMED_SRGB {
                    color::BAD_ICC.into()
                } else {
                    format!("Invalid ICC profile · using {label}")
                }
            } else {
                label.into()
            };
            (input.map(Box::new), label)
        }
    };

    let mut options = DecodingOptions::new().ok_or("Could not allocate HEIF decoding options.")?;
    options.set_strict_decoding(true);
    options.set_convert_hdr_to_8bit(true);
    options.set_num_codec_threads(2);
    let image = lib
        .decode(&handle, ColorSpace::Rgb(RgbChroma::Rgba), Some(options))
        .map_err(message)?;
    let plane = image
        .planes()
        .interleaved
        .ok_or("HEIF decoder returned no RGBA plane.")?;
    let size = Size::checked(plane.width, plane.height)?;
    let row_bytes = size.width as usize * 4;
    if plane.stride < row_bytes
        || plane.data.len() < (size.height as usize - 1) * plane.stride + row_bytes
    {
        return Err("Invalid HEIF RGBA row stride.".into());
    }

    let mut rgba = Vec::with_capacity(size.bytes());
    for row in plane.data.chunks(plane.stride).take(size.height as usize) {
        rgba.extend_from_slice(&row[..row_bytes]);
    }
    if image.is_premultiplied_alpha() {
        for pixel in rgba.as_chunks_mut::<4>().0 {
            let alpha = u32::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = (u32::from(*channel) * 255 + alpha / 2)
                    .checked_div(alpha)
                    .unwrap_or(0)
                    .min(255) as u8;
            }
        }
    }
    let mut pixels = Pixels::new(size, rgba)?;
    if let Some(profile) = input_profile {
        crate::profile::Stage::measure("color_normalize", || {
            color::normalize(&mut pixels, &profile, false)
        })?;
    }
    Ok(Still {
        pixels,
        dimensions,
        has_alpha: handle.has_alpha_channel(),
        color: label,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        document::{Document, Edit},
        files::{Format, OpenedImage, encode, open},
    };

    #[test]
    fn avif_export_reopens_with_edits_srgb_and_alpha() {
        let lib = library().unwrap();
        if lib
            .encoder_descriptors(1, Some(CompressionFormat::Av1), None)
            .is_empty()
            || lib
                .decoder_descriptors(1, Some(CompressionFormat::Av1))
                .is_empty()
        {
            return;
        }
        let size = Size::checked(32, 16).unwrap();
        let mut document =
            Document::new(Pixels::new(size, [22, 130, 72, 127].repeat(32 * 16)).unwrap());
        assert!(document.edit(Edit::RotateClockwise));
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("copy.avif");
        encode(
            &output,
            &dir.path().join("source.png"),
            &document.snapshot(),
            Format::Avif,
            None,
            80,
        )
        .unwrap();
        let OpenedImage::Still(pixels, info) = open(&output).unwrap() else {
            panic!("expected a still AVIF");
        };
        assert_eq!(info.format, InputFormat::Avif);
        assert_eq!(info.color, "sRGB (ICC)");
        assert_eq!(pixels.size, Size::checked(16, 32).unwrap());
        for (actual, expected) in pixels.rgba[..4].iter().zip([22, 130, 72, 127]) {
            assert!(actual.abs_diff(expected) <= 5, "{actual} versus {expected}");
        }
    }
}
