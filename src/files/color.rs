use std::{
    io::{Read, Seek},
    sync::{Arc, OnceLock},
};

use moxcms::{
    CmsError, ColorProfile, DataColorSpace, Layout, ProfileText, RenderingIntent, ToneReprCurve,
    TransferCharacteristics, TransformExecutor, TransformOptions,
};

use super::message;
use crate::document::{Pixels, Size};

pub(super) const ASSUMED_SRGB: &str = "Untagged · assumed sRGB";
pub(super) const BAD_ICC: &str = "Invalid ICC profile · assumed sRGB";

pub(super) fn srgb_icc() -> &'static [u8] {
    static PROFILE: OnceLock<Vec<u8>> = OnceLock::new();
    PROFILE.get_or_init(|| {
        ColorProfile::new_srgb()
            .encode()
            .expect("encode built-in sRGB profile")
    })
}

pub(super) enum Embedded {
    Srgb,
    Invalid,
    Profile(Box<ColorProfile>, String),
}

pub(super) fn embedded_icc(bytes: &[u8]) -> Result<Embedded, String> {
    if bytes == srgb_icc() {
        return Ok(Embedded::Srgb);
    }
    let Ok(profile) = ColorProfile::new_from_slice(bytes) else {
        return Ok(Embedded::Invalid);
    };
    if profile.cicp.is_some_and(|cicp| {
        matches!(
            cicp.transfer_characteristics,
            TransferCharacteristics::Smpte2084 | TransferCharacteristics::Hlg
        )
    }) {
        return Err("HDR ICC color requires tone mapping.".into());
    }
    let label = match profile.description.as_ref() {
        Some(ProfileText::Localizable(names)) => names
            .iter()
            .find(|name| name.language == "en")
            .or_else(|| names.first())
            .map(|name| name.value.as_str()),
        Some(ProfileText::PlainString(name)) => Some(name.as_str()),
        Some(ProfileText::Description(name)) => Some(name.ascii_string.as_str()),
        None => None,
    };
    let label: String = label
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect();
    let label = if label.trim().is_empty() {
        "Embedded ICC".to_owned()
    } else {
        format!("{} (ICC)", label.trim())
    };
    Ok(Embedded::Profile(Box::new(profile), label))
}

pub(super) fn normalize(
    pixels: &mut Pixels,
    profile: &ColorProfile,
    source_gray: bool,
) -> Result<(), String> {
    normalize_rows(
        &mut pixels.rgba,
        pixels.size.width,
        profile,
        source_gray,
        ColorProfile::create_transform_8bit,
    )
}

pub(super) fn normalize_16(
    mut rgba: Vec<u16>,
    width: u32,
    profile: &ColorProfile,
    source_gray: bool,
) -> Result<Vec<u8>, String> {
    normalize_rows(
        &mut rgba,
        width,
        profile,
        source_gray,
        ColorProfile::create_transform_16bit,
    )?;
    Ok(rgba
        .into_iter()
        .map(|channel| ((u32::from(channel) + 128) / 257) as u8)
        .collect())
}

fn normalize_rows<T: Copy + Default>(
    rgba: &mut [T],
    width: u32,
    profile: &ColorProfile,
    source_gray: bool,
    create: impl FnOnce(
        &ColorProfile,
        Layout,
        &ColorProfile,
        Layout,
        TransformOptions,
    ) -> Result<Arc<dyn TransformExecutor<T> + Send + Sync>, CmsError>,
) -> Result<(), String> {
    let gray_profile = profile.color_space == DataColorSpace::Gray;
    let transform_options = TransformOptions {
        rendering_intent: RenderingIntent::RelativeColorimetric,
        ..Default::default()
    };
    let width = width as usize;
    let destination = ColorProfile::new_srgb();
    if gray_profile && source_gray {
        let transform = create(
            profile,
            Layout::Gray,
            &destination,
            Layout::Rgb,
            transform_options,
        )
        .map_err(message)?;
        let mut gray = vec![T::default(); width];
        let mut converted = vec![T::default(); width * 3];
        for row in rgba.chunks_exact_mut(width * 4) {
            for (sample, pixel) in gray.iter_mut().zip(row.as_chunks::<4>().0) {
                *sample = pixel[0];
            }
            transform
                .transform(&gray, &mut converted)
                .map_err(message)?;
            for (pixel, rgb) in row
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(converted.as_chunks::<3>().0)
            {
                pixel[..3].copy_from_slice(rgb);
            }
        }
    } else if profile.color_space == DataColorSpace::Rgb {
        let transform = create(
            profile,
            Layout::Rgba,
            &destination,
            Layout::Rgba,
            transform_options,
        )
        .map_err(message)?;
        let mut converted = vec![T::default(); width * 4];
        for row in rgba.chunks_exact_mut(width * 4) {
            transform.transform(row, &mut converted).map_err(message)?;
            // Keep the decoded straight alpha regardless of the CMS output.
            for (pixel, rgb) in row
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(converted.as_chunks::<4>().0)
            {
                pixel[..3].copy_from_slice(&rgb[..3]);
            }
        }
    } else {
        return Err(
            "The embedded ICC profile does not match a supported RGB or grayscale input.".into(),
        );
    }
    Ok(())
}

pub(super) fn bt709_curve(profile: &mut ColorProfile) {
    let curve = ToneReprCurve::Parametric(vec![
        1.0 / 0.45,
        1.0 / 1.099,
        0.099 / 1.099,
        1.0 / 4.5,
        0.081,
    ]);
    set_curve(profile, curve);
}

