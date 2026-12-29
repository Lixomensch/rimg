use std::io::Read;

use jxl_oxide::{AllocTracker, FrameBufferSample, ImageStream, InitializeResult, JxlImage};

use super::{
    color::{self, Embedded, Still},
    message,
};
use crate::{
    document::{Pixels, Size},
    profile::Stage,
};

pub(super) const MAX_INPUT_BYTES: u64 = 128 * 1024 * 1024;
const MAX_TRACKED_BYTES: usize = 512 * 1024 * 1024;

pub(super) fn decode(reader: impl Read) -> Result<Still, String> {
    let mut reader = reader.take(MAX_INPUT_BYTES);
    let mut buffer = [0; 8192];
    let mut buffered = 0;
    let mut read_more = |consume: &mut dyn FnMut(&[u8]) -> jxl_oxide::Result<usize>| {
        let read = reader.read(&mut buffer[buffered..]).map_err(message)?;
        if read == 0 {
            return Err("Incomplete JPEG XL image or encoded size limit reached.".to_owned());
        }
        buffered += read;
        let consumed = consume(&buffer[..buffered]).map_err(message)?;
        buffer.copy_within(consumed..buffered, 0);
        buffered -= consumed;
        Ok(())
    };
    let mut uninit = JxlImage::builder()
        .alloc_tracker(AllocTracker::with_limit(MAX_TRACKED_BYTES))
        .build_uninit();
    let mut image = loop {
        read_more(&mut |bytes| uninit.feed_bytes(bytes))?;
        match uninit.try_init().map_err(message)? {
            InitializeResult::Initialized(image) => break image,
            InitializeResult::NeedMoreData(pending) => uninit = pending,
        }
    };

    let header = image.image_header();
    let dimensions = Size::checked(header.size.width, header.size.height)?;
    let size = Size::checked(image.width(), image.height())?;
    if header.metadata.animation.is_some() {
        return Err("Animated JPEG XL is unsupported.".into());
    }
    if image.hdr_type().is_some() {
        return Err("HDR JPEG XL requires tone mapping.".into());
    }
    let format = image.pixel_format();
    if format.has_black() {
        return Err("CMYK JPEG XL is unsupported.".into());
    }
    let associated_alpha = header
        .metadata
        .ec_info
        .iter()
        .find_map(|channel| channel.alpha_associated())
        .unwrap_or(false);
    let high_depth = header.metadata.bit_depth.bits_per_sample() > 8;
    let profile = if image.rendered_cicp() == Some([1, 13, 0, 1]) {
        Embedded::Srgb
    } else {
        color::embedded_icc(&image.rendered_icc())?
    };
    let (profile, label) = match profile {
        Embedded::Srgb => (None, "sRGB (JPEG XL)".into()),
        Embedded::Profile(profile, label) => (Some(profile), label),
        Embedded::Invalid => return Err("Invalid JPEG XL color profile.".into()),
    };

    while !image.is_loading_done() {
        read_more(&mut |bytes| image.feed_bytes(bytes))?;
    }
    image.finalize().map_err(message)?;
    let render = Stage::measure("codec_decode", || image.render_frame(0)).map_err(message)?;
    // The decoder applies the codestream orientation when producing samples.
    let stream = render.stream();
    if (stream.width(), stream.height(), stream.channels())
        != (size.width, size.height, format.channels() as u32)
    {
        return Err("Unexpected JPEG XL frame dimensions or channels.".into());
    }

    let pixels = if associated_alpha || (high_depth && profile.is_some()) {
        let mut rgba = rgba_samples(stream, size, u16::MAX)?;
        if associated_alpha {
            for pixel in rgba.as_chunks_mut::<4>().0 {
                let alpha = u32::from(pixel[3]);
                for channel in &mut pixel[..3] {
                    *channel = (u32::from(*channel) * 65_535 + alpha / 2)
                        .checked_div(alpha)
                        .unwrap_or(0)
                        .min(65_535) as u16;
                }
            }
        }
        let rgba = if let Some(profile) = profile {
            Stage::measure("color_normalize", || {
                color::normalize_16(rgba, size.width, &profile, format.is_grayscale())
            })?
        } else {
            rgba.into_iter()
                .map(|sample| ((u32::from(sample) + 128) / 257) as u8)
                .collect()
        };
        Pixels::new(size, rgba)?
    } else {
        let mut pixels = Pixels::new(size, rgba_samples(stream, size, u8::MAX)?)?;
        if let Some(profile) = profile {
            Stage::measure("color_normalize", || {
                color::normalize(&mut pixels, &profile, format.is_grayscale())
            })?;
        }
        pixels
    };
    Ok(Still {
        pixels,
        dimensions,
        has_alpha: format.has_alpha(),
        color: label,
    })
}

fn rgba_samples<T: FrameBufferSample + Copy>(
    mut stream: ImageStream<'_>,
    size: Size,
    opaque: T,
) -> Result<Vec<T>, String> {
    let mut rgba = vec![opaque; size.bytes()];
    let channels = stream.channels() as usize;
    if channels == 4 {
        if stream.write_to_buffer(&mut rgba) != rgba.len() {
            return Err("Incomplete JPEG XL frame.".into());
        }
    } else {
        let width = size.width as usize;
        let mut row = vec![opaque; width * channels];
        for output in rgba.chunks_exact_mut(width * 4) {
            if stream.write_to_buffer(&mut row) != row.len() {
                return Err("Incomplete JPEG XL frame.".into());
            }
            for (src, dst) in row
                .chunks_exact(channels)
                .zip(output.as_chunks_mut::<4>().0)
            {
                *dst = match *src {
                    [gray] => [gray, gray, gray, opaque],
                    [gray, alpha] => [gray, gray, gray, alpha],
                    [red, green, blue] => [red, green, blue, opaque],
                    _ => return Err("Unsupported JPEG XL channel layout.".into()),
                };
            }
        }
    }
    Ok(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_small_lossless_still_and_rejects_truncation() {
        // cjxl -d 0, from a 2 × 1 PPM with the RGB samples below.
        let bytes = b"\xff\x0a\x00\x70\x10\x50\x5c\x08\x08\x00\x01\x00\x54\x00\x4b\x18\x8b\x15\xc2\x09\x6c\x5c\x46\xee\x02\x21\x00\x88\xb2\x36\xbf\x9f\x41\x4f\x0c";
        let still = decode(&bytes[..]).unwrap();
        assert_eq!(still.dimensions, Size::checked(2, 1).unwrap());
        assert_eq!(still.pixels.rgba, [20, 100, 208, 255, 255, 128, 2, 255]);
        assert!(decode(&bytes[..bytes.len() - 4]).is_err());
    }
}
