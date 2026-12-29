use super::{AdjustmentDraft, App, OpenDocument, Resize, filename};
use crate::{
    commands::{Action, ToneControl},
    document::{Adjustments, AspectRatio, CropSelection},
    files::Alpha,
    settings::{self, Shortcuts},
    ui::{
        annotation::Tool,
        chrome,
        command_line::Outcome,
        navigation::{MoreMenu, ToolbarFocus, ToolbarItem},
    },
};
use egui::{Align, Align2, Context, Frame, Layout, Order, Ui, Vec2, vec2};
use std::time::Instant;
use winit::event_loop::ActiveEventLoop;

#[derive(Clone, Copy, Debug)]
pub(super) enum UiAction {
    Command(Action),
    CropRatio(Option<AspectRatio>),
    Dismiss,
    ReloadSettings,
    SaveBeforeContinuing,
    ChooseBeforeContinuing,
    CancelPicker,
    Discard,
    KeepEditing,
    CloseInfo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RatioOption {
    Free,
    Original,
    Fixed(AspectRatio),
}

pub(super) const SAVE_CHOICES: [(&str, UiAction); 4] = [
    ("Save", UiAction::SaveBeforeContinuing),
    ("Save as…", UiAction::ChooseBeforeContinuing),
    ("Discard", UiAction::Discard),
    ("Keep editing", UiAction::KeepEditing),
];

impl App {
    fn action_button(
        shortcuts: &Shortcuts,
        ui: &mut Ui,
        action: Action,
        label: &str,
    ) -> egui::Response {
        let response = ui.add(
            egui::Button::new(label)
                .frame_when_inactive(false)
                .corner_radius(0)
                .min_size(vec2(0.0, 26.0)),
        );
        if let Some(shortcut) = shortcuts.label(action) {
            response.on_hover_text(shortcut)
        } else {
            response
        }
    }

    fn button(
        shortcuts: &Shortcuts,
        ui: &mut Ui,
        action: Action,
        label: &str,
        commands: &mut Vec<UiAction>,
    ) -> bool {
        let response = Self::action_button(shortcuts, ui, action, label);
        if response.clicked() {
            response.surrender_focus();
            commands.push(UiAction::Command(action));
            return true;
        }
        false
    }

    fn toolbar_button(
        focus: &mut ToolbarFocus,
        shortcuts: &Shortcuts,
        ui: &mut Ui,
        action: Action,
        label: &str,
        commands: &mut Vec<UiAction>,
    ) {
        let response = Self::action_button(shortcuts, ui, action, label);
        if focus.control(ui, ToolbarItem::Button(action), &response) || response.clicked() {
            response.surrender_focus();
            commands.push(UiAction::Command(action));
        }
    }

    fn annotation_controls(
        ui: &mut Ui,
        focus: &mut ToolbarFocus,
        tool: &mut Tool,
        shortcuts: &Shortcuts,
        super_pressed: bool,
        commands: &mut Vec<UiAction>,
    ) {
        ui.horizontal_wrapped(|ui| {
            let color = ui.visuals().selection.bg_fill;
            let label = if matches!(tool, Tool::Text(_)) {
                "TEXT"
            } else {
                "PEN"
            };
            chrome::status_segment(ui, label, color, false);
            ui.add_space(4.0);
            tool.ink_controls(ui, focus);
            ui.add_space(4.0);
            if let Tool::Text(text) = tool {
                if let Some(field) = text.input(ui, shortcuts, super_pressed)
                    && focus.control(ui, ToolbarItem::Text, &field)
                {
                    field.request_focus();
                }
                Self::toolbar_button(focus, shortcuts, ui, Action::Apply, "Apply", commands);
                Self::toolbar_button(focus, shortcuts, ui, Action::Cancel, "Cancel", commands);
            } else {
                Self::toolbar_button(focus, shortcuts, ui, Action::Apply, "Done", commands);
            }
        });
    }

    fn ratio_options(
        ui: &mut Ui,
        focus: &mut ToolbarFocus,
        current: RatioOption,
        show_original: bool,
    ) -> Option<RatioOption> {
        let label = match current {
            RatioOption::Free => "Free".to_owned(),
            RatioOption::Original => "Original".to_owned(),
            RatioOption::Fixed(ratio) => ratio.to_string(),
        };
        let response = ui
            .add_sized(
                vec2(64.0, 23.0),
                egui::Button::new(format!("{label} ▾")).truncate(),
            )
            .on_hover_text("Aspect ratio");
        let from_keyboard = focus.control(ui, ToolbarItem::Ratio, &response);
        let menu = egui::Popup::menu(&response).id(ToolbarFocus::ratio_menu_id());
        let menu = if from_keyboard {
            menu.open_memory(Some(egui::SetOpenCommand::Bool(true)))
        } else {
            menu
        };
        menu.show(|ui| {
            let mut chosen = None;
            for (label, ratio) in std::iter::once(("Free", RatioOption::Free))
                .chain(show_original.then_some(("Original", RatioOption::Original)))
                .chain(
                    AspectRatio::PRESETS
                        .into_iter()
                        .map(|(label, ratio)| (label, RatioOption::Fixed(ratio))),
                )
            {
                let selected = current == ratio;
                let button = ui.selectable_label(selected, label);
                if from_keyboard && selected {
                    button.request_focus();
                }
                if button.clicked() {
                    chosen = Some(ratio);
                    ui.close();
                }
            }
            chosen
        })
        .and_then(|result| result.inner)
    }

