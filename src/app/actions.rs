use super::{AdjustmentDraft, App, Next, Resize};
use crate::{
    annotation::Annotation,
    commands::{Action, Command, ToneControl},
    document::{AspectRatio, CropSelection, Edit, Size},
    ui::{
        annotation::{TextDraft, Tool},
        command_line::CommandLine,
    },
};
use std::time::{Duration, Instant};
use winit::event_loop::ActiveEventLoop;

impl Resize {
    pub(super) fn new(size: Size) -> Self {
        Self {
            width: size.width.to_string(),
            height: size.height.to_string(),
            lock: true,
            original: size,
            ratio: None,
        }
    }
    pub(super) fn maintain_ratio(&mut self, width_changed: bool, height_changed: bool) {
        if !self.lock {
            return;
        }
        let ratio = self.ratio.map_or_else(
            || f64::from(self.original.width) / f64::from(self.original.height),
            AspectRatio::factor,
        );
        if width_changed && let Ok(width) = self.width.parse::<u32>() {
            self.height = (f64::from(width) / ratio).round().max(1.0).to_string();
        } else if height_changed && let Ok(height) = self.height.parse::<u32>() {
            self.width = (f64::from(height) * ratio).round().max(1.0).to_string();
        }
    }
    pub(super) fn set_ratio(&mut self, ratio: Option<AspectRatio>) {
        self.ratio = ratio;
        self.lock = true;
        if !self.width.parse::<u32>().is_ok_and(|width| width > 0) {
            self.width = self.original.width.to_string();
        }
        self.maintain_ratio(true, false);
    }

    pub(super) fn size(&self) -> Result<Size, String> {
        let invalid = |_| "Enter a positive pixel dimension for width and height".to_owned();
        Size::checked(
            self.width.parse().map_err(invalid)?,
            self.height.parse().map_err(invalid)?,
        )
    }
}

impl App {
    pub(super) fn close_annotation(&mut self) {
        if self.annotation.take().is_some() {
            self.ctx
                .memory_mut(|memory| memory.surrender_focus(TextDraft::text_id()));
        }
    }

    fn start_annotation(&mut self, action: Action) {
        if self.has_pending_edit() {
            self.error = Some("Apply or cancel the current edit before annotating.".into());
            return;
        }
        let Some(doc) = &self.document else {
            self.error = Some("Open an image before annotating.".into());
            return;
        };
        let size = doc.image.geometry().size;
        self.close_annotation();
        self.annotation = Some(if action == Action::Pen {
            Tool::pen(size)
        } else {
            Tool::text(size)
        });
        self.error = None;
    }

    fn apply_annotation(&mut self) {
        let (Some(tool), Some(doc)) = (&self.annotation, &self.document) else {
            return;
        };
        let geometry = doc.image.geometry();
        let mark = match tool {
            Tool::Pen { ink, points } => Annotation::pen(geometry, points, *ink),
            Tool::Text(text) => {
                let Some(mark) = text.annotation(geometry) else {
                    self.error = Some("Place the text box and enter some text.".into());
                    return;
                };
                Some(mark)
            }
        };
        if let Some(mark) = mark {
            self.annotate(mark);
        }
        self.close_annotation();
    }

    pub(super) fn annotate(&mut self, annotation: Annotation) {
        if let Some(doc) = &mut self.document {
            doc.image.annotate(annotation);
            self.error = None;
            self.status = None;
        }
    }

