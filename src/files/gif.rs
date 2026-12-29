use std::{
    io::{Cursor, Read},
    sync::Arc,
    time::Duration,
};

use image::{AnimationDecoder, Frames, ImageDecoder, Limits, codecs::gif::GifDecoder};

use super::{input::read_bounded, message};
use crate::document::{MAX_DIMENSION, Pixels, Size};

const MAX_ENCODED_GIF_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_PLAYBACK_FRAME_BYTES: usize = 4 * 1024 * 1024;
const MIN_DELAY: Duration = Duration::from_millis(20);

pub struct GifFrame {
    pub pixels: Pixels,
    pub delay: Duration,
    pub transparent: bool,
}

pub struct GifStream {
    bytes: Arc<[u8]>,
    frames: Frames<'static>,
    repeats_left: Option<u16>,
    size: Size,
    frames_seen: usize,
}

impl GifStream {
    pub fn size(&self) -> Size {
        self.size
    }

    pub fn open(reader: impl Read) -> Result<Self, String> {
        let bytes: Arc<[u8]> = read_bounded(reader, MAX_ENCODED_GIF_BYTES)?.into();
        // The image adapter treats an absent loop extension like an infinite
        // loop. gif exposes the distinction before decoding frame pixels.
        let mut options = gif::DecodeOptions::new();
        options.skip_frame_decoding(true);
        let metadata = options
            .read_info(Cursor::new(bytes.clone()))
            .map_err(message)?;
        let repeats_left = match metadata.repeat() {
            gif::Repeat::Infinite => None,
            gif::Repeat::Finite(extra_loops) => Some(extra_loops),
        };
        let (size, frames) = decoder(bytes.clone())?;
        Ok(Self {
            bytes,
            frames,
            repeats_left,
            size,
            frames_seen: 0,
        })
    }

    pub fn next_frame(&mut self) -> Result<Option<GifFrame>, String> {
        let frame = match self.frames.next() {
            Some(frame) => frame.map_err(message)?,
            None if self.frames_seen <= 1 || self.repeats_left == Some(0) => return Ok(None),
            None => {
                if let Some(repeats) = &mut self.repeats_left {
                    *repeats -= 1;
                }
                (_, self.frames) = decoder(self.bytes.clone())?;
                self.frames_seen = 0;
                self.frames
                    .next()
                    .ok_or("GIF has no frames.")?
                    .map_err(message)?
            }
        };
        self.frames_seen += 1;
        let (numerator, denominator) = frame.delay().numer_denom_ms();
        let millis = f64::from(numerator) / f64::from(denominator.max(1));
        let delay = Duration::from_secs_f64(millis / 1000.0).max(MIN_DELAY);
        let buffer = frame.into_buffer();
        if buffer.dimensions() != (self.size.width, self.size.height) {
            return Err("GIF decoder returned an incomplete canvas.".into());
        }
        let mut pixels = Pixels::new(self.size, buffer.into_raw())?;
        pixels.known_opaque = !super::color::has_transparency(&pixels);
        Ok(Some(GifFrame {
            transparent: !pixels.known_opaque,
            pixels,
            delay,
        }))
    }
}

fn decoder(bytes: Arc<[u8]>) -> Result<(Size, Frames<'static>), String> {
    let mut decoder = GifDecoder::new(Cursor::new(bytes)).map_err(message)?;
    let (width, height) = decoder.dimensions();
    let size = Size::checked(width, height)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    // Allow room for the current canvas and the disposal/compositing canvas.
    limits.max_alloc = Some(3 * size.bytes() as u64);
    decoder.set_limits(limits).map_err(message)?;
    Ok((size, decoder.into_frames()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_gif(repeat: Option<gif::Repeat>, frame_count: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut bytes, 2, 1, &[0, 0, 0, 255, 0, 0]).unwrap();
            if let Some(repeat) = repeat {
                encoder.set_repeat(repeat).unwrap();
            }
            for _ in 0..frame_count {
                encoder
                    .write_frame(&gif::Frame {
                        width: 1,
                        height: 1,
                        left: 1,
                        buffer: [1].as_slice().into(),
                        ..Default::default()
                    })
                    .unwrap();
            }
        }
        bytes
    }

    #[test]
    fn gif_composites_restore_previous_and_restore_background() {
        let mut bytes = Vec::new();
        {
            let mut encoder = gif::Encoder::new(
                &mut bytes,
                3,
                1,
                &[0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255],
            )
            .unwrap();
            for (left, indices, dispose) in [
                (0, &[1, 1, 1][..], gif::DisposalMethod::Keep),
                (1, &[2][..], gif::DisposalMethod::Previous),
                (2, &[3][..], gif::DisposalMethod::Background),
                (0, &[2][..], gif::DisposalMethod::Keep),
            ] {
                encoder
                    .write_frame(&gif::Frame {
                        left,
                        width: indices.len() as u16,
                        height: 1,
                        dispose,
                        transparent: Some(0),
                        buffer: indices.into(),
                        ..Default::default()
                    })
                    .unwrap();
            }
        }
        let mut stream = GifStream::open(&bytes[..]).unwrap();
        let r = [255, 0, 0, 255];
        let g = [0, 255, 0, 255];
        let b = [0, 0, 255, 255];
        for expected in [[r, r, r], [r, g, r], [r, r, b], [g, r, [0; 4]]] {
            assert_eq!(
                stream.next_frame().unwrap().unwrap().pixels.rgba,
                expected.concat()
            );
        }
    }

    #[test]
    fn gif_respects_absent_finite_and_infinite_loops_and_composes_partial_frames() {
        for (repeat, frames, expected) in [
            (None, 2, 2),
            (Some(gif::Repeat::Finite(1)), 2, 4),
            (Some(gif::Repeat::Infinite), 1, 1),
        ] {
            let bytes = make_gif(repeat, frames);
            let mut stream = GifStream::open(&bytes[..]).unwrap();
            for _ in 0..expected {
                let frame = stream.next_frame().unwrap().unwrap();
                assert_eq!(frame.pixels.size, Size::checked(2, 1).unwrap());
                assert_eq!(&frame.pixels.rgba[4..], &[255, 0, 0, 255]);
                assert_eq!(frame.delay, MIN_DELAY);
            }
            assert!(stream.next_frame().unwrap().is_none());
        }
    }
}
