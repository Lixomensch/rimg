use egui::{Response, Stroke, StrokeKind, Ui};

use crate::commands::Action;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarItem {
    Button(Action),
    More,
    Color,
    InkSize,
    Brightness,
    Contrast,
    Text,
    Width,
    Height,
    Ratio,
}

#[derive(Default)]
pub struct ToolbarFocus {
    items: Vec<ToolbarItem>,
    selected: Option<ToolbarItem>,
    activate: bool,
    open_more_from_end: bool,
    pub more: MoreMenu,
}

impl ToolbarFocus {
    pub fn ratio_menu_id() -> egui::Id {
        egui::Id::new("edit-aspect-ratio")
    }

    pub fn is_active(&self) -> bool {
        self.selected.is_some()
    }

    pub fn focus(&mut self) {
        self.selected = self.items.first().copied();
    }

    pub fn clear(&mut self) {
        self.selected = None;
        self.activate = false;
        self.open_more_from_end = false;
    }

    pub fn focus_more(&mut self) {
        self.selected = Some(ToolbarItem::More);
    }

    pub fn open_more_from_end(&self) -> bool {
        self.open_more_from_end
    }

    pub fn start_layout(&mut self) {
        self.items.clear();
    }

    pub fn finish_layout(&mut self) {
        if self
            .selected
            .is_some_and(|item| !self.items.contains(&item))
        {
            self.focus();
        }
        self.activate = false;
        self.open_more_from_end = false;
    }

    pub fn navigate(&mut self, action: Action) -> bool {
        match action {
            Action::NavigatePrevious
            | Action::NavigateNext
            | Action::MoveLeft
            | Action::MoveRight
            | Action::FocusToolbar => {
                if let Some(index) = self
                    .items
                    .iter()
                    .position(|item| Some(*item) == self.selected)
                {
                    self.selected = Some(self.items[step(index, self.items.len(), action)]);
                }
            }
            Action::Apply | Action::NavigateActivate => self.activate = true,
            Action::MoveUp | Action::OpenToolbarMenu
                if self.selected == Some(ToolbarItem::More) =>
            {
                self.open_more_from_end = true;
                self.activate = true;
            }
            Action::MoveUp | Action::MoveDown => {}
            Action::Cancel => self.clear(),
            _ => return false,
        }
        true
    }

    pub fn control(&mut self, ui: &Ui, item: ToolbarItem, response: &Response) -> bool {
        if !response.enabled() {
            return false;
        }
        self.items.push(item);
        if self.selected != Some(item) {
            return false;
        }
        if self.activate {
            self.clear();
            ui.ctx().request_repaint();
            return true;
        }
        highlight(ui, response);
        false
    }
}

pub fn step(index: usize, len: usize, action: Action) -> usize {
    let offset = if matches!(
        action,
        Action::NavigatePrevious | Action::MoveLeft | Action::MoveUp
    ) {
        len - 1
    } else {
        1
    };
    (index + offset) % len
}

#[derive(Default)]
pub struct MoreMenu {
    items: Vec<Action>,
    selected: Option<Action>,
    start_from_end: bool,
    rect: Option<egui::Rect>,
    pointer_inside: bool,
    scroll_to_selection: bool,
}

pub enum MenuNavigation {
    Moved,
    Back,
    Activate(Action),
}

impl MoreMenu {
    pub fn id() -> egui::Id {
        egui::Id::new("toolbar-more-menu")
    }

    pub fn begin_layout(&mut self, entry: Option<bool>) {
        if let Some(start_from_end) = entry {
            *self = Self {
                start_from_end,
                ..Default::default()
            };
        }
        self.items.clear();
    }

    pub fn item(&mut self, ui: &Ui, action: Action, response: &Response) {
        self.items.push(action);
        if self.selected == Some(action) {
            highlight(ui, response);
            if std::mem::take(&mut self.scroll_to_selection) {
                response.scroll_to_me(None);
            }
        }
    }

    pub fn finish_layout(&mut self, ctx: &egui::Context, rect: egui::Rect) {
        self.rect = Some(rect);
        if let Some(pointer) = ctx.pointer_hover_pos() {
            self.pointer_inside |= rect.contains(pointer);
        }
        if !self
            .selected
            .is_some_and(|action| self.items.contains(&action))
        {
            let next = if self.start_from_end {
                self.items.last()
            } else {
                self.items.first()
            };
            if self.selected != next.copied() {
                self.selected = next.copied();
                self.scroll_to_selection = true;
                ctx.request_repaint();
            }
        }
    }

    pub fn pointer_left(&self, ctx: &egui::Context) -> bool {
        self.rect.is_some_and(|rect| {
            let mut inside = self.pointer_inside;
            ctx.input(|input| {
                for event in &input.events {
                    match event {
                        egui::Event::PointerMoved(pos) if rect.contains(*pos) => inside = true,
                        egui::Event::PointerMoved(_) | egui::Event::PointerGone if inside => {
                            return true;
                        }
                        _ => {}
                    }
                }
                false
            })
        })
    }

    pub fn navigate(&mut self, action: Action) -> Option<MenuNavigation> {
        let index = self
            .items
            .iter()
            .position(|item| Some(*item) == self.selected);
        match action {
            Action::MoveUp | Action::NavigatePrevious => {
                if let Some(index) = index {
                    self.selected = Some(self.items[index.saturating_sub(1)]);
                    self.scroll_to_selection = true;
                }
                Some(MenuNavigation::Moved)
            }
            Action::MoveDown | Action::NavigateNext | Action::FocusToolbar => {
                if let Some(index) = index {
                    let Some(next) = self.items.get(index + 1) else {
                        return Some(MenuNavigation::Back);
                    };
                    self.selected = Some(*next);
                    self.scroll_to_selection = true;
                }
                Some(MenuNavigation::Moved)
            }
            Action::Apply | Action::NavigateActivate => self.selected.map(MenuNavigation::Activate),
            Action::Cancel => Some(MenuNavigation::Back),
            _ => None,
        }
    }
}

fn highlight(ui: &Ui, response: &Response) {
    ui.painter().rect_stroke(
        response.rect.shrink(1.0),
        2.0,
        Stroke::new(1.5_f32, ui.visuals().selection.bg_fill),
        StrokeKind::Inside,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_departure_requires_an_actual_visit_to_the_menu() {
        let ctx = egui::Context::default();
        let mut menu = MoreMenu::default();
        let bounds = egui::Rect::from_min_max(egui::pos2(20.0, 20.0), egui::pos2(100.0, 100.0));
        let mut frame = |events, expected| {
            let _ = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    assert_eq!(menu.pointer_left(ui.ctx()), expected);
                    menu.finish_layout(ui.ctx(), bounds);
                },
            );
        };
        frame(vec![], false);
        frame(
            vec![egui::Event::PointerMoved(egui::pos2(10.0, 10.0))],
            false,
        );
        frame(
            vec![egui::Event::PointerMoved(egui::pos2(40.0, 40.0))],
            false,
        );
        frame(
            vec![egui::Event::PointerMoved(egui::pos2(110.0, 40.0))],
            true,
        );
    }
}
