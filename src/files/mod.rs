mod clipboard;
mod codec;
mod color;
mod gif;
#[cfg(feature = "heif")]
mod heif;
mod input;
#[cfg(feature = "jxl")]
mod jxl;
mod portal;
mod svg;

use std::{ffi::OsString, path::Path};

pub use clipboard::copy_image;
pub use codec::{Alpha, FileVersion, OpenedImage, SourceInfo, encode, open};
pub use gif::{GifFrame, GifStream, MAX_PLAYBACK_FRAME_BYTES};
pub use input::{InputFormat, MIME_TYPES};
pub use portal::{ChooseError, Dialog, Selection, choose};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Png,
    Jpeg,
    WebP,
    #[cfg(feature = "heif")]
    Avif,
}

impl Format {
    pub const ALL: &[Self] = &[
        Self::Png,
        Self::Jpeg,
        Self::WebP,
        #[cfg(feature = "heif")]
        Self::Avif,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::WebP => "WebP",
            #[cfg(feature = "heif")]
            Self::Avif => "AVIF",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::WebP => "webp",
            #[cfg(feature = "heif")]
            Self::Avif => "avif",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|format| {
            name.eq_ignore_ascii_case(format.extension())
                || *format == Self::Jpeg && name.eq_ignore_ascii_case("jpeg")
        })
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        path.extension()
            .and_then(|ext| ext.to_str())
            .and_then(Self::from_name)
    }

    pub fn matches(self, path: &Path) -> bool {
        Self::from_path(path) == Some(self)
    }
}

pub const DEFAULT_JPEG_QUALITY: u8 = 92;
#[cfg(feature = "heif")]
const DEFAULT_AVIF_QUALITY: u8 = 80;

pub struct ExportSettings {
    stem: OsString,
    pub format: Format,
    jpeg_quality: u8,
    #[cfg(feature = "heif")]
    avif_quality: u8,
}

impl ExportSettings {
    pub fn new(source: &Path, format: Format) -> Self {
        let mut stem = source.file_stem().unwrap_or_default().to_os_string();
        stem.push("-edited");
        Self {
            stem,
            format,
            jpeg_quality: DEFAULT_JPEG_QUALITY,
            #[cfg(feature = "heif")]
            avif_quality: DEFAULT_AVIF_QUALITY,
        }
    }

    pub fn quality(&self, format: Format) -> u8 {
        match format {
            #[cfg(feature = "heif")]
            Format::Avif => self.avif_quality,
            _ => self.jpeg_quality,
        }
    }

    pub fn set_quality(&mut self, quality: u8) {
        #[cfg(feature = "heif")]
        if self.format == Format::Avif {
            self.avif_quality = quality;
            return;
        }
        self.jpeg_quality = quality;
    }

    pub fn quality_format(&self) -> Format {
        #[cfg(feature = "heif")]
        if self.format == Format::Avif {
            return Format::Avif;
        }
        Format::Jpeg
    }

    pub fn set_name(&mut self, name: &str) -> Result<(), String> {
        if name.is_empty()
            || matches!(name, "." | "..")
            || name.contains('/')
            || name.chars().any(char::is_control)
        {
            return Err("Enter a filename without a directory.".into());
        }
        let path = Path::new(name);
        self.stem = if Format::from_path(path).is_some() {
            path.file_stem().unwrap_or_default().to_os_string()
        } else {
            OsString::from(name)
        };
        Ok(())
    }

    pub fn filename(&self) -> OsString {
        let mut filename = self.stem.clone();
        filename.push(".");
        filename.push(self.format.extension());
        filename
    }
}

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_settings_are_per_image_and_keep_the_source_directory() {
        let photo = Path::new("/photos/photo.album.jpeg");
        let mut output = ExportSettings::new(photo, Format::Jpeg);
        assert_eq!(
            photo.with_file_name(output.filename()),
            Path::new("/photos/photo.album-edited.jpg")
        );
        output.set_name("photo final.jpg").unwrap();
        output.format = Format::WebP;
        assert_eq!(
            photo.with_file_name(output.filename()),
            Path::new("/photos/photo final.webp")
        );
        assert!(output.set_name("../extra").is_err());
        assert_eq!(output.filename(), "photo final.webp");
        assert_eq!(
            ExportSettings::new(Path::new("/photos/other.png"), Format::Png).filename(),
            "other-edited.png"
        );
    }
}
