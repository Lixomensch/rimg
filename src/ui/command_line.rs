use egui::{
    Align, Align2, Area, Context, FontId, Frame, Id, InnerResponse, Margin, Modifiers, Order, Rect,
    Sense, Stroke, TextEdit, Ui, WidgetInfo, WidgetType, pos2,
    text::{CCursor, CCursorRange},
    vec2,
};

use super::chrome;
use crate::{
    commands::{Action, Command, Commands, Completion, completions, parse},
    settings::Shortcuts,
};

#[derive(Default)]
pub struct CommandLine {
    input: String,
    selected: Option<usize>,
    error: Option<String>,
    show_all: bool,
}

pub enum Outcome {
    Continue,
    Close,
    Run(Command),
}

impl CommandLine {
    pub fn id() -> Id {
        Id::new("rimg-command-input")
    }

    pub fn help() -> Self {
        Self {
            show_all: true,
            ..Self::default()
        }
    }

    pub fn popup(
        &mut self,
        ctx: &Context,
        commands: &Commands,
        shortcuts: &Shortcuts,
        super_pressed: bool,
    ) -> InnerResponse<Outcome> {
        let viewport = ctx.content_rect();
        let width = (viewport.width() * 0.73).clamp(0.0, 620.0);
        let top = (viewport.height() * 0.075).clamp(20.0, 72.0);
        Area::new("ex-command-line".into())
            .anchor(Align2::CENTER_TOP, vec2(0.0, top))
            .order(Order::Foreground)
            .default_width(width)
            .show(ctx, |ui| {
                ui.set_width(width);
                self.show(ui, commands, shortcuts, super_pressed)
            })
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        commands: &Commands,
        shortcuts: &Shortcuts,
        super_pressed: bool,
    ) -> Outcome {
        let (mut close, mut submit, mut complete, mut previous, mut next) =
            (false, false, false, false, false);
        ui.input_mut(|input| {
            let mut echo: Option<&str> = None;
            input.events.retain(|event| {
                if let Some(symbol) = echo.take()
                    && matches!(event, egui::Event::Text(text) if text.eq_ignore_ascii_case(symbol))
                {
                    return false;
                }
                let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    repeat,
                    ..
                } = *event
                else {
                    return true;
                };
                let modifiers = Modifiers {
                    mac_cmd: super_pressed,
                    ..modifiers
                };
                let action = shortcuts
                    .command(key, modifiers, repeat)
                    .and_then(Command::button_action);
                let symbol = key.symbol_or_name();
                let printable = symbol.len() == 1 && symbol.as_bytes()[0].is_ascii_graphic();
                match action {
                    Some(Action::Cancel) => close = true,
                    Some(Action::Apply | Action::CmdlineSubmit) => submit = true,
                    Some(Action::FocusToolbar | Action::CmdlineComplete) => complete = true,
                    Some(Action::NavigatePrevious | Action::CmdlinePrevious) => previous = true,
                    Some(Action::NavigateNext | Action::CmdlineNext) => next = true,
                    Some(Action::MoveUp | Action::MoveDown)
                        if modifiers.ctrl || modifiers.alt || modifiers.mac_cmd || !printable =>
                    {
                        previous |= action == Some(Action::MoveUp);
                        next |= action == Some(Action::MoveDown);
                    }
                    _ => return true,
                }
                echo = Some(symbol);
                false
            });
        });
        if close {
            return Outcome::Close;
        }

        let id = Self::id();
        ui.memory_mut(|mem| mem.request_focus(id));
        let accent = ui.visuals().selection.bg_fill;
        let surface = ui.visuals().extreme_bg_color;
        let prompt = chrome::outlined_panel(ui.visuals()).show(ui, |ui| {
            ui.horizontal(|ui| {
                let (icon, _) = ui.allocate_exact_size(vec2(10.0, 21.0), Sense::hover());
                let center = icon.center();
                ui.painter().add(egui::Shape::line(
                    vec![
                        center + vec2(-2.0, -4.0),
                        center + vec2(2.0, 0.0),
                        center + vec2(-2.0, 4.0),
                    ],
                    Stroke::new(1.6_f32, accent),
                ));
                ui.style_mut().visuals.text_cursor.stroke = Stroke::new(2.0_f32, accent);
                TextEdit::singleline(&mut self.input)
                    .id(id)
                    .font(FontId::monospace(15.0))
                    .frame(Frame::NONE)
                    .margin(Margin::ZERO)
                    .vertical_align(Align::Center)
                    .desired_width(ui.available_width())
                    .min_size(vec2(0.0, 21.0))
                    .lock_focus(true)
                    .return_key(None)
                    .show(ui)
            })
            .inner
        });
        let title = ui
            .painter()
            .layout_no_wrap("Cmdline".into(), FontId::monospace(13.0), accent);
        let label = Rect::from_center_size(prompt.response.rect.center_top(), title.size());
        ui.painter()
            .rect_filled(label.expand2(vec2(8.0, 0.0)), 0, surface);
        ui.painter().galley(label.min, title, accent);