fn set_curve(profile: &mut ColorProfile, curve: ToneReprCurve) {
    profile.cicp = None;
    profile.red_trc = Some(curve.clone());
    profile.green_trc = Some(curve.clone());
    profile.blue_trc = Some(curve);
}

#[derive(Default)]
pub(super) struct PngColor {
    cicp: Option<[u8; 4]>,
    srgb: bool,
    gamma: Option<u32>,
    chromaticities: Option<[u32; 8]>,
    icc: bool,
}

impl PngColor {
    pub fn read(reader: &mut (impl Read + Seek)) -> Result<Self, String> {
        // image exposes the ICC profile, but not these PNG declarations. Read
        // only the pre-IDAT chunk headers and small color payloads.
        let mut color = Self::default();
        reader.seek_relative(8).map_err(message)?;
        loop {
            let mut header = [0; 8];
            reader.read_exact(&mut header).map_err(message)?;
            let length = u32::from_be_bytes(header[..4].try_into().unwrap());
            match (&header[4..], length) {
                (b"IDAT" | b"IEND", _) => break,
                (b"cICP", 4) => {
                    let mut payload = [0; 4];
                    reader.read_exact(&mut payload).map_err(message)?;
                    color.cicp = Some(payload);
                }
                (b"cICP", _) => return Err("Invalid PNG cICP color declaration.".into()),
                (b"gAMA", 4) => {
                    let mut payload = [0; 4];
                    reader.read_exact(&mut payload).map_err(message)?;
                    color.gamma = Some(u32::from_be_bytes(payload));
                }
                (b"cHRM", 32) => {
                    let mut payload = [0; 32];
                    reader.read_exact(&mut payload).map_err(message)?;
                    let components = payload.as_chunks::<4>().0;
                    color.chromaticities =
                        Some(std::array::from_fn(|i| u32::from_be_bytes(components[i])));
                }
                (name, _) => {
                    color.icc |= name == b"iCCP";
                    color.srgb |= name == b"sRGB" && length == 1;
                    reader.seek_relative(i64::from(length)).map_err(message)?;
                }
            }
            reader.seek_relative(4).map_err(message)?; // CRC is checked by the decoder.
        }
        reader.rewind().map_err(message)?;
        Ok(color)
    }

    pub fn has_icc(&self) -> bool {
        self.icc
    }

    pub fn cicp(&self) -> Result<Option<(Option<ColorProfile>, &'static str)>, String> {
        let Some([primaries, transfer, matrix, full_range]) = self.cicp else {
            return Ok(None);
        };
        if matches!(transfer, 16 | 18) {
            return Err("HDR PNG requires tone mapping.".into());
        }
        if matrix != 0 || full_range != 1 {
            return Err("Unsupported PNG cICP matrix or range.".into());
        }
        let result = match (primaries, transfer) {
            (1, 13) => (None, "sRGB (cICP)"),
            (12, 13) => (Some(ColorProfile::new_display_p3()), "Display P3 (cICP)"),
            (1 | 12, 1 | 6 | 14 | 15) => {
                let (mut profile, label) = if primaries == 12 {
                    (ColorProfile::new_display_p3(), "P3 D65 / BT.709 (cICP)")
                } else {
                    (ColorProfile::new_srgb(), "BT.709 (cICP)")
                };
                bt709_curve(&mut profile);
                (Some(profile), label)
            }
            _ => return Err("Unsupported PNG cICP primaries or transfer function.".into()),
        };
        Ok(Some(result))
    }

    pub fn legacy(&self) -> Result<(Option<ColorProfile>, &'static str), String> {
        const SRGB: [u32; 8] = [31270, 32900, 64000, 33000, 30000, 60000, 15000, 6000];
        const P3: [u32; 8] = [31270, 32900, 68000, 32000, 26500, 69000, 15000, 6000];
        if self.srgb {
            return Ok((None, "sRGB (PNG)"));
        }
        let (mut profile, label) = match self.chromaticities {
            Some(P3) => (ColorProfile::new_display_p3(), "P3 D65 (PNG cHRM/gAMA)"),
            None | Some(SRGB) if self.gamma.is_none_or(|gamma| gamma == 45455) => {
                let label = if self.gamma.is_some() || self.chromaticities.is_some() {
                    "sRGB-compatible (PNG cHRM/gAMA)"
                } else {
                    ASSUMED_SRGB
                };
                return Ok((None, label));
            }
            None | Some(SRGB) => (ColorProfile::new_srgb(), "sRGB primaries (PNG gAMA)"),
            Some(_) => {
                return Err(
                    "Unsupported PNG chromaticities. Use an embedded RGB ICC profile.".into(),
                );
            }
        };
        if let Some(gamma) = self.gamma {
            if gamma == 0 {
                return Err("Invalid PNG gamma declaration.".into());
            }
            set_curve(
                &mut profile,
                ToneReprCurve::Parametric(vec![100_000.0 / gamma as f32]),
            );
        }
        Ok((Some(profile), label))
    }
}

pub(super) fn has_transparency(pixels: &Pixels) -> bool {
    pixels.rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 255)
}

pub(super) struct Still {
    pub pixels: Pixels,
    pub dimensions: Size,
    pub has_alpha: bool,
    pub color: String,
}
