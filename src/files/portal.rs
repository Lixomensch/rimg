use super::{FileVersion, Format, message};
use ashpd::{
    WindowIdentifier,
    desktop::{
        ResponseError,
        file_chooser::{FileFilter, SelectedFiles},
    },
};
use std::path::PathBuf;
use winit::{
    raw_window_handle::{HasDisplayHandle, HasWindowHandle},
    window::Window,
};

pub enum Dialog {
    Open,
    Save { name: String, format: Format },
}

#[derive(Debug)]
pub struct Selection {
    pub path: PathBuf,
    pub approved: Option<FileVersion>,
}

pub enum ChooseError {
    Portal(String),
    Destination(String),
}

impl ChooseError {
    pub fn into_message(self) -> String {
        match self {
            Self::Portal(error) => format!("File chooser failed: {error}"),
            Self::Destination(error) => error,
        }
    }
}

pub fn choose(
    window: &Window,
    dialog: Dialog,
    cancel: tokio::sync::oneshot::Receiver<()>,
) -> Result<Option<Selection>, ChooseError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| ChooseError::Portal(message(error)))?;
    runtime.block_on(futures_lite::future::race(
        choose_portal(window, dialog),
        async {
            let _ = cancel.await;
            Ok(None)
        },
    ))
}

async fn choose_portal(window: &Window, dialog: Dialog) -> Result<Option<Selection>, ChooseError> {
    // Each chooser owns a short-lived Tokio runtime. Keep its D-Bus
    // connection scoped to that runtime instead of reusing ashpd's cache.
    let connection = ashpd::zbus::Connection::session()
        .await
        .map_err(|error| ChooseError::Portal(message(error)))?;
    let result = match &dialog {
        Dialog::Open => {
            let identifier = match (window.window_handle(), window.display_handle()) {
                (Ok(window), Ok(display)) => tokio::time::timeout(
                    std::time::Duration::from_millis(800),
                    WindowIdentifier::from_raw_handle(&window.as_raw(), Some(&display.as_raw())),
                )
                .await
                .ok()
                .flatten(),
                _ => None,
            };
            SelectedFiles::open_file()
                .connection(Some(connection))
                .identifier(identifier)
                .title("Open image")
                .modal(true)
                .filter(
                    super::input::MIME_TYPES
                        .iter()
                        .fold(FileFilter::new("Images"), |filter, mime| {
                            filter.mimetype(mime)
                        }),
                )
                .send()
                .await
        }
        Dialog::Save { name, .. } => {
            eprintln!("rimg: requesting SaveFile from the desktop portal");
            // Use an unparented save request and let the portal choose the directory.
            SelectedFiles::save_file()
                .connection(Some(connection))
                .title("Save image as")
                .current_name(name.as_str())
                .send()
                .await
        }
    };
    let response = match result.and_then(|request| request.response()) {
        Ok(response) => response,
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => return Ok(None),
        Err(error) => return Err(ChooseError::Portal(message(error))),
    };
    let Some(uri) = response.uris().first() else {
        return Ok(None);
    };
    let path = url::Url::parse(uri.as_str())
        .map_err(|error| ChooseError::Destination(message(error)))?
        .to_file_path()
        .map_err(|_| {
            ChooseError::Destination("The chosen location must be a local path.".into())
        })?;
    match dialog {
        Dialog::Open => Ok(Some(Selection {
            path,
            approved: None,
        })),
        Dialog::Save { format, .. } => save_destination(path, format)
            .map(Some)
            .map_err(ChooseError::Destination),
    }
}

fn save_destination(mut path: PathBuf, format: Format) -> Result<Selection, String> {
    if format.matches(&path) {
        return Ok(Selection {
            approved: FileVersion::read(&path)?,
            path,
        });
    }
    if path.extension().is_some() {
        return Err(format!(
            "Use the .{} extension for {}.",
            format.extension(),
            format.label()
        ));
    }
    path.set_extension(format.extension());
    Ok(Selection {
        path,
        approved: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        document::{Document, Pixels, Size},
        files::{DEFAULT_JPEG_QUALITY, encode},
    };
    #[test]
    fn appended_extension_does_not_authorize_replacing_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let selected = dir.path().join("copy");
        let destination = save_destination(selected, Format::Png).unwrap();
        assert_eq!(destination.path, dir.path().join("copy.png"));
        assert!(destination.approved.is_none());
        std::fs::write(&destination.path, b"existing").unwrap();
        let size = Size::checked(1, 1).unwrap();
        let pixels = Pixels::new(size, vec![0, 0, 0, 255]).unwrap();
        let error = encode(
            &destination.path,
            &dir.path().join("original.png"),
            &Document::new(pixels.clone()).snapshot(),
            Format::Png,
            destination.approved,
            DEFAULT_JPEG_QUALITY,
        )
        .unwrap_err();
        assert!(error.contains("already exists"));
        assert_eq!(std::fs::read(&destination.path).unwrap(), b"existing");

        let confirmed = save_destination(destination.path, Format::Png).unwrap();
        assert!(confirmed.approved.is_some());
        assert!(
            save_destination(dir.path().join("copy.jpg"), Format::Png)
                .unwrap_err()
                .contains(".png")
        );
    }
}