    fn edit_controls(
        ui: &mut Ui,
        focus: &mut ToolbarFocus,
        shortcuts: &Shortcuts,
        resize: Option<&mut Resize>,
        crop: Option<CropSelection>,
        commands: &mut Vec<UiAction>,
    ) {
        let narrow = ui.available_width() < 420.0;
        let field_width = if narrow { 40.0 } else { 51.0 };
        let spacing = if narrow { 2.0 } else { 8.0 };
        ui.horizontal_wrapped(|ui| {
            if narrow {
                ui.spacing_mut().button_padding.x = 4.0;
            }
            let accent = ui.visuals().selection.bg_fill;
            if let Some(resize) = resize {
                chrome::status_segment(ui, "RESIZE", accent, false);
                ui.add_space(spacing);
                let width = ui
                    .add(egui::TextEdit::singleline(&mut resize.width).desired_width(field_width))
                    .on_hover_text("Width in pixels");
                if focus.control(ui, ToolbarItem::Width, &width) {
                    width.request_focus();
                }
                ui.weak(" × ");
                let height = ui
                    .add(egui::TextEdit::singleline(&mut resize.height).desired_width(field_width))
                    .on_hover_text("Height in pixels");
                if focus.control(ui, ToolbarItem::Height, &height) {
                    height.request_focus();
                }
                ui.add_space(spacing);
                resize.maintain_ratio(width.changed(), height.changed());
                let current = if resize.lock {
                    resize
                        .ratio
                        .map_or(RatioOption::Original, RatioOption::Fixed)
                } else {
                    RatioOption::Free
                };
                match Self::ratio_options(ui, focus, current, true) {
                    Some(RatioOption::Free) => resize.lock = false,
                    Some(RatioOption::Original) => resize.set_ratio(None),
                    Some(RatioOption::Fixed(ratio)) => resize.set_ratio(Some(ratio)),
                    None => {}
                }
            } else if let Some(crop) = crop {
                chrome::status_segment(ui, "CROP", accent, false);
                ui.add_space(spacing);
                let size = crop.rect.size;
                if crop.awaiting_draw() {
                    ui.label("Drag to select");
                } else {
                    ui.label(format!("{} × {} px", size.width, size.height));
                }
                ui.add_space(spacing);
                let current = crop.ratio.map_or(RatioOption::Free, RatioOption::Fixed);
                match Self::ratio_options(ui, focus, current, false) {
                    Some(RatioOption::Free) => commands.push(UiAction::CropRatio(None)),
                    Some(RatioOption::Fixed(ratio)) => {
                        commands.push(UiAction::CropRatio(Some(ratio)))
                    }
                    _ => {}
                }
            }
            if !narrow {
                ui.separator();
            }
            Self::toolbar_button(focus, shortcuts, ui, Action::Cancel, "Cancel", commands);
            Self::toolbar_button(focus, shortcuts, ui, Action::Apply, "Apply", commands);
        });
    }

    fn more_button(
        menu: &mut MoreMenu,
        shortcuts: &Shortcuts,
        ui: &mut Ui,
        action: Action,
        label: &str,
        commands: &mut Vec<UiAction>,
    ) {
        let response = Self::action_button(shortcuts, ui, action, label);
        menu.item(ui, action, &response);
        if response.clicked() {
            response.surrender_focus();
            commands.push(UiAction::Command(action));
            ui.close();
        }
    }