        let mut field = prompt.inner;
        if field.response.changed() {
            self.selected = None;
            self.error = None;
            self.show_all = false;
        }

        let matches = completions(commands, &self.input);
        let arguments = matches.first().is_some_and(|entry| entry.argument);
        let mut index = self
            .selected
            .filter(|index| *index < matches.len())
            .or_else(|| {
                matches
                    .iter()
                    .position(|entry| entry.input == self.input.trim())
            })
            .unwrap_or(0);
        if !matches.is_empty() && (previous || next) {
            if arguments && self.selected.is_none() {
                index = if next { 0 } else { matches.len() - 1 };
            } else {
                let step = if next { 1 } else { matches.len() - 1 };
                index = (index + step) % matches.len();
            }
            self.selected = Some(index);
        }

        let has_submit = shortcuts
            .label(Action::Apply)
            .or_else(|| shortcuts.label(Action::CmdlineSubmit))
            .is_some();
        let has_cancel = shortcuts.label(Action::Cancel).is_some();
        if !has_submit || !has_cancel {
            ui.horizontal(|ui| {
                if !has_submit {
                    submit |= ui.small_button("Run").clicked();
                }
                if !has_cancel {
                    close |= ui.small_button("Close").clicked();
                }
            });
        }
        if close {
            return Outcome::Close;
        }

        if submit {
            if self.input.trim().is_empty() && self.selected.is_none() {
                return Outcome::Close;
            }
            let input = matches
                .get(index)
                .filter(|entry| !entry.argument || self.selected.is_some())
                .map_or(self.input.as_str(), |entry| entry.input.as_ref());
            match parse(commands, input) {
                Ok(Command::Help) => {
                    self.input.clear();
                    self.selected = None;
                    self.error = None;
                    self.show_all = true;
                    ui.ctx().request_repaint();
                    return Outcome::Continue;
                }
                Ok(command) => return Outcome::Run(command),
                Err(error) => self.error = Some(error),
            }
        }

        if !matches.is_empty() {
            if complete {
                self.input = completed_input(&matches[index]);
                self.selected = None;
                self.error = None;
                self.show_all = false;
                cursor_to_end(&mut field, ui.ctx(), id, &self.input);
                ui.ctx().request_repaint();
            } else if !self.input.trim().is_empty() || self.show_all || self.selected.is_some() {
                let mut chosen = None;
                Frame::new()
                    .fill(surface)
                    .stroke(Stroke::new(1.0_f32, ui.visuals().window_stroke.color))
                    .corner_radius(5)
                    .inner_margin(4)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(156.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                for (row, entry) in matches.iter().enumerate() {
                                    let selected =
                                        row == index && (!arguments || self.selected.is_some());
                                    let response = completion_row(ui, entry, selected);
                                    if row == index
                                        && (next || previous || field.response.changed())
                                    {
                                        response.scroll_to_me(Some(Align::Center));
                                    }
                                    if response.clicked() {
                                        chosen = Some(completed_input(entry));
                                    }
                                }
                            });
                    });
                if let Some(name) = chosen {
                    self.input = name;
                    self.selected = None;
                    self.error = None;
                    self.show_all = false;
                    cursor_to_end(&mut field, ui.ctx(), id, &self.input);
                    ui.ctx().request_repaint();
                }
            }
        }

        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        Outcome::Continue
    }
}

fn completed_input(entry: &Completion<'_>) -> String {
    let mut input = entry.input.to_string();
    if entry.has_arguments {
        input.push(' ');
    }
    input
}

fn completion_row(ui: &mut Ui, entry: &Completion<'_>, selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 25.0), Sense::click());
    let visuals = ui.visuals();
    let accent = visuals.selection.bg_fill;
    if selected || response.hovered() {
        let fill = if selected {
            accent.gamma_multiply(0.19)
        } else {
            visuals.widgets.hovered.weak_bg_fill
        };
        ui.painter().rect_filled(rect, 3, fill);
    }
    let name_x = rect.left() + 9.0;
    let description_x = name_x + (rect.width() * 0.40).min(174.0);
    let description_rect = Rect::from_min_max(
        pos2(description_x, rect.top()),
        rect.right_bottom() - vec2(9.0, 0.0),
    );
    let name_rect = Rect::from_min_max(
        pos2(name_x, rect.top()),
        pos2(description_x - 8.0, rect.bottom()),
    );
    ui.painter_at(name_rect).text(
        name_rect.left_center(),
        Align2::LEFT_CENTER,
        if entry.argument {
            entry.label.to_owned()
        } else {
            format!(":{}", entry.label)
        },
        FontId::monospace(13.0),
        if selected {
            accent
        } else {
            visuals.text_color()
        },
    );
    ui.painter_at(description_rect).text(
        description_rect.left_center(),
        Align2::LEFT_CENTER,
        entry.description,
        FontId::monospace(12.0),
        visuals.weak_text_color(),
    );
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            entry.label,
        )
    });
    response.on_hover_text(format!(":{}  {}", entry.input, entry.description))
}

