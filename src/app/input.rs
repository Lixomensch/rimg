use super::{App, UiAction, ui::SAVE_CHOICES};
use crate::{
    commands::{Action, Command},
    settings::Shortcuts,
    ui::{
        annotation::Tool,
        navigation::{self, MenuNavigation, MoreMenu, ToolbarFocus},
    },
};
use egui::Context;
use std::time::Instant;
use winit::event_loop::ActiveEventLoop;

fn navigate_dialog(selection: &mut usize, action: Action, commands: &mut Vec<UiAction>) -> bool {
    match action {
        Action::NavigatePrevious
        | Action::NavigateNext
        | Action::MoveLeft
        | Action::MoveRight
        | Action::FocusToolbar => {
            *selection = navigation::step(*selection, SAVE_CHOICES.len(), action);
        }
        Action::Apply | Action::NavigateActivate => commands.push(SAVE_CHOICES[*selection].1),
        Action::Cancel => commands.push(UiAction::KeepEditing),
        _ => return false,
    }
    true
}

fn consume_navigation(ctx: &Context, modifiers: egui::Modifiers, key: egui::Key) {
    ctx.input_mut(|input| {
        input.consume_key(modifiers, key);
    });
    // Egui schedules its own Tab/arrow traversal before the app handles input.
    ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
}

#[derive(Default)]
pub(super) struct CropRepeat {
    held: Option<(egui::Key, egui::Modifiers, Instant)>,
}

impl CropRepeat {
    pub(super) fn reset(&mut self) {
        self.held = None;
    }

    fn released(&mut self, key: egui::Key) {
        if self.held.is_some_and(|(held_key, _, _)| held_key == key) {
            self.reset();
        }
    }

    fn multiplier(
        &mut self,
        key: egui::Key,
        modifiers: egui::Modifiers,
        repeat: bool,
        now: Instant,
    ) -> i32 {
        const HOLD_MS: u128 = 300;
        const RAMP_MS: u128 = 150;
        const MAX_MULTIPLIER: u128 = 12;

        if repeat
            && let Some((held_key, held_modifiers, started_at)) = self.held
            && (held_key, held_modifiers) == (key, modifiers)
        {
            let held_ms = now.saturating_duration_since(started_at).as_millis();
            return (1 + held_ms.saturating_sub(HOLD_MS) / RAMP_MS).min(MAX_MULTIPLIER) as i32;
        }

        self.held = Some((key, modifiers, now));
        1
    }
}

impl App {
    pub(super) fn close_more(ctx: &Context, focus: &mut ToolbarFocus, return_to_bar: bool) {
        egui::Popup::close_id(ctx, MoreMenu::id());
        focus.more = MoreMenu::default();
        if return_to_bar {
            focus.focus_more();
        } else {
            focus.clear();
        }
        ctx.request_repaint();
    }

