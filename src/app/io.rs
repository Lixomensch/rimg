use super::{
    App, Display, Event, LoadedImage, Next, OpenDocument, Picker, filename,
    playback::{GifPlayback, LoadedGif},
};
use crate::{
    document::{Document, Geometry, Pixels, Size},
    files::{self, Dialog, ExportSettings, Format, GifFrame, OpenedImage},
    profile::{Job, Stage},
};
use std::{
    collections::HashMap,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
use winit::{dpi::PhysicalSize, event_loop::ActiveEventLoop};

pub(crate) enum FileEvent {
    Decoded(u64, PathBuf, Option<Job>, Result<LoadedImage, String>),
    Chosen(u64, Result<Option<files::Selection>, files::ChooseError>),
    Saved(
        PathBuf,
        u64,
        Option<Next>,
        Result<files::FileVersion, String>,
    ),
    Copied(Result<(), String>),
}

pub(super) struct PreviewTarget {
    pub(super) viewport: PhysicalSize<u32>,
    pub(super) texture_limit: u32,
}

impl Display {
    pub(super) fn preview_target(&self) -> PreviewTarget {
        PreviewTarget {
            viewport: self.window.inner_size(),
            texture_limit: self.gpu.max_texture_dimension(),
        }
    }
}

impl PreviewTarget {
    fn reduced_size(&self, source: Size) -> Option<Size> {
        const LARGE_IMAGE_BYTES: usize = 32 * 1024 * 1024;
        const MIN_PREVIEW_EDGE: f64 = 1024.0;
        const MAX_PREVIEW_EDGE: f64 = 2048.0;
        let longest = f64::from(source.width.max(source.height));
        let texture_limit = f64::from(self.texture_limit);

        let max_edge = if longest > texture_limit || source.bytes() > LARGE_IMAGE_BYTES {
            // Fit in physical pixels, with room for moderate zoom before refinement.
            let width = f64::from(self.viewport.width);
            let height = f64::from(self.viewport.height);
            let limit = if width > 0.0 && height > 0.0 {
                let fit = (width / f64::from(source.width)).min(height / f64::from(source.height));
                (longest * fit * 1.25).clamp(MIN_PREVIEW_EDGE, MAX_PREVIEW_EDGE)
            } else {
                MAX_PREVIEW_EDGE
            };
            limit.min(texture_limit)
        } else {
            texture_limit
        };
        if longest <= max_edge {
            return None;
        }

        let scale = max_edge / longest;
        Some(Size {
            width: (f64::from(source.width) * scale).round().max(1.0) as u32,
            height: (f64::from(source.height) * scale).round().max(1.0) as u32,
        })
    }
}

fn prepare_preview(pixels: &Pixels, target: PreviewTarget) -> Option<Pixels> {
    let original = pixels.size;
    target.reduced_size(original).map(|size| {
        let geometry = Geometry {
            size,
            dx: [f64::from(original.width) / f64::from(size.width), 0.0],
            dy: [0.0, f64::from(original.height) / f64::from(size.height)],
            ..Geometry::new(original)
        };
        pixels.render(geometry)
    })
}

impl Picker {
    pub(super) fn resume_after_cancel(self) -> Option<Next> {
        match self {
            Self::Save {
                next,
                from_confirmation: true,
                ..
            } => next,
            _ => None,
        }
    }
}

impl App {
    pub(super) fn request(&mut self, next: Next, events: &ActiveEventLoop) {
        if self.loading && matches!(next, Next::Exit) {
            self.open_id = self.open_id.wrapping_add(1);
            self.loading = false;
            self.first_photo_since = None;
        }
        if self.busy() || self.saving {
            return;
        }
        if self.has_pending_edit() {
            self.error = Some("Apply or cancel the current edit before continuing.".into());
            self.redraw();
            return;
        }
        self.quit_after_copy = self.copying && matches!(next, Next::Exit);
        if self.quit_after_copy {
            return;
        }
        self.close_annotation();
        self.close_command_line();
        if self
            .document
            .as_ref()
            .is_some_and(|doc| doc.image.modified())
        {
            self.error = None;
            self.pending = Some(next);
        } else {
            self.continue_with(next, events);
        }
    }

    pub(super) fn continue_with(&mut self, next: Next, events: &ActiveEventLoop) {
        match next {
            Next::Open => self.pick(Picker::Open),
            Next::File(path) => self.load(path),
            Next::Exit => events.exit(),
        }
    }

    fn pick(&mut self, picker: Picker) {
        let Some(display) = &self.display else {
            return;
        };
        let dialog = match &picker {
            Picker::Open => Dialog::Open,
            Picker::Save { format, .. } => {
                let Some(doc) = &self.document else {
                    return;
                };
                Dialog::Save {
                    name: doc.output.filename().to_string_lossy().into_owned(),
                    format: *format,
                }
            }
        };
        let window = display.window.clone();
        let proxy = self.proxy.clone();
        let (cancel, receiver) = tokio::sync::oneshot::channel();
        self.picker_id += 1;
        let picker_id = self.picker_id;
        self.picker = Some((picker, cancel));
        self.error = None;
        thread::spawn(move || {
            let _ = proxy.send_event(Event::File(FileEvent::Chosen(
                picker_id,
                files::choose(&window, dialog, receiver),
            )));
        });
    }

    fn can_save(&mut self) -> bool {
        if self.busy() || self.saving {
            return false;
        }
        if self.document.is_none() {
            self.error = Some("Open an image before saving.".into());
            return false;
        }
        if self.has_pending_edit() {
            self.error = Some("Apply or cancel the current edit before saving.".into());
            return false;
        }
        true
    }

    pub(super) fn choose_save(&mut self, quit: bool, from_confirmation: bool) {
        if self.can_save()
            && let Some(doc) = &self.document
        {
            let next = if from_confirmation {
                self.pending.take()
            } else {
                quit.then_some(Next::Exit)
            };
            self.pick(Picker::Save {
                format: doc.output.format,
                next,
                from_confirmation,
            });
        }
    }

    pub(super) fn cancel_picker(&mut self) {
        if let Some((picker, cancel)) = self.picker.take() {
            self.pending = picker.resume_after_cancel();
            let _ = cancel.send(());
        }
    }

    pub(super) fn load(&mut self, path: PathBuf) {
        if let Some(display) = &self.display {
            let target = display.preview_target();
            let _ = self.start_load(path).send(target);
        }
    }

    pub(super) fn start_load(&mut self, path: PathBuf) -> std::sync::mpsc::Sender<PreviewTarget> {
        let path = std::path::absolute(&path).unwrap_or(path);
        let (send_target, receive_target) = std::sync::mpsc::channel();
        if self.profile && self.first_photo_since.is_none() {
            self.first_photo_since = Some(Instant::now());
        }
        self.loading = true;
        self.error = None;
        self.status = None;
        self.open_id = self.open_id.wrapping_add(1);
        let id = self.open_id;
        let proxy = self.proxy.clone();
        let job = Job::new();
        thread::spawn(move || {
            let _job = job.map(Job::enter);
            let decoded = Stage::measure("decode", || match files::open(&path)? {
                OpenedImage::Still(pixels, info) => Ok((pixels, info, None)),
                OpenedImage::Gif(mut stream, info) => {
                    let frame = stream.next_frame()?.ok_or("GIF contains no frames.")?;
                    Ok((
                        frame.pixels,
                        info,
                        Some((stream, frame.delay, frame.transparent)),
                    ))
                }
            });
            let Ok(target) = receive_target.recv() else {
                return;
            };
            let mut playback = None;
            let result = decoded.map(|(pixels, info, gif)| {
                let preview =
                    Stage::measure("prepare_preview", || prepare_preview(&pixels, target));
                let gif = gif.map(|(stream, delay, transparent)| {
                    let limited =
                        pixels.rgba.len() > files::MAX_PLAYBACK_FRAME_BYTES || preview.is_some();
                    let advance = if limited {
                        None
                    } else {
                        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
                        playback = Some((stream, receiver));
                        Some(sender)
                    };
                    LoadedGif {
                        id,
                        delay,
                        transparent,
                        advance,
                        limited,
                    }
                });
                LoadedImage {
                    pixels,
                    preview,
                    info: Box::new(info),
                    gif,
                }
            });
            if proxy
                .send_event(Event::File(FileEvent::Decoded(id, path, job, result)))
                .is_err()
            {
                return;
            }
            if let Some((mut stream, receive_advance)) = playback {
                while receive_advance.recv().is_ok() {
                    let frame = Stage::measure("gif_decode_frame", || stream.next_frame());
                    let finished = !matches!(frame, Ok(Some(_)));
                    if proxy.send_event(Event::GifAdvanced(id, frame)).is_err() || finished {
                        break;
                    }
                }
            }
        });
        send_target
    }

    pub(super) fn save(
        &mut self,
        path: PathBuf,
        format: Format,
        approved: Option<files::FileVersion>,
        next: Option<Next>,
    ) {
        let Some(document) = &self.document else {
            return;
        };
        let source_path = document.path.clone();
        let image = document.image.snapshot();
        let revision = document.image.revision();
        let quality = document.output.quality(format);
        let proxy = self.proxy.clone();
        self.saving = true;
        let job = Job::new();
        self.error = None;
        self.status = None;
        thread::spawn(move || {
            let _job = job.map(Job::enter);
            if let Some(job) = job {
                job.log_start("export");
            }
            let result = Stage::measure("export_total", || {
                files::encode(&path, &source_path, &image, format, approved, quality)
            });
            let _ = proxy.send_event(Event::File(FileEvent::Saved(path, revision, next, result)));
        });
    }

    pub(super) fn copy_image(&mut self) {
        if self.copying {
            return;
        }
        if self.has_pending_edit() {
            self.error = Some("Apply or cancel the current edit before copying.".into());
            return;
        }
        let Some(doc) = &self.document else {
            self.error = Some("Open an image before copying.".into());
            return;
        };
        let image = doc.image.snapshot();
        let proxy = self.proxy.clone();
        self.copying = true;
        self.error = None;
        self.status = None;
        let job = Job::new();
        thread::spawn(move || {
            let _job = job.map(Job::enter);
            let result = Stage::measure("clipboard_total", || files::copy_image(&image));
            let _ = proxy.send_event(Event::File(FileEvent::Copied(result)));
        });
    }

    pub(super) fn save_before_continuing(&mut self) {
        if self.pending.is_some() && self.can_save() {
            let next = self.pending.take();
            self.write_command(None, next);
        }
    }

    pub(super) fn write_command(&mut self, path: Option<PathBuf>, next: Option<Next>) {
        if !self.can_save() {
            return;
        }
        let Some(doc) = &self.document else {
            return;
        };
        let (path, format) = if let Some(path) = path {
            let mut absolute = match std::path::absolute(path) {
                Ok(path) if path.file_name().is_some() => path,
                Ok(_) => {
                    self.error = Some("Enter a path that includes a filename.".into());
                    return;
                }
                Err(error) => {
                    self.error = Some(error.to_string());
                    return;
                }
            };
            let format = if absolute.extension().is_none() {
                absolute.set_extension(doc.output.format.extension());
                doc.output.format
            } else if let Some(format) = Format::from_path(&absolute) {
                format
            } else {
                self.error = Some("Choose a filename with a supported export extension.".into());
                return;
            };
            (absolute, format)
        } else {
            (
                doc.path.with_file_name(doc.output.filename()),
                doc.output.format,
            )
        };

        let approved = doc.saved_paths.get(&path).copied();
        self.save(path, format, approved, next);
    }

    pub(super) fn complete_file_job(&mut self, events: &ActiveEventLoop, event: FileEvent) {
        match event {
            FileEvent::Decoded(id, path, job, result) => {
                if id != self.open_id {
                    return;
                }
                self.loading = false;
                self.photo_job = job;
                let _job = job.map(Job::enter);
                match result {
                    Ok(LoadedImage {
                        pixels: source,
                        preview,
                        info,
                        gif,
                    }) => {
                        let format = info.format;
                        self.source_info = Some(info);
                        if let Some(display) = &mut self.display {
                            if self.profile {
                                eprintln!(
                                    "rimg profile image width={} height={} scale={}",
                                    source.size.width,
                                    source.size.height,
                                    display.window.scale_factor()
                                );
                            }
                            let texture = preview.as_ref().unwrap_or(&source);
                            Stage::measure("upload", || display.gpu.upload_preview(texture));
                            if self.profile {
                                self.first_photo_ready = Some(Instant::now());
                                eprintln!("rimg profile upload_bytes={}", texture.rgba.len());
                            }
                            display.window.set_title(&format!(
                                "{}{} — Rimg",
                                filename(&path),
                                format.title_suffix()
                            ));
                        }
                        self.close_annotation();
                        self.annotation_preview.clear();
                        self.toolbar_focus.clear();
                        if let Some(gif) = gif {
                            self.document = None;
                            self.gif = Some(GifPlayback::new(
                                gif.id,
                                GifFrame {
                                    pixels: source,
                                    delay: gif.delay,
                                    transparent: gif.transparent,
                                },
                                gif.advance,
                                gif.limited,
                                Instant::now(),
                            ));
                            self.status = self.gif.as_ref().map(|gif| {
                                (Instant::now() + Duration::from_secs(4), gif.status().into())
                            });
                        } else {
                            self.gif = None;
                            self.document = Some(OpenDocument {
                                output: ExportSettings::new(&path, format.export_default()),
                                path,
                                image: Document::new(source),
                                saved_paths: HashMap::new(),
                            });
                        }
                        self.crop = None;
                        self.resize = None;
                        self.adjustment = None;
                        self.info_open = false;
                        self.camera.fit();
                    }
                    Err(error) => {
                        self.first_photo_since = None;
                        self.error = Some(format!("Could not open {}: {error}", filename(&path)))
                    }
                }
            }
            FileEvent::Chosen(id, result) if id == self.picker_id => {
                let picker = self.picker.take().map(|(picker, _)| picker);
                match (result, picker) {
                    (Ok(Some(selection)), Some(Picker::Open)) => self.load(selection.path),
                    (Ok(Some(selection)), Some(Picker::Save { format, next, .. })) => {
                        self.save(selection.path, format, selection.approved, next);
                    }
                    (result, Some(picker @ Picker::Save { .. })) => {
                        self.pending = picker.resume_after_cancel();
                        self.error = result.err().map(files::ChooseError::into_message);
                    }
                    (Err(error), Some(Picker::Open)) => {
                        self.error = Some(error.into_message());
                    }
                    _ => {}
                }
            }
            FileEvent::Chosen(_, _) => {}
            FileEvent::Copied(result) => {
                self.copying = false;
                let quit = std::mem::take(&mut self.quit_after_copy);
                match result {
                    Ok(()) if quit => self.request(Next::Exit, events),
                    Ok(()) => {
                        self.status = Some((
                            Instant::now() + Duration::from_secs(4),
                            "Image copied".into(),
                        ))
                    }
                    Err(error) => self.error = Some(format!("Could not copy image: {error}")),
                }
            }
            FileEvent::Saved(path, revision, next, result) => {
                self.saving = false;
                match result {
                    Ok(version) => {
                        if let Some(doc) = &mut self.document {
                            doc.image.mark_saved(revision);
                            doc.saved_paths.insert(path.clone(), version);
                        }
                        self.status = Some((
                            Instant::now() + Duration::from_secs(4),
                            format!("Saved {}", filename(&path)),
                        ));
                        if let Some(next) = next {
                            self.request(next, events);
                        }
                    }
                    Err(error) => {
                        self.error = Some(format!("Could not save {}: {error}", filename(&path)));
                        if self
                            .document
                            .as_ref()
                            .is_some_and(|doc| doc.image.modified())
                        {
                            self.pending = next;
                        }
                    }
                }
            }
        }
    }

    pub(super) fn show_output(&mut self) {
        if let Some(doc) = &self.document {
            self.error = None;
            self.status = Some((
                Instant::now() + Duration::from_secs(4),
                format!("Output: {}", doc.output.filename().to_string_lossy()),
            ));
        } else {
            self.error = Some("Open an image to set its export options.".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_respects_a_simulated_texture_limit_for_a_thin_image() {
        let size = Size::checked(9, 1).unwrap();
        let source = Pixels::new(size, (0..size.bytes() as u8).collect()).unwrap();
        let target = |texture_limit| PreviewTarget {
            viewport: PhysicalSize::new(1200, 800),
            texture_limit,
        };
        assert!(prepare_preview(&source, target(9)).is_none());
        let preview = prepare_preview(&source, target(4)).unwrap();
        assert_eq!(preview.size, Size::checked(4, 1).unwrap());
        assert_eq!(preview.rgba.len(), 16);
        assert_eq!(source.rgba.len(), 36);
    }

    #[test]
    fn large_preview_fits_the_physical_viewport_with_bounded_oversampling() {
        let large = Size::checked(8000, 6000).unwrap();
        let portrait = Size::checked(6000, 8000).unwrap();
        let small = Size::checked(1920, 1080).unwrap();
        let target = |width, height| PreviewTarget {
            viewport: PhysicalSize::new(width, height),
            texture_limit: 8192,
        };
        assert_eq!(
            target(1200, 800).reduced_size(large),
            Some(Size::checked(1333, 1000).unwrap())
        );
        assert_eq!(
            target(1200, 800).reduced_size(portrait),
            Some(Size::checked(768, 1024).unwrap())
        );
        assert_eq!(
            target(3840, 2160).reduced_size(large),
            Some(Size::checked(2048, 1536).unwrap())
        );
        assert_eq!(
            target(0, 0).reduced_size(large),
            Some(Size::checked(2048, 1536).unwrap())
        );
        let panorama = Size::checked(20_000, 800).unwrap();
        assert_eq!(
            target(1200, 800).reduced_size(panorama),
            Some(Size::checked(1500, 60).unwrap())
        );
        assert_eq!(target(640, 360).reduced_size(small), None);
    }

    #[test]
    fn cancelled_save_chooser_restores_only_a_suspended_confirmation() {
        let path = PathBuf::from("another.png");
        let modal_picker = Picker::Save {
            format: Format::Png,
            next: Some(Next::File(path.clone())),
            from_confirmation: true,
        };
        let save_and_quit_picker = Picker::Save {
            format: Format::Png,
            next: Some(Next::Exit),
            from_confirmation: false,
        };
        assert!(
            matches!(modal_picker.resume_after_cancel(), Some(Next::File(file)) if file == path)
        );
        assert!(save_and_quit_picker.resume_after_cancel().is_none());
    }
}