fn cursor_to_end(field: &mut egui::text_edit::TextEditOutput, ctx: &Context, id: Id, text: &str) {
    field
        .state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(text.chars().count()))));
    field.state.clone().store(ctx, id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{files::Format, settings::Settings};
    use egui::Key;

    fn submit_from_field(text: &str, keys: &[Key]) -> Outcome {
        let ctx = Context::default();
        let settings = Settings::default();
        let mut line = CommandLine::default();
        let mut frame = |events| {
            let mut outcome = Outcome::Continue;
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                outcome = line.show(ui, &settings.commands, &settings.keys.cmdline, false)
            });
            outcome
        };
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };

        frame(vec![]);
        frame(vec![egui::Event::Text(text.into())]);
        for &shortcut in keys {
            frame(vec![key(shortcut)]);
        }
        frame(vec![key(Key::Enter)])
    }

    #[test]
    fn vim_movement_letters_remain_text_in_the_command_line() {
        let ctx = Context::default();
        let settings = Settings::default();
        let mut line = CommandLine::default();
        let mut frame = |events| {
            let mut outcome = Outcome::Continue;
            let _ = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    outcome = line.show(ui, &settings.commands, &settings.keys.cmdline, false);
                },
            );
            outcome
        };
        let press = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };

        frame(vec![]);
        let mut input = vec![egui::Event::Text("name ".into())];
        for (key, letter) in [(Key::H, "h"), (Key::J, "j"), (Key::K, "k"), (Key::L, "l")] {
            input.extend([press(key), egui::Event::Text(letter.into())]);
        }
        frame(input);
        assert!(
            matches!(frame(vec![press(Key::Enter)]), Outcome::Run(Command::Name(Some(name))) if name == "hjkl")
        );
    }

    #[test]
    fn command_field_accepts_text_completes_and_submits() {
        assert!(matches!(
            submit_from_field("rot", &[Key::Tab]),
            Outcome::Run(Command::Edit(Action::RotateClockwise))
        ));
    }

    #[test]
    fn enter_runs_the_highlighted_suggestion_and_preserves_arguments() {
        assert!(matches!(
            submit_from_field("s", &[]),
            Outcome::Run(Command::Edit(Action::SaveAs))
        ));
        assert!(matches!(
            submit_from_field("s", &[Key::ArrowDown]),
            Outcome::Run(Command::SaveAsQuit)
        ));
        assert!(matches!(
            submit_from_field("sav", &[]),
            Outcome::Run(Command::Edit(Action::SaveAs))
        ));
        assert!(matches!(
            submit_from_field("format webp", &[]),
            Outcome::Run(Command::Format(Some(Format::WebP)))
        ));
        assert!(matches!(submit_from_field("", &[]), Outcome::Close));
    }

    #[test]
    fn argument_completion_only_replaces_input_when_selected_or_completed() {
        use crate::document::AspectRatio;

        assert!(matches!(
            submit_from_field("crop ", &[]),
            Outcome::Run(Command::Edit(Action::Crop))
        ));
        assert!(
            matches!(submit_from_field("crop 1:", &[Key::Tab]), Outcome::Run(Command::Crop(ratio))
            if ratio == AspectRatio::parse("1:1").unwrap())
        );
        assert!(
            matches!(submit_from_field("crop", &[Key::Tab, Key::ArrowDown]), Outcome::Run(Command::Crop(ratio))
            if ratio == AspectRatio::parse("1:1").unwrap())
        );
        assert!(matches!(
            submit_from_field("crop ", &[Key::ArrowUp]),
            Outcome::Run(Command::Edit(Action::Crop))
        ));
        assert!(matches!(
            submit_from_field("format w", &[Key::Tab]),
            Outcome::Run(Command::Format(Some(Format::WebP)))
        ));
        assert!(
            matches!(submit_from_field("e file name.png", &[Key::Tab]), Outcome::Run(Command::Open(Some(path)))
            if path == std::path::Path::new("file name.png"))
        );
    }

    #[test]
    fn popup_is_centered_near_the_top_and_expands_for_completions() {
        let ctx = Context::default();
        let settings = Settings::default();
        let mut line = CommandLine::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(960.0, 800.0));
        let mut frame = |events| {
            let mut rect = Rect::NOTHING;
            let input = egui::RawInput {
                events,
                screen_rect: Some(screen),
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                rect = line
                    .popup(ui.ctx(), &settings.commands, &settings.keys.cmdline, false)
                    .response
                    .rect
            });
            rect
        };

        frame(vec![]);
        let empty = frame(vec![]);
        let query = frame(vec![egui::Event::Text("s".into())]);
        assert!((empty.center().x - screen.center().x).abs() <= 2.0);
        assert!((empty.top() - 60.0).abs() <= 2.0);
        assert!(empty.height() < 50.0);
        assert!(query.height() > empty.height() + 25.0);
    }
}