    fn adjust_controls(
        ui: &mut Ui,
        draft: &mut AdjustmentDraft,
        focus: &mut ToolbarFocus,
        shortcuts: &Shortcuts,
        commands: &mut Vec<UiAction>,
    ) {
        let width = ui.available_width();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            chrome::status_segment(ui, "ADJUST", ui.visuals().selection.bg_fill, false);
            ui.spacing_mut().slider_width = (width * 0.15).clamp(56.0, 120.0);
            for (control, item, label) in [
                (
                    ToneControl::Brightness,
                    ToolbarItem::Brightness,
                    "Brightness",
                ),
                (ToneControl::Contrast, ToolbarItem::Contrast, "Contrast"),
            ] {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.label(label);
                    let response = ui.add(
                        egui::Slider::new(
                            control.value(&mut draft.tone),
                            -Adjustments::LIMIT..=Adjustments::LIMIT,
                        )
                        .show_value(false),
                    );
                    let activate = focus.control(ui, item, &response);
                    if response.changed() {
                        ui.ctx().request_repaint();
                    }
                    if activate || draft.focus == Some(control) {
                        response.request_focus();
                        draft.focus = None;
                    }
                    ui.monospace(format!("{:>4}", control.value(&mut draft.tone)));
                });
            }
            Self::toolbar_button(
                focus,
                shortcuts,
                ui,
                Action::ResetAdjustments,
                "Reset",
                commands,
            );
            Self::toolbar_button(focus, shortcuts, ui, Action::Cancel, "Cancel", commands);
            Self::toolbar_button(focus, shortcuts, ui, Action::Apply, "Apply", commands);
        });
    }

    fn image_info(&self, ctx: &Context) -> bool {
        let Some(info) = &self.source_info else {
            return true;
        };
        let dialog = egui::Modal::new("image-info".into())
            .frame(chrome::outlined_panel(&ctx.global_style().visuals))
            .show(ctx, |ui| {
                ui.set_max_width((ctx.content_rect().width() - 36.0).clamp(0.0, 440.0));
                ui.heading("Image info");
                ui.label(&info.filename);
                egui::Grid::new("image-info-fields")
                    .num_columns(2)
                    .show(ui, |ui| {
                        let mut field = |name: &str, value: &str| {
                            ui.weak(name);
                            ui.label(value);
                            ui.end_row();
                        };
                        let format = info
                            .format
                            .title_suffix()
                            .trim_start()
                            .trim_matches(['[', ']']);
                        if format.is_empty() {
                            field("Format", info.format.label());
                        } else {
                            field("Format", format);
                        }
                        field(
                            "Source",
                            &format!("{} × {} px", info.dimensions.width, info.dimensions.height),
                        );
                        if info.oriented != info.dimensions {
                            field(
                                "Oriented",
                                &format!("{} × {} px", info.oriented.width, info.oriented.height),
                            );
                        }
                        if let Some(doc) = &self.document {
                            let size = doc.image.geometry().size;
                            if doc.image.modified() || doc.image.revision() != 0 {
                                field("Current", &format!("{} × {} px", size.width, size.height));
                            }
                        }
                        if let Some(bytes) = info.bytes {
                            field("File size", &format!("{bytes} bytes"));
                        }
                        let alpha = if let Some(gif) = &self.gif {
                            if gif.frame.transparent {
                                "Transparent displayed frame"
                            } else {
                                "Opaque displayed frame"
                            }
                        } else {
                            match info.alpha {
                                Alpha::Opaque => "Opaque",
                                Alpha::OpaqueChannel => "Opaque · alpha channel",
                                Alpha::Transparent => "Transparent pixels",
                            }
                        };
                        field("Transparency", alpha);
                        field("Source color", &info.color);
                        field("Working color", "SDR sRGB · RGBA8");
                    });
                ui.button("Close").clicked()
            });
        dialog.inner || dialog.backdrop_response.clicked()
    }

    fn toolbar(
        ui: &mut Ui,
        focus: &mut ToolbarFocus,
        shortcuts: &Shortcuts,
        document: Option<&OpenDocument>,
        saving: bool,
        zoom_percent: f32,
        commands: &mut Vec<UiAction>,
    ) {
        let wide = ui.available_width() >= 760.0;
        ui.horizontal_wrapped(|ui| {
            let accent = ui.visuals().selection.bg_fill;
            let mode = ui.visuals().text_color();
            chrome::status_segment(ui, "VIEW", mode, false);
            if let Some(doc) = document {
                if !wide && doc.image.modified() {
                    ui.colored_label(accent, " + ")
                        .on_hover_text("Unsaved changes");
                }
                Self::toolbar_button(focus, shortcuts, ui, Action::Open, "Open", commands);
                Self::toolbar_button(focus, shortcuts, ui, Action::Crop, "Crop", commands);
                Self::toolbar_button(focus, shortcuts, ui, Action::Copy, "Copy", commands);
                if wide {
                    Self::toolbar_button(
                        focus,
                        shortcuts,
                        ui,
                        Action::RotateClockwise,
                        "Rotate",
                        commands,
                    );
                    Self::toolbar_button(focus, shortcuts, ui, Action::Resize, "Resize", commands);
                }
                ui.add_enabled_ui(!saving, |ui| {
                    Self::toolbar_button(focus, shortcuts, ui, Action::Save, "Save", commands);
                    if wide {
                        Self::toolbar_button(
                            focus,
                            shortcuts,
                            ui,
                            Action::SaveAs,
                            "Save as",
                            commands,
                        );
                    }
                });
                let size = doc.image.geometry().size;
                let more = ui.button("More");
                let menu = egui::Popup::menu(&more).id(MoreMenu::id());
                let from_end = focus.open_more_from_end();
                let from_keyboard = focus.control(ui, ToolbarItem::More, &more);
                let menu = if from_keyboard {
                    menu.open_memory(Some(egui::SetOpenCommand::Bool(true)))
                } else {
                    menu
                };
                let entry = if from_keyboard {
                    Some(from_end)
                } else if more.clicked() {
                    Some(false)
                } else {
                    None
                };
                let shown = menu.show(|ui| {
                    let more = &mut focus.more;
                    more.begin_layout(entry);
                    egui::ScrollArea::vertical()
                        .max_height((ui.ctx().content_rect().height() - 42.0).max(40.0))
                        .show(ui, |ui| {
                            if !wide {
                                for (action, label) in [
                                    (Action::RotateClockwise, "Rotate right"),
                                    (Action::Resize, "Resize"),
                                ] {
                                    Self::more_button(more, shortcuts, ui, action, label, commands);
                                }
                                if saving {
                                    ui.add_enabled_ui(false, |ui| {
                                        Self::action_button(
                                            shortcuts,
                                            ui,
                                            Action::SaveAs,
                                            "Save as",
                                        );
                                    });
                                } else {
                                    Self::more_button(
                                        more,
                                        shortcuts,
                                        ui,
                                        Action::SaveAs,
                                        "Save as",
                                        commands,
                                    );
                                }
                                ui.separator();
                            }
                            for (action, label) in [
                                (Action::Adjust, "Adjust"),
                                (Action::Info, "Image info"),
                                (Action::Pen, "Pen"),
                                (Action::Text, "Text"),
                                (Action::OpenCmdline, "Command line"),
                                (Action::RotateCounterclockwise, "Rotate left"),
                                (Action::FlipHorizontal, "Flip horizontally"),
                                (Action::FlipVertical, "Flip vertically"),
                                (Action::Undo, "Undo"),
                                (Action::Redo, "Redo"),
                                (Action::Fit, "Fit image"),
                                (Action::Actual, "Actual size"),
                            ] {
                                Self::more_button(more, shortcuts, ui, action, label, commands);
                            }
                            if !wide {
                                ui.separator();
                                ui.set_max_width(260.0);
                                ui.add(egui::Label::new(filename(&doc.path)).truncate())
                                    .on_hover_text(doc.path.to_string_lossy());
                                ui.weak(format!(
                                    "{} × {}   {:.0}%",
                                    size.width, size.height, zoom_percent
                                ));
                                Self::more_button(
                                    more,
                                    shortcuts,
                                    ui,
                                    Action::ToggleToolbar,
                                    "Hide tools",
                                    commands,
                                );
                            }
                        });
                });
                if let Some(shown) =
                    shown.filter(|_| egui::Popup::is_id_open(ui.ctx(), MoreMenu::id()))
                {
                    focus.more.finish_layout(ui.ctx(), shown.response.rect);
                } else {
                    focus.more = MoreMenu::default();
                }
                if wide {
                    Self::toolbar_button(
                        focus,
                        shortcuts,
                        ui,
                        Action::ToggleToolbar,
                        "Hide",
                        commands,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        chrome::status_segment(ui, &format!("{:.0}%", zoom_percent), mode, true);
                        ui.weak(format!(" {} × {} ", size.width, size.height));
                        if doc.image.modified() {
                            ui.colored_label(accent, " [ + ] ")
                                .on_hover_text("Unsaved changes");
                        }
                        ui.add(egui::Label::new(filename(&doc.path)).truncate())
                            .on_hover_text(doc.path.to_string_lossy());
                    });
                }
            } else {
                Self::toolbar_button(focus, shortcuts, ui, Action::Open, "Open", commands);
                Self::toolbar_button(
                    focus,
                    shortcuts,
                    ui,
                    Action::ToggleToolbar,
                    "Hide",
                    commands,
                );
            }
        });
    }

    fn image_context_menu(&self, ui: &mut Ui, commands: &mut Vec<UiAction>) {
        let mut item = |ui: &mut Ui, action, label| {
            if Self::button(&self.settings.keys.editor, ui, action, label, commands) {
                ui.close();
            }
        };
        if let Some(gif) = &self.gif {
            ui.label(gif.status());
            if gif.controls_visible() {
                item(ui, Action::TogglePlayback, gif.button_label());
            }
            item(ui, Action::Open, "Open");
            item(ui, Action::Fit, "Fit image");
            item(ui, Action::Actual, "Actual size");
            item(ui, Action::Info, "Image info");
            return;
        }
        if self.crop.is_some() || self.resize.is_some() || self.adjustment.is_some() {
            if self.crop.is_some() {
                item(ui, Action::RedrawCrop, "Redraw selection");
            }
            item(ui, Action::Apply, "Apply");
            item(ui, Action::Cancel, "Cancel");
            return;
        }

        if let Some(tool) = &self.annotation {
            let label = if matches!(tool, Tool::Text(_)) {
                "Apply text"
            } else {
                "Done"
            };
            item(ui, Action::Apply, label);
            item(ui, Action::Cancel, "Cancel");
            if tool.has_draft() {
                return;
            }
            ui.separator();
        }

        ui.add_enabled_ui(!self.copying, |ui| item(ui, Action::Copy, "Copy image"));
        ui.add_enabled_ui(!self.saving, |ui| {
            item(ui, Action::Save, "Save");
            item(ui, Action::SaveAs, "Save as…");
        });
        ui.separator();
        item(ui, Action::Crop, "Crop");
        item(ui, Action::Resize, "Resize");
        item(ui, Action::Adjust, "Adjust");
        item(ui, Action::Pen, "Pen");
        item(ui, Action::Text, "Text");
        item(ui, Action::RotateClockwise, "Rotate right");
        ui.separator();
        item(ui, Action::Fit, "Fit image");
        item(ui, Action::Actual, "Actual size");
        item(ui, Action::Info, "Image info");
        item(ui, Action::OpenCmdline, "Command line");
        item(
            ui,
            Action::ToggleToolbar,
            if self.toolbar_visible {
                "Hide tools"
            } else {
                "Show tools"
            },
        );
    }

    pub(super) fn ui(
        &mut self,
        root: &mut Ui,
        events: &ActiveEventLoop,
    ) -> Option<crate::graphics::Preview> {
        let ctx = root.ctx().clone();
        let mut commands = Vec::new();
        self.handle_shortcuts(&ctx, events, &mut commands);
        let interactive = !self.busy()
            && self.pending.is_none()
            && self.command_line.is_none()
            && !self.info_open;
        let mut preview = None;
        let mut new_annotation = None;
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show_inside(root, |ui| {
                let geometry = self
                    .document
                    .as_ref()
                    .map(|doc| doc.image.geometry())
                    .or_else(|| {
                        self.gif
                            .as_ref()
                            .map(|gif| crate::document::Geometry::new(gif.frame.pixels.size))
                    });
                if let Some(geometry) = geometry {
                    let slot = ui.painter().add(egui::Shape::Noop);
                    let (mut photo, response) = self.camera.show(
                        ui,
                        geometry,
                        self.crop.as_mut(),
                        interactive,
                        self.annotation.is_none(),
                    );
                    if let Some(doc) = &self.document {
                        photo.adjustments = self
                            .adjustment
                            .as_ref()
                            .map_or_else(|| doc.image.adjustments(), |draft| draft.tone);
                        self.annotation_preview.paint(
                            &ui.painter()
                                .with_clip_rect(photo.rect.intersect(photo.clip)),
                            slot,
                            &photo,
                            doc.image.revision(),
                            doc.image.annotations(),
                        );
                    }
                    if let Some(tool) = &mut self.annotation {
                        new_annotation = tool.canvas(ui, &photo, &response, interactive);
                    }
                    if interactive {
                        response.context_menu(|ui| {
                            self.image_context_menu(ui, &mut commands);
                        });
                    }
                    let zoom = self.camera.magnification(photo.clip, geometry.size)
                        * ctx.pixels_per_point()
                        * 100.0;
                    if (self.zoom_percent - zoom).abs() >= 0.1 {
                        self.zoom_percent = zoom;
                        ctx.request_repaint();
                    }
                    preview = Some(photo);
                }
            });
        if let Some(annotation) = new_annotation {
            self.annotate(annotation);
            ctx.request_repaint();
        }

        if self.document.is_none()
            && self.gif.is_none()
            && !self.loading
            && empty_screen(&ctx, &self.settings.keys.editor, interactive).inner
        {
            commands.push(UiAction::Command(Action::Open));
        }

        let editing = self.crop.is_some() || self.resize.is_some();
        self.toolbar_focus.start_layout();
        if self.toolbar_shown() && self.command_line.is_none() {
            status_line(&ctx, |ui| {
                ui.add_enabled_ui(interactive, |ui| {
                    if let Some(gif) = &self.gif {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(gif.status());
                            let mut buttons = vec![
                                (Action::Open, "Open"),
                                (Action::Fit, "Fit"),
                                (Action::Actual, "Actual size"),
                                (Action::Info, "Image info"),
                            ];
                            if gif.controls_visible() {
                                buttons.insert(0, (Action::TogglePlayback, gif.button_label()));
                            }
                            for (action, label) in buttons {
                                Self::toolbar_button(
                                    &mut self.toolbar_focus,
                                    &self.settings.keys.editor,
                                    ui,
                                    action,
                                    label,
                                    &mut commands,
                                );
                            }
                        });
                    } else if let Some(tool) = &mut self.annotation {
                        Self::annotation_controls(
                            ui,
                            &mut self.toolbar_focus,
                            tool,
                            &self.settings.keys.editor,
                            self.super_pressed,
                            &mut commands,
                        );
                    } else if let Some(draft) = &mut self.adjustment {
                        Self::adjust_controls(
                            ui,
                            draft,
                            &mut self.toolbar_focus,
                            &self.settings.keys.editor,
                            &mut commands,
                        );
                    } else if editing {
                        Self::edit_controls(
                            ui,
                            &mut self.toolbar_focus,
                            &self.settings.keys.editor,
                            self.resize.as_mut(),
                            self.crop,
                            &mut commands,
                        );
                    } else {
                        Self::toolbar(
                            ui,
                            &mut self.toolbar_focus,
                            &self.settings.keys.editor,
                            self.document.as_ref(),
                            self.saving,
                            self.zoom_percent,
                            &mut commands,
                        );
                    }
                });
            });
        }

        self.toolbar_focus.finish_layout();
        if self.info_open && self.image_info(&ctx) {
            self.info_open = false;
        }

        if let Some((expires, _)) = &self.status {
            let remaining = expires.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.status = None;
            } else {
                ctx.request_repaint_after(remaining);
            }
        }
        let choosing = self.picker.is_some();
        let progress = if choosing {
            Some("Waiting for the file chooser…")
        } else if self.loading {
            Some("Opening image…")
        } else if self.saving {
            Some("Saving…")
        } else if self.copying {
            Some("Copying image…")
        } else {
            None
        };
        let confirmation = self.pending.is_some() && !self.busy() && !self.saving;
        let error = self.error.as_deref().filter(|_| !confirmation);
        let notice = error
            .or(progress)
            .or_else(|| self.status.as_ref().map(|(_, text)| text.as_str()));
        if notice.is_some() || self.settings_error.is_some() {
            egui::Area::new("file-notice".into())
                .anchor(Align2::RIGHT_TOP, vec2(-12.0, 12.0))
                .order(Order::Foreground)
                .show(&ctx, |ui| {
                    let max_width = (ctx.content_rect().width() - 48.0).clamp(0.0, 480.0);
                    if let Some(text) = notice {
                        chrome::outlined_panel(ui.visuals()).show(ui, |ui| {
                            ui.set_max_width(max_width);
                            ui.horizontal_wrapped(|ui| {
                                if error.is_none() && progress.is_some() {
                                    ui.spinner();
                                }
                                if error.is_some() {
                                    ui.colored_label(ui.visuals().error_fg_color, text);
                                    if ui.small_button("Dismiss").clicked() {
                                        commands.push(UiAction::Dismiss);
                                    }
                                } else {
                                    ui.label(text);
                                    if choosing && ui.small_button("Cancel").clicked() {
                                        commands.push(UiAction::CancelPicker);
                                    }
                                }
                            });
                        });
                    }
                    if let Some(error) = &self.settings_error {
                        chrome::outlined_panel(ui.visuals()).show(ui, |ui| {
                            ui.set_max_width(max_width);
                            ui.horizontal(|ui| {
                                ui.strong("Configuration error");
                                if ui.small_button("Reload").clicked() {
                                    commands.push(UiAction::ReloadSettings);
                                }
                            });
                            egui::ScrollArea::vertical()
                                .id_salt("configuration-error")
                                .max_height((ctx.content_rect().height() * 0.30).min(180.0))
                                .show(ui, |ui| {
                                    ui.colored_label(ui.visuals().error_fg_color, error);
                                });
                        });
                    }
                });
        }

        if confirmation {
            egui::Modal::new("unsaved".into())
                .frame(chrome::outlined_panel(&ctx.global_style().visuals))
                .show(&ctx, |ui| {
                    ui.set_max_width((ctx.content_rect().width() - 36.0).min(450.0));
                    ui.heading("Save changes?");
                    ui.label("This image has unsaved edits.");
                    if let Some(error) = &self.error {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                    ui.horizontal_wrapped(|ui| {
                        for (index, (label, action)) in SAVE_CHOICES.iter().enumerate() {
                            let button = if index == self.dialog_selection {
                                let accent = ui.visuals().selection.bg_fill;
                                egui::Button::new(
                                    egui::RichText::new(*label).color(settings::ink_on(accent)),
                                )
                                .fill(accent)
                            } else {
                                egui::Button::new(*label)
                            };
                            if ui.add(button).clicked() {
                                commands.push(*action);
                            }
                        }
                    });
                });
        }
        if let Some(line) = &mut self.command_line {
            let outcome = line
                .popup(
                    &ctx,
                    &self.settings.commands,
                    &self.settings.keys.cmdline,
                    self.super_pressed,
                )
                .inner;
            match outcome {
                Outcome::Continue => {}
                Outcome::Close => self.close_command_line(),
                Outcome::Run(command) => {
                    self.close_command_line();
                    self.run_command(command, events);
                }
            }
        }
        for command in commands {
            self.toolbar_focus.clear();
            match command {
                UiAction::Command(action) => self.action(action, events),
                UiAction::CropRatio(ratio) => self.start_crop(ratio),
                UiAction::SaveBeforeContinuing => self.save_before_continuing(),
                UiAction::ChooseBeforeContinuing if self.pending.is_some() => {
                    self.choose_save(false, true);
                }
                UiAction::ChooseBeforeContinuing => {}
                UiAction::CancelPicker => self.cancel_picker(),
                UiAction::Dismiss => {
                    self.error = None;
                    self.status = None;
                }
                UiAction::CloseInfo => self.info_open = false,
                UiAction::ReloadSettings => {
                    self.settings_error = self.settings.reload(&self.config_dir);
                    self.settings.apply_theme(&ctx);
                }
                UiAction::Discard => {
                    if let Some(next) = self.pending.take() {
                        self.continue_with(next, events);
                    }
                }
                UiAction::KeepEditing => {
                    self.pending = None;
                    self.error = None;
                }
            }
            ctx.request_repaint();
        }
        preview
    }
}

