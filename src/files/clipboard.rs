use super::{codec::write_clipboard_png, message};
use crate::document::ImageSnapshot;
use crate::profile::Stage;
use std::{
    io::Seek,
    process::{Command, Stdio},
};

pub fn copy_image(image: &ImageSnapshot) -> Result<(), String> {
    let mut png = tempfile::tempfile().map_err(message)?;
    write_clipboard_png(&mut png, image)?;
    png.rewind().map_err(message)?;
    let _handoff = Stage::start("clipboard_handoff");
    let status = Command::new("wl-copy")
        .args(["--type", "image/png"])
        .stdin(Stdio::from(png))
        .status()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "Install wl-clipboard to copy images on Wayland.".into()
            } else {
                message(error)
            }
        })?;
    if !status.success() {
        return Err(format!(
            "wl-copy failed ({status}). Check the Wayland clipboard."
        ));
    }
    Ok(())
}