    pub(super) fn start_crop(&mut self, ratio: Option<AspectRatio>) {
        if self.resize.is_some()
            || self.adjustment.is_some()
            || self.annotation.as_ref().is_some_and(Tool::has_draft)
        {
            self.error = Some("Apply or cancel the current edit before cropping.".into());
            return;
        }
        let Some(doc) = &self.document else {
            self.error = Some("Open an image before cropping.".into());
            return;
        };
        let bounds = doc.image.geometry().size;
        let selection = if let Some(mut crop) = self.crop {
            crop.set_ratio(ratio, bounds).map(|()| crop)
        } else {
            CropSelection::new(bounds, ratio)
        };
        match selection {
            Ok(selection) => {
                self.close_annotation();
                self.crop = Some(selection);
                self.crop_repeat.reset();
                self.camera.reset_crop_drag();
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub(super) fn nudge_crop(&mut self, dx: i32, dy: i32, resize: bool, multiplier: i32) {
        if let (Some(crop), Some(doc)) = (&mut self.crop, &self.document) {
            crop.nudge(dx, dy, doc.image.geometry().size, resize, multiplier);
        }
    }

    pub(super) fn toolbar_shown(&self) -> bool {
        self.toolbar_visible
            || self.crop.is_some()
            || self.resize.is_some()
            || self.adjustment.is_some()
            || self.annotation.is_some()
    }

    fn adjust_tone(&mut self, control: Option<ToneControl>, value: Option<i8>) {
        if self.crop.is_some()
            || self.resize.is_some()
            || self.annotation.as_ref().is_some_and(Tool::has_draft)
            || (self.adjustment.is_some() && value.is_some())
        {
            self.error = Some("Apply or cancel the current edit before adjusting.".into());
            return;
        }
        if self.document.is_none() {
            self.error = Some("Open an image before adjusting.".into());
            return;
        }
        self.close_annotation();
        let doc = self.document.as_mut().expect("open still image");
        let mut tone = doc.image.adjustments();
        if let (Some(control), Some(value)) = (control, value) {
            *control.value(&mut tone) = value;
            doc.image.adjust(tone);
        } else {
            self.adjustment
                .get_or_insert(AdjustmentDraft { tone, focus: None })
                .focus = control;
        }
        self.error = None;
    }

    pub(super) fn action(&mut self, action: Action, events: &ActiveEventLoop) {
        if self.busy() {
            return;
        }
        if self.pending.is_some() {
            if action == Action::Cancel {
                self.pending = None;
                self.error = None;
            } else if action == Action::Apply {
                self.save_before_continuing();
            }
            return;
        }
        if action == Action::FocusToolbar {
            if self.toolbar_shown() && !self.ctx.text_edit_focused() {
                self.toolbar_focus.focus();
            }
            return;
        }
        if action == Action::OpenCmdline {
            self.command_line = Some(CommandLine::default());
            return;
        }
        if let Some((dx, dy)) = action.crop_direction() {
            self.nudge_crop(dx, dy, false, 1);
            return;
        }
        if action == Action::RedrawCrop {
            if let Some(selection) = &mut self.crop {
                selection.redraw();
                self.camera.reset_crop_drag();
            }
            return;
        }
        if action == Action::ToggleToolbar {
            self.toolbar_visible = !self.toolbar_visible;
            self.redraw();
            return;
        }
        if action == Action::Open {
            self.request(Next::Open, events);
            return;
        }
        if action == Action::Info {
            self.info_open = self.source_info.is_some();
            return;
        }
        if action == Action::Cancel {
            if self.has_pending_edit() {
                self.error = None;
            }
            self.crop = None;
            self.resize = None;
            self.adjustment = None;
            self.close_annotation();
            return;
        }
        if let Some(gif) = &mut self.gif {
            match action {
                Action::TogglePlayback => gif.toggle(Instant::now()),
                Action::Fit => self.camera.fit(),
                Action::Actual => self.camera.actual(self.ctx.pixels_per_point()),
                _ => self.error = Some("GIF is view-only.".into()),
            }
            self.redraw();
            return;
        }
        match action {
            Action::Adjust => {
                self.adjust_tone(None, None);
                return;
            }
            Action::ResetAdjustments => {
                if let Some(draft) = &mut self.adjustment {
                    draft.tone = Default::default();
                }
                return;
            }
            Action::Apply if self.adjustment.is_some() => {
                if let (Some(draft), Some(doc)) = (self.adjustment.take(), &mut self.document) {
                    doc.image.adjust(draft.tone);
                    self.error = None;
                    self.status = None;
                }
                return;
            }
            Action::Save => {
                self.write_command(None, None);
                return;
            }
            Action::SaveAs => {
                self.choose_save(false, false);
                return;
            }
            Action::Copy => {
                self.copy_image();
                return;
            }
            Action::Pen | Action::Text => {
                self.start_annotation(action);
                return;
            }
            Action::Apply if self.annotation.is_some() => {
                self.apply_annotation();
                return;
            }
            Action::ApplyText => {
                if matches!(self.annotation, Some(Tool::Text(_))) {
                    self.apply_annotation();
                }
                return;
            }
            Action::TextNewline => {
                if let Some(Tool::Text(text)) = &mut self.annotation {
                    text.newline();
                }
                return;
            }
            Action::Crop => {
                self.start_crop(None);
                return;
            }
            Action::Resize if self.annotation.is_some() => {
                if self.annotation.as_ref().is_some_and(Tool::has_draft) {
                    self.error = Some("Apply or cancel the annotation before resizing.".into());
                    return;
                }
                self.close_annotation();
            }
            _ => {}
        }

        let Some(doc) = &mut self.document else {
            return;
        };
        let pixel_scale = self.ctx.pixels_per_point();
        if self.resize.is_some() && action != Action::Apply {
            return;
        }
        if self.adjustment.is_some() && !matches!(action, Action::Fit | Action::Actual) {
            return;
        }
        if self.crop.is_some() && !matches!(action, Action::Apply | Action::Fit | Action::Actual) {
            return;
        }
        if self.annotation.as_ref().is_some_and(Tool::has_draft)
            && !matches!(action, Action::Fit | Action::Actual)
        {
            return;
        }
        let size = doc.image.geometry().size;
        let edit = match action {
            Action::RotateClockwise => Some(Edit::RotateClockwise),
            Action::RotateCounterclockwise => Some(Edit::RotateCounterclockwise),
            Action::FlipHorizontal => Some(Edit::FlipHorizontal),
            Action::FlipVertical => Some(Edit::FlipVertical),
            Action::Resize => {
                self.resize = Some(Resize::new(size));
                None
            }
            Action::Apply => {
                if let Some(crop) = self.crop.take() {
                    Some(Edit::Crop(crop.rect))
                } else if let Some(resize) = &self.resize {
                    match resize.size() {
                        Ok(size) => {
                            self.resize = None;
                            Some(Edit::Resize(size))
                        }
                        Err(error) => {
                            self.error = Some(error);
                            None
                        }
                    }
                } else {
                    None
                }
            }
            Action::Undo => {
                let previous = doc.image.geometry();
                if doc.image.undo() && doc.image.geometry() != previous {
                    self.camera.fit();
                }
                None
            }
            Action::Redo => {
                let previous = doc.image.geometry();
                if doc.image.redo() && doc.image.geometry() != previous {
                    self.camera.fit();
                }
                None
            }
            Action::Fit => {
                self.camera.fit();
                None
            }
            Action::Actual => {
                self.camera.actual(pixel_scale);
                None
            }
            Action::Open
            | Action::Cancel
            | Action::Save
            | Action::SaveAs
            | Action::Copy
            | Action::Info
            | Action::Adjust
            | Action::ResetAdjustments
            | Action::Crop
            | Action::Pen
            | Action::Text
            | Action::ApplyText
            | Action::TextNewline
            | Action::OpenCmdline
            | Action::CmdlineSubmit
            | Action::CmdlineComplete
            | Action::CmdlinePrevious
            | Action::CmdlineNext
            | Action::RedrawCrop
            | Action::FocusToolbar
            | Action::OpenToolbarMenu
            | Action::MoveLeft
            | Action::MoveRight
            | Action::MoveUp
            | Action::MoveDown
            | Action::NavigatePrevious
            | Action::NavigateNext
            | Action::NavigateActivate
            | Action::ToggleToolbar
            | Action::TogglePlayback => None,
        };
        if let Some(edit) = edit {
            self.commit_edit(edit);
        }
    }

    fn commit_edit(&mut self, edit: Edit) {
        if let Some(doc) = &mut self.document {
            let size = doc.image.geometry().size;
            if doc.image.edit(edit) {
                if doc.image.geometry().size != size {
                    self.camera.fit();
                }
                self.error = None;
                self.status = None;
            }
        }
    }

    pub(super) fn close_command_line(&mut self) {
        if self.command_line.take().is_some() {
            self.ctx
                .memory_mut(|mem| mem.surrender_focus(CommandLine::id()));
        }
    }

    pub(super) fn run_command(&mut self, command: Command, events: &ActiveEventLoop) {
        if self.gif.is_some()
            && !matches!(
                command,
                Command::Open(_)
                    | Command::Quit { .. }
                    | Command::Exit
                    | Command::Edit(_)
                    | Command::Help
            )
        {
            self.error = Some("GIF is view-only.".into());
            return;
        }
        match command {
            Command::Open(path) => self.request(path.map_or(Next::Open, Next::File), events),
            Command::Quit { discard: true } => {
                if !self.busy() && !self.saving {
                    events.exit();
                }
            }
            Command::Quit { discard: false } => self.request(Next::Exit, events),
            Command::Exit => {
                if self
                    .document
                    .as_ref()
                    .is_some_and(|doc| doc.image.modified())
                {
                    self.write_command(None, Some(Next::Exit));
                } else {
                    self.request(Next::Exit, events);
                }
            }
            Command::Write { path, quit } => self.write_command(path, quit.then_some(Next::Exit)),
            Command::SaveAsQuit => self.choose_save(true, false),
            Command::Name(name) => {
                if let (Some(doc), Some(name)) = (&mut self.document, name)
                    && let Err(error) = doc.output.set_name(&name)
                {
                    self.error = Some(error);
                    return;
                }
                self.show_output();
            }
            Command::Format(format) => {
                if let (Some(doc), Some(format)) = (&mut self.document, format) {
                    doc.output.format = format;
                }
                self.show_output();
            }
            Command::Quality(quality) => {
                let Some(doc) = &mut self.document else {
                    self.error = Some("Open an image to set its export quality.".into());
                    return;
                };
                if let Some(quality) = quality {
                    doc.output.set_quality(quality);
                }
                let format = doc.output.quality_format();
                let quality = doc.output.quality(format);
                self.error = None;
                self.status = Some((
                    Instant::now() + Duration::from_secs(4),
                    format!("{} quality: {quality}", format.label()),
                ));
            }
            Command::Crop(ratio) => self.start_crop(Some(ratio)),
            Command::AdjustCrop { dx, dy, resize } => {
                self.nudge_crop(dx, dy, resize, 1);
            }
            Command::ResizeRatio(ratio) => {
                if self.resize.is_none() {
                    self.action(Action::Resize, events);
                }
                if let Some(resize) = &mut self.resize {
                    resize.set_ratio(Some(ratio));
                }
            }
            Command::Resize(resize) => {
                if self.has_pending_edit() {
                    self.error = Some("Apply or cancel the current edit before resizing.".into());
                    return;
                }
                let Some(doc) = &self.document else {
                    self.error = Some("Open an image before resizing.".into());
                    return;
                };
                match resize.resolve(doc.image.geometry().size) {
                    Ok(size) => {
                        self.close_annotation();
                        self.commit_edit(Edit::Resize(size));
                    }
                    Err(error) => self.error = Some(error),
                }
            }
            Command::Tone(control, value) => {
                if !self.busy() && self.pending.is_none() {
                    self.adjust_tone(Some(control), value);
                }
            }
            Command::Edit(action) => self.action(action, events),
            Command::Help => self.command_line = Some(CommandLine::help()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_ratio_preset_sets_the_target_and_preserves_manual_dimensions_when_unlocked() {
        let mut resize = Resize::new(Size::checked(1920, 1200).unwrap());
        resize.set_ratio(Some(AspectRatio::parse("16:9").unwrap()));
        assert_eq!(resize.size().unwrap(), Size::checked(1920, 1080).unwrap());
        resize.height = "720".into();
        resize.maintain_ratio(false, true);
        assert_eq!(resize.size().unwrap(), Size::checked(1280, 720).unwrap());
        resize.lock = false;
        resize.height = "900".into();
        resize.maintain_ratio(false, true);
        assert_eq!(resize.size().unwrap(), Size::checked(1280, 900).unwrap());
        resize.set_ratio(None);
        assert_eq!(resize.size().unwrap(), Size::checked(1280, 800).unwrap());
    }
}