fn status_line(ctx: &Context, content: impl FnOnce(&mut Ui)) -> egui::InnerResponse<()> {
    let width = ctx.content_rect().width();
    egui::Area::new("editing-toolbar".into())
        .anchor(Align2::LEFT_BOTTOM, Vec2::ZERO)
        .order(Order::Foreground)
        .default_width(width)
        .show(ctx, |ui| {
            chrome::status_frame(ui.visuals()).show(ui, |ui| {
                ui.set_width((width - 2.0).max(0.0));
                ui.set_min_height(26.0);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                content(ui);
            });
        })
}

fn empty_screen(
    ctx: &Context,
    shortcuts: &Shortcuts,
    interactive: bool,
) -> egui::InnerResponse<bool> {
    egui::Area::new("open-image-empty-state".into())
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            chrome::outlined_panel(ui.visuals())
                .show(ui, |ui| {
                    ui.set_width((ctx.content_rect().width() - 62.0).clamp(0.0, 255.0));
                    ui.vertical_centered(|ui| {
                        ui.heading("Open image");
                        ui.add_space(6.0);
                        let open = ui.add_enabled(interactive, egui::Button::new("Choose image…"));
                        let open = if let Some(shortcut) = shortcuts.label(Action::Open) {
                            open.on_hover_text(shortcut)
                        } else {
                            open
                        };
                        let hints = [
                            (Action::OpenCmdline, "commands"),
                            (Action::ToggleToolbar, "tools"),
                        ]
                        .into_iter()
                        .filter_map(|(action, label)| {
                            shortcuts
                                .label(action)
                                .map(|shortcut| format!("{shortcut} {label}"))
                        })
                        .collect::<Vec<_>>();
                        if !hints.is_empty() {
                            ui.weak(hints.join("   ·   "));
                        }
                        open.clicked()
                    })
                    .inner
                })
                .inner
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        commands::Command,
        document::{AspectRatio, Document, Edit, Pixels, Size},
        files::{ExportSettings, Format},
        settings::Settings,
    };
    use std::{
        collections::HashMap,
        path::{Path, PathBuf},
    };

    #[test]
    fn toolbar_navigation_dispatches_a_button_or_opens_its_menu() {
        let ctx = Context::default();
        let settings = Settings::default();
        let mut focus = ToolbarFocus::default();
        let size = Size::checked(1, 1).unwrap();
        let doc = OpenDocument {
            path: "photo.png".into(),
            image: Document::new(Pixels::new(size, vec![0; size.bytes()]).unwrap()),
            output: ExportSettings::new(Path::new("photo.png"), Format::Png),
            saved_paths: HashMap::new(),
        };
        let render = |focus: &mut ToolbarFocus, saving: bool, events| {
            let mut commands = Vec::new();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(360.0, 640.0),
                )),
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |root| {
                if egui::Popup::is_id_open(root.ctx(), MoreMenu::id()) {
                    App::handle_more_shortcuts(
                        root.ctx(),
                        focus,
                        &settings.keys.menu,
                        false,
                        &mut commands,
                    );
                }
                focus.start_layout();
                status_line(root.ctx(), |ui| {
                    App::toolbar(
                        ui,
                        focus,
                        &settings.keys.editor,
                        Some(&doc),
                        saving,
                        100.0,
                        &mut commands,
                    );
                });
                focus.finish_layout();
            });
            commands
        };

        assert!(render(&mut focus, false, vec![]).is_empty());
        assert!(render(&mut focus, false, vec![]).is_empty());
        focus.focus();
        assert!(
            focus.is_active(),
            "the laid-out toolbar should have focusable controls"
        );
        assert!(focus.navigate(Action::NavigateNext));
        assert!(focus.navigate(Action::NavigateNext));
        assert!(focus.navigate(Action::NavigateActivate));
        assert!(matches!(
            render(&mut focus, false, vec![]).as_slice(),
            [UiAction::Command(Action::Copy)]
        ));
        assert!(!focus.is_active());

        assert!(render(&mut focus, true, vec![]).is_empty());
        focus.focus();
        for _ in 0..3 {
            assert!(focus.navigate(Action::NavigateNext));
        }
        assert!(focus.navigate(Action::NavigateActivate));
        assert!(render(&mut focus, true, vec![]).is_empty());
        assert!(
            egui::Popup::is_any_open(&ctx),
            "activation should skip the disabled Save button and open More"
        );
        assert!(!focus.is_active());

        let key = |key| {
            [true, false]
                .into_iter()
                .map(|pressed| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                })
                .collect()
        };
        assert!(render(&mut focus, true, key(egui::Key::J)).is_empty());
        assert!(matches!(
            render(&mut focus, true, key(egui::Key::Enter)).as_slice(),
            [UiAction::Command(Action::Resize)]
        ));
        assert!(!egui::Popup::is_id_open(&ctx, MoreMenu::id()));

        focus.focus();
        for _ in 0..3 {
            assert!(focus.navigate(Action::NavigateNext));
        }
        let enter_more = settings
            .keys
            .toolbar
            .command(egui::Key::K, egui::Modifiers::NONE, false)
            .and_then(Command::button_action)
            .unwrap();
        assert!(focus.navigate(enter_more));
        assert!(render(&mut focus, true, vec![]).is_empty());
        assert!(egui::Popup::is_id_open(&ctx, MoreMenu::id()));
        assert!(render(&mut focus, true, key(egui::Key::ArrowDown)).is_empty());
        assert!(!egui::Popup::is_id_open(&ctx, MoreMenu::id()));
        assert!(focus.is_active());

        assert!(focus.navigate(enter_more));
        assert!(render(&mut focus, true, vec![]).is_empty());
        assert!(render(&mut focus, true, key(egui::Key::K)).is_empty());
        let outcome = render(&mut focus, true, key(egui::Key::Enter));
        assert!(
            matches!(outcome.as_slice(), [UiAction::Command(Action::Actual)]),
            "{outcome:?}"
        );
        assert!(!egui::Popup::is_id_open(&ctx, MoreMenu::id()));
    }

    #[test]
    fn statusline_spans_the_bottom_in_narrow_and_wide_windows() {
        let ctx = Context::default();
        let settings = Settings::default();
        settings.apply_theme(&ctx);
        let size = Size::checked(20_000, 1).unwrap();
        let mut doc = OpenDocument {
            path: PathBuf::from(format!("{}.png", "very-long-filename-".repeat(20))),
            image: Document::new(Pixels::new(size, vec![0; size.bytes()]).unwrap()),
            output: ExportSettings::new(Path::new("photo.png"), Format::Png),
            saved_paths: HashMap::new(),
        };
        assert!(doc.image.edit(Edit::FlipHorizontal));
        for (width, mode) in [
            (360., "view"),
            (960., "view"),
            (360., "crop"),
            (960., "crop"),
            (360., "resize"),
            (960., "resize"),
        ] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 640.0));
            let mut rect = egui::Rect::NOTHING;
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let _ = ctx.run_ui(input, |root| {
                    rect = status_line(root.ctx(), |ui| {
                        let mut commands = Vec::new();
                        let mut focus = ToolbarFocus::default();
                        if mode == "view" {
                            App::toolbar(
                                ui,
                                &mut focus,
                                &settings.keys.editor,
                                Some(&doc),
                                false,
                                100.0,
                                &mut commands,
                            );
                        } else {
                            let mut resize = Resize::new(size);
                            App::edit_controls(
                                ui,
                                &mut focus,
                                &settings.keys.editor,
                                (mode == "resize").then_some(&mut resize),
                                (mode == "crop").then(|| {
                                    CropSelection::new(
                                        size,
                                        Some(AspectRatio::parse("16:1").unwrap()),
                                    )
                                    .unwrap()
                                }),
                                &mut commands,
                            );
                        }
                    })
                    .response
                    .rect;
                });
            }
            assert!((rect.left() - screen.left()).abs() < 2.0);
            assert!((rect.right() - screen.right()).abs() < 2.0);
            assert!((rect.bottom() - screen.bottom()).abs() < 2.0);
            assert!(
                rect.height() < 35.0,
                "{mode} at {width}: statusline was {rect:?}"
            );
        }
    }

    #[test]
    fn empty_screen_is_centered_in_portrait_and_landscape() {
        let ctx = Context::default();
        let shortcuts = Settings::default().keys.editor;
        for size in [vec2(760.0, 950.0), vec2(960.0, 540.0)] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let mut center = None;
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let _ = ctx.run_ui(input, |ui| {
                    center = Some(
                        empty_screen(ui.ctx(), &shortcuts, true)
                            .response
                            .rect
                            .center(),
                    );
                });
            }
            assert!(center.unwrap().distance(screen.center()) < 2.0);
        }
    }
}