    pub(super) fn handle_more_shortcuts(
        ctx: &Context,
        focus: &mut ToolbarFocus,
        shortcuts: &Shortcuts,
        super_pressed: bool,
        commands: &mut Vec<UiAction>,
    ) {
        if focus.more.pointer_left(ctx) {
            Self::close_more(ctx, focus, false);
            return;
        }
        for event in ctx.input(|input| input.events.clone()) {
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                repeat,
                ..
            } = event
            else {
                continue;
            };
            let modifiers = egui::Modifiers {
                mac_cmd: super_pressed,
                ..modifiers
            };
            let Some(action) = shortcuts
                .command(key, modifiers, repeat)
                .and_then(Command::button_action)
            else {
                continue;
            };
            let Some(outcome) = focus.more.navigate(action) else {
                continue;
            };
            consume_navigation(ctx, modifiers, key);
            match outcome {
                MenuNavigation::Moved => ctx.request_repaint(),
                MenuNavigation::Back => {
                    Self::close_more(ctx, focus, true);
                    break;
                }
                MenuNavigation::Activate(action) => {
                    Self::close_more(ctx, focus, false);
                    commands.push(UiAction::Command(action));
                    break;
                }
            }
        }
    }

    pub(super) fn handle_shortcuts(
        &mut self,
        ctx: &Context,
        events: &ActiveEventLoop,
        commands: &mut Vec<UiAction>,
    ) {
        if self.crop.is_none()
            || self.busy()
            || self.pending.is_some()
            || self.command_line.is_some()
            || self.toolbar_focus.is_active()
            || egui::Popup::is_any_open(ctx)
            || ctx.input(|input| input.pointer.any_pressed())
        {
            self.crop_repeat.reset();
        }
        if egui::Popup::is_id_open(ctx, ToolbarFocus::ratio_menu_id()) {
            if self.crop.is_none() && self.resize.is_none() {
                egui::Popup::close_id(ctx, ToolbarFocus::ratio_menu_id());
            } else {
                return;
            }
        }
        if egui::Popup::is_id_open(ctx, MoreMenu::id()) {
            if !self.toolbar_shown()
                || self.busy()
                || self.pending.is_some()
                || self.command_line.is_some()
            {
                Self::close_more(ctx, &mut self.toolbar_focus, false);
            } else {
                Self::handle_more_shortcuts(
                    ctx,
                    &mut self.toolbar_focus,
                    &self.settings.keys.menu,
                    self.super_pressed,
                    commands,
                );
                return;
            }
        }
        if !self.toolbar_shown()
            || self.busy()
            || self.pending.is_some()
            || self.command_line.is_some()
            || egui::Popup::is_any_open(ctx)
            || ctx.input(|input| {
                input
                    .events
                    .iter()
                    .any(|event| matches!(event, egui::Event::PointerButton { pressed: true, .. }))
            })
        {
            self.toolbar_focus.clear();
        }
        if self.pending.is_none() || self.busy() || self.saving {
            self.dialog_selection = 0;
        }
        if self.command_line.is_some() || egui::Popup::is_any_open(ctx) {
            return;
        }
        let keys = ctx.input(|input| input.events.clone());
        for event in keys {
            let egui::Event::Key {
                key,
                pressed,
                modifiers,
                repeat,
                ..
            } = event
            else {
                continue;
            };
            if !pressed {
                self.crop_repeat.released(key);
                continue;
            }
            let modifiers = egui::Modifiers {
                mac_cmd: self.super_pressed,
                ..modifiers
            };
            if self.info_open {
                let action = self
                    .settings
                    .keys
                    .dialog
                    .command(key, modifiers, repeat)
                    .and_then(Command::button_action);
                if matches!(
                    action,
                    Some(Action::Cancel | Action::Apply | Action::NavigateActivate)
                ) {
                    consume_navigation(ctx, modifiers, key);
                    commands.push(UiAction::CloseInfo);
                    break;
                }
                continue;
            }
            if self.pending.is_some() && !self.busy() {
                if !self.saving
                    && let Some(action) = self
                        .settings
                        .keys
                        .dialog
                        .command(key, modifiers, repeat)
                        .and_then(Command::button_action)
                    && navigate_dialog(&mut self.dialog_selection, action, commands)
                {
                    consume_navigation(ctx, modifiers, key);
                    if matches!(
                        action,
                        Action::Apply | Action::NavigateActivate | Action::Cancel
                    ) {
                        break;
                    }
                }
                continue;
            }

            if self.toolbar_focus.is_active()
                && let Some(action) = self
                    .settings
                    .keys
                    .toolbar
                    .command(key, modifiers, repeat)
                    .and_then(Command::button_action)
                && self.toolbar_focus.navigate(action)
            {
                consume_navigation(ctx, modifiers, key);
                if matches!(
                    action,
                    Action::Apply
                        | Action::NavigateActivate
                        | Action::MoveUp
                        | Action::OpenToolbarMenu
                ) {
                    break;
                }
                continue;
            }

            let Some(command) = self
                .settings
                .keys
                .editor
                .command(key, modifiers, repeat)
                .cloned()
            else {
                continue;
            };
            let action = command.button_action();
            if self.busy() {
                if self.picker.is_some() && action == Some(Action::Cancel) {
                    self.cancel_picker();
                    break;
                }
                continue;
            }
            let editing_text = matches!(self.annotation, Some(Tool::Text(_)));
            if editing_text && action == Some(Action::TextNewline) {
                continue;
            }
            if ctx.text_edit_focused()
                && !matches!(
                    action,
                    Some(Action::Apply | Action::ApplyText | Action::Cancel)
                )
            {
                continue;
            }
            self.toolbar_focus.clear();
            if action == Some(Action::FocusToolbar) && self.toolbar_shown() {
                consume_navigation(ctx, modifiers, key);
                ctx.memory_mut(|memory| {
                    if let Some(id) = memory.focused() {
                        memory.surrender_focus(id);
                    }
                });
            }
            if action == Some(Action::TogglePlayback) && self.gif.is_some() {
                consume_navigation(ctx, modifiers, key);
            }
            if self.adjustment.is_some() && matches!(action, Some(Action::Apply | Action::Cancel)) {
                consume_navigation(ctx, modifiers, key);
                self.action(action.expect("adjustment confirmation"), events);
                break;
            }
            if action == Some(Action::OpenCmdline)
                || (editing_text
                    && matches!(
                        action,
                        Some(Action::Apply | Action::ApplyText | Action::Cancel)
                    ))
            {
                ctx.input_mut(|input| {
                    input.consume_key(modifiers, key);
                    if action == Some(Action::OpenCmdline) {
                        let symbol = key.symbol_or_name();
                        input.events.retain(|event| {
                            !matches!(event,
                            egui::Event::Text(text) if text.eq_ignore_ascii_case(symbol))
                        });
                    }
                });
            }
            if editing_text && matches!(action, Some(Action::Apply | Action::ApplyText)) {
                commands.push(UiAction::Command(Action::Apply));
                break;
            }

            if self.crop.is_some() {
                let adjustment = match command {
                    Command::AdjustCrop { dx, dy, resize } => Some((dx, dy, resize)),
                    Command::Edit(action) => {
                        action.crop_direction().map(|(dx, dy)| (dx, dy, false))
                    }
                    _ => None,
                };
                if let Some((dx, dy, resize)) = adjustment {
                    let multiplier =
                        self.crop_repeat
                            .multiplier(key, modifiers, repeat, Instant::now());
                    consume_navigation(ctx, modifiers, key);
                    self.nudge_crop(dx, dy, resize, multiplier);
                    continue;
                }
            }
            self.crop_repeat.reset();
            self.run_command(command, events);
            if self.command_line.is_some() {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use std::time::Duration;

    #[test]
    fn held_crop_key_accelerates_to_a_cap_and_restarts_after_release() {
        use egui::{Key, Modifiers};

        let start = Instant::now();
        let tick = |milliseconds| start + Duration::from_millis(milliseconds);
        let mut hold = CropRepeat::default();
        let key = Key::ArrowRight;
        assert_eq!(hold.multiplier(key, Modifiers::SHIFT, false, start), 1);
        assert_eq!(hold.multiplier(key, Modifiers::SHIFT, true, tick(400)), 1);
        assert_eq!(hold.multiplier(key, Modifiers::SHIFT, true, tick(450)), 2);
        assert_eq!(hold.multiplier(key, Modifiers::SHIFT, true, tick(1_050)), 6);
        assert_eq!(
            hold.multiplier(key, Modifiers::SHIFT, true, tick(9_000)),
            12
        );

        assert_eq!(hold.multiplier(key, Modifiers::ALT, true, tick(9_010)), 1);
        hold.released(key);
        assert_eq!(hold.multiplier(key, Modifiers::ALT, true, tick(10_000)), 1);
        assert_eq!(
            hold.multiplier(Key::ArrowLeft, Modifiers::ALT, true, tick(20_000)),
            1
        );
    }

    #[test]
    fn dialog_navigation_highlights_without_running_a_choice() {
        use egui::{Key, Modifiers};

        let settings = Settings::default();
        let action = |key| {
            settings
                .keys
                .dialog
                .command(key, Modifiers::NONE, false)
                .and_then(Command::button_action)
                .unwrap()
        };
        let mut selection = 0;
        let mut commands = Vec::new();
        assert!(navigate_dialog(
            &mut selection,
            action(Key::H),
            &mut commands
        ));
        assert_eq!(selection, 3);
        assert!(navigate_dialog(
            &mut selection,
            action(Key::ArrowLeft),
            &mut commands
        ));
        assert_eq!(selection, 2);
        assert!(commands.is_empty());
        assert!(navigate_dialog(
            &mut selection,
            action(Key::Enter),
            &mut commands
        ));
        assert!(matches!(commands.pop(), Some(UiAction::Discard)));
        assert!(navigate_dialog(
            &mut selection,
            action(Key::Escape),
            &mut commands
        ));
        assert!(matches!(commands.pop(), Some(UiAction::KeepEditing)));
        assert_eq!(
            settings
                .keys
                .editor
                .command(Key::H, Modifiers::SHIFT, false),
            Some(&Command::Edit(Action::FlipHorizontal))
        );
    }
}
