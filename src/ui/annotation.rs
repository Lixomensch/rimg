use super::navigation::{ToolbarFocus, ToolbarItem};
use crate::{
    annotation::{Annotation, Ink, text_path},
    commands::Action,
    document::Geometry,
    graphics::Preview,
    settings::Shortcuts,
};
use egui::{Color32, Painter, Pos2, Rect, TextureHandle, pos2, vec2};
use std::collections::{HashMap, HashSet};
use tiny_skia::{FillRule, Mask, Paint, Path, Pixmap, Transform};

pub struct Texture {
    handle: TextureHandle,
    rect: Rect,
}

impl Texture {
    fn new(ctx: &egui::Context, path: &Path, color: Color32) -> Option<Self> {
        let bounds = path.bounds();
        let rect = Rect::from_min_max(
            pos2(bounds.left().floor() - 1.0, bounds.top().floor() - 1.0),
            pos2(bounds.right().ceil() + 1.0, bounds.bottom().ceil() + 1.0),
        );
        let scale = (1024.0 / rect.width().max(rect.height())).min(1.0);
        let width = (rect.width() * scale).ceil() as u32;
        let height = (rect.height() * scale).ceil() as u32;
        let mut mask = Mask::new(width, height)?;
        let sx = width as f32 / rect.width();
        let sy = height as f32 / rect.height();
        mask.fill_path(
            path,
            FillRule::Winding,
            true,
            Transform::from_row(sx, 0.0, 0.0, sy, -rect.min.x * sx, -rect.min.y * sy),
        );
        let image = egui::ColorImage::new(
            [width as usize, height as usize],
            mask.data()
                .iter()
                .map(|&a| Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a))
                .collect(),
        );
        Some(Self {
            handle: ctx.load_texture("annotation", image, egui::TextureOptions::LINEAR),
            rect,
        })
    }

    // Batch old marks into one document-space texture. The paths remain in
    // history at full resolution for undo, clipboard and export.
    fn layer<'a>(
        ctx: &egui::Context,
        geometry: Geometry,
        marks: impl Iterator<Item = &'a Annotation>,
    ) -> Option<Self> {
        let w = geometry.size.width as f32;
        let h = geometry.size.height as f32;
        let scale = (2048.0 / w.max(h)).min(1.0);
        let width = (w * scale).ceil() as u32;
        let height = (h * scale).ceil() as u32;
        let mut pixmap = Pixmap::new(width, height)?;
        let mut paint = Paint::default();
        for mark in marks {
            let (path, color) = mark.outline();
            paint.set_color_rgba8(color.r(), color.g(), color.b(), 255);
            let transform = mark
                .transform(geometry)
                .post_scale(width as f32 / w, height as f32 / h);
            pixmap.fill_path(path, &paint, FillRule::Winding, transform, None);
        }
        let image = egui::ColorImage::from_rgba_premultiplied(
            [width as usize, height as usize],
            pixmap.data(),
        );
        Some(Self {
            handle: ctx.load_texture("annotation layer", image, egui::TextureOptions::LINEAR),
            rect: Rect::from_min_size(Pos2::ZERO, vec2(w, h)),
        })
    }

    pub fn text(ctx: &egui::Context, text: &str, ink: Ink) -> Option<Self> {
        Self::new(ctx, &text_path(text, ink.size)?, ink.color)
    }

    pub fn rect(&self) -> Rect {
        self.rect
    }

    fn mesh(&self, map: impl Fn(Pos2) -> Pos2) -> egui::Shape {
        let mut mesh = egui::Mesh::with_texture(self.handle.id());
        for (pos, uv) in [
            (self.rect.left_top(), pos2(0.0, 0.0)),
            (self.rect.right_top(), pos2(1.0, 0.0)),
            (self.rect.right_bottom(), pos2(1.0, 1.0)),
            (self.rect.left_bottom(), pos2(0.0, 1.0)),
        ] {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: map(pos),
                uv,
                color: Color32::WHITE,
            });
        }
        mesh.indices.extend([0, 1, 2, 0, 2, 3]);
        egui::Shape::mesh(mesh)
    }

    pub fn draft(&self, photo: &Preview, at: Pos2) -> egui::Shape {
        self.mesh(|p| screen_point(photo, p + at.to_vec2()))
    }
}

pub fn screen_point(photo: &Preview, point: Pos2) -> Pos2 {
    photo.rect.min
        + vec2(
            point.x / photo.geometry.size.width as f32 * photo.rect.width(),
            point.y / photo.geometry.size.height as f32 * photo.rect.height(),
        )
}

pub fn image_point(photo: &Preview, point: Pos2) -> Pos2 {
    let delta = point - photo.rect.min;
    pos2(
        delta.x / photo.rect.width() * photo.geometry.size.width as f32,
        delta.y / photo.rect.height() * photo.geometry.size.height as f32,
    )
}

#[derive(Default)]
pub struct PreviewCache {
    textures: HashMap<u64, Texture>,
    layer: Option<(u64, Geometry, Texture)>,
    bytes: usize,
    revision: Option<u64>,
}

impl PreviewCache {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn paint<'a>(
        &mut self,
        painter: &Painter,
        slot: egui::layers::ShapeIdx,
        photo: &Preview,
        revision: u64,
        entries: impl Iterator<Item = (u64, &'a Annotation)> + Clone,
    ) {
        const LIMIT: usize = 16 * 1024 * 1024;
        if self.revision != Some(revision) {
            let ids: HashSet<_> = entries.clone().map(|(id, _)| id).collect();
            if self
                .layer
                .as_ref()
                .is_some_and(|(last, geo, _)| !ids.contains(last) || *geo != photo.geometry)
            {
                self.layer = None;
            }
            self.textures.retain(|id, _| ids.contains(id));
            self.bytes = self.textures.values().map(|t| t.handle.byte_size()).sum();
            self.revision = Some(revision);
        }
        let mut shapes = Vec::new();
        let mut through = None;
        if let Some((last, _, layer)) = &self.layer {
            through = Some(*last);
            shapes.push(layer.mesh(|p| screen_point(photo, p)));
        }
        for (id, annotation) in entries.clone() {
            if through.is_some_and(|last| id <= last) {
                continue;
            }
            let (path, color) = annotation.outline();
            let bounds = path.bounds();
            let project =
                |p: Pos2| screen_point(photo, annotation.project(photo.geometry, p.x, p.y));
            let min = project(pos2(
                bounds.left().floor() - 1.0,
                bounds.top().floor() - 1.0,
            ));
            let max = project(pos2(
                bounds.right().ceil() + 1.0,
                bounds.bottom().ceil() + 1.0,
            ));
            if !painter.clip_rect().intersects(Rect::from_two_pos(min, max)) {
                if let Some(texture) = self.textures.remove(&id) {
                    self.bytes -= texture.handle.byte_size();
                }
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(entry) = self.textures.entry(id)
                && let Some(texture) = Texture::new(painter.ctx(), path, color)
            {
                self.bytes += texture.handle.byte_size();
                entry.insert(texture);
                if self.bytes > LIMIT
                    && let Some(layer) = Texture::layer(
                        painter.ctx(),
                        photo.geometry,
                        entries.clone().map(|(_, mark)| mark),
                    )
                {
                    let last = entries.clone().last().unwrap().0;
                    self.textures.clear();
                    self.bytes = 0;
                    shapes.clear();
                    shapes.push(layer.mesh(|p| screen_point(photo, p)));
                    self.layer = Some((last, photo.geometry, layer));
                    break;
                }
            }
            if let Some(texture) = self.textures.get(&id) {
                shapes.push(texture.mesh(project));
            }
        }
        // Clipping to the photo also hides annotations outside a committed crop.
        painter.set(slot, egui::Shape::Vec(shapes));
    }
}

pub enum Tool {
    Pen { ink: Ink, points: Vec<Pos2> },
    Text(TextDraft),
}

pub struct TextDraft {
    pub ink: Ink,
    pub value: String,
    position: Option<Pos2>,
    grab_offset: Option<egui::Vec2>,
    focus: bool,
    insert_newline: bool,
    texture: Option<Texture>,
    texture_key: Option<(String, f32, Color32)>,
}

impl Tool {
    pub fn pen(size: crate::document::Size) -> Self {
        Self::Pen {
            ink: Ink {
                color: Color32::from_rgb(255, 88, 106),
                size: ((size.width.min(size.height) as f32) / 240.0).clamp(3.0, 18.0),
            },
            points: Vec::new(),
        }
    }

    pub fn text(size: crate::document::Size) -> Self {
        Self::Text(TextDraft {
            ink: Ink {
                color: Color32::WHITE,
                size: (size.width.min(size.height) as f32 / 24.0).clamp(18.0, 120.0),
            },
            value: String::new(),
            position: None,
            grab_offset: None,
            focus: false,
            insert_newline: false,
            texture: None,
            texture_key: None,
        })
    }

    pub fn has_draft(&self) -> bool {
        match self {
            Self::Pen { points, .. } => !points.is_empty(),
            Self::Text(text) => !text.value.trim().is_empty(),
        }
    }

    pub fn canvas(
        &mut self,
        ui: &egui::Ui,
        photo: &Preview,
        response: &egui::Response,
        interactive: bool,
    ) -> Option<Annotation> {
        match self {
            Self::Pen { ink, points } => {
                if interactive {
                    let pointer = response.interact_pointer_pos();
                    let (pressed, released, down) = ui.input(|input| {
                        (
                            input.pointer.primary_pressed(),
                            input.pointer.primary_released(),
                            input.pointer.primary_down(),
                        )
                    });
                    if pressed
                        && response.is_pointer_button_down_on()
                        && let Some(p) = ui.input(|input| input.pointer.press_origin())
                        && photo.rect.contains(p)
                    {
                        points.clear();
                        points.push(image_point(photo, p));
                    }
                    if points.is_empty()
                        && response.clicked_by(egui::PointerButton::Primary)
                        && let Some(p) = pointer
                        && photo.rect.contains(p)
                    {
                        return Annotation::pen(photo.geometry, &[image_point(photo, p)], *ink);
                    }
                    if !points.is_empty()
                        && let Some(p) = pointer
                    {
                        let size = photo.geometry.size;
                        let p = image_point(photo, p)
                            .clamp(Pos2::ZERO, pos2(size.width as f32, size.height as f32));
                        if points.last().is_some_and(|last| last.distance(p) >= 0.25) {
                            points.push(p);
                        }
                    }
                    if released || (!down && !points.is_empty()) {
                        let mark = Annotation::pen(photo.geometry, points, *ink);
                        points.clear();
                        return mark;
                    }
                    if response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                    }
                }
                let painter = ui
                    .painter()
                    .with_clip_rect(photo.rect.intersect(photo.clip));
                if let Some(&first) = points.first() {
                    let width = ink.size * photo.rect.width() / photo.geometry.size.width as f32;
                    if points.len() > 1 {
                        painter.add(egui::Shape::line(
                            points.iter().map(|&p| screen_point(photo, p)).collect(),
                            egui::Stroke::new(width, ink.color),
                        ));
                    }
                    painter.circle_filled(screen_point(photo, first), width / 2.0, ink.color);
                    if let Some(&last) = points.last() {
                        painter.circle_filled(screen_point(photo, last), width / 2.0, ink.color);
                    }
                }
                None
            }
            Self::Text(text) => {
                text.canvas(ui, photo, response, interactive);
                None
            }
        }
    }

    pub fn ink_controls(&mut self, ui: &mut egui::Ui, focus: &mut ToolbarFocus) {
        let ink = match self {
            Self::Pen { ink, .. } => ink,
            Self::Text(text) => &mut text.ink,
        };
        let color = ui
            .add(
                egui::Button::new("")
                    .fill(ink.color)
                    .min_size(vec2(24.0, 20.0)),
            )
            .on_hover_text("Annotation color");
        let picker =
            egui::Popup::menu(&color).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        let from_keyboard = focus.control(ui, ToolbarItem::Color, &color);
        let picker = if from_keyboard {
            picker.open_memory(Some(egui::SetOpenCommand::Bool(true)))
        } else {
            picker
        };
        picker.show(|ui| {
            if from_keyboard {
                ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::Next));
            }
            ui.spacing_mut().slider_width = 275.0;
            egui::color_picker::color_picker_color32(
                ui,
                &mut ink.color,
                egui::color_picker::Alpha::Opaque,
            );
        });
        let size = ui
            .add(
                egui::DragValue::new(&mut ink.size)
                    .range(1.0..=512.0)
                    .speed(1.0)
                    .suffix(" px"),
            )
            .on_hover_text("Size in image pixels");
        if focus.control(ui, ToolbarItem::InkSize, &size) {
            size.request_focus();
        }
    }
}

impl TextDraft {
    pub fn text_id() -> egui::Id {
        egui::Id::new("annotation-text")
    }

    pub fn newline(&mut self) {
        if self.position.is_some() {
            self.focus = true;
            self.insert_newline = true;
        }
    }

    pub fn input(
        &mut self,
        ui: &mut egui::Ui,
        shortcuts: &Shortcuts,
        super_pressed: bool,
    ) -> Option<egui::Response> {
        if self.position.is_none() {
            ui.weak("Click image to place text");
            return None;
        }
        let id = Self::text_id();
        if std::mem::take(&mut self.focus) {
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        if ui.memory(|memory| memory.has_focus(id)) {
            ui.input_mut(|input| {
                for event in &mut input.events {
                    if let egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        repeat,
                        ..
                    } = *event
                    {
                        let modifiers = egui::Modifiers {
                            mac_cmd: super_pressed,
                            ..modifiers
                        };
                        if shortcuts
                            .command(key, modifiers, repeat)
                            .and_then(|command| command.button_action())
                            == Some(Action::TextNewline)
                        {
                            // Use the text widget's normal insertion path to preserve the caret and selection.
                            *event = egui::Event::Paste("\n".into());
                        }
                    }
                }
                if std::mem::take(&mut self.insert_newline) {
                    input.events.push(egui::Event::Paste("\n".into()));
                }
            });
        }
        Some(
            ui.add(
                egui::TextEdit::multiline(&mut self.value)
                    .id(id)
                    .desired_rows(1)
                    .desired_width((ui.available_width() - 126.0).clamp(90.0, 360.0))
                    .hint_text("Text")
                    .return_key(None)
                    .char_limit(512),
            ),
        )
    }

    pub fn annotation(&self, geometry: Geometry) -> Option<Annotation> {
        Annotation::text(geometry, self.position?, &self.value, self.ink)
    }

    fn canvas(
        &mut self,
        ui: &egui::Ui,
        photo: &Preview,
        response: &egui::Response,
        interactive: bool,
    ) {
        const PRIMARY: egui::PointerButton = egui::PointerButton::Primary;
        if !self
            .texture_key
            .as_ref()
            .is_some_and(|(text, size, color)| {
                text == &self.value && *size == self.ink.size && *color == self.ink.color
            })
        {
            self.texture = Texture::text(ui.ctx(), &self.value, self.ink);
            self.texture_key = Some((self.value.clone(), self.ink.size, self.ink.color));
        }
        let local = self.texture.as_ref().map_or_else(
            || Rect::from_min_size(Pos2::ZERO, vec2(self.ink.size * 3.0, self.ink.size * 1.4)),
            Texture::rect,
        );
        let hit_rect = |position: Pos2| {
            Rect::from_min_max(
                screen_point(photo, local.min + position.to_vec2()),
                screen_point(photo, local.max + position.to_vec2()),
            )
            .expand(5.0)
        };
        if interactive {
            let pointer = response.interact_pointer_pos();
            let bounds = pos2(
                photo.geometry.size.width as f32,
                photo.geometry.size.height as f32,
            );
            if response.clicked_by(PRIMARY)
                && let Some(p) = pointer
                && photo.rect.contains(p)
            {
                if !self.position.is_some_and(|at| hit_rect(at).contains(p)) {
                    self.position = Some(image_point(photo, p).clamp(Pos2::ZERO, bounds));
                }
                self.focus = true;
            }
            if response.drag_started_by(PRIMARY)
                && let Some(origin) = ui.input(|input| input.pointer.press_origin())
                && let Some(at) = self.position
                && hit_rect(at).contains(origin)
            {
                self.grab_offset = Some(at - image_point(photo, origin));
            }
            if (response.dragged_by(PRIMARY) || response.drag_stopped_by(PRIMARY))
                && let Some(offset) = self.grab_offset
                && let Some(pointer) = pointer
            {
                self.position =
                    Some((image_point(photo, pointer) + offset).clamp(Pos2::ZERO, bounds));
            }
            if response.drag_stopped() {
                self.grab_offset = None;
            }
            if response.hovered() {
                ui.ctx().set_cursor_icon(if self.grab_offset.is_some() {
                    egui::CursorIcon::Grabbing
                } else if ui
                    .ctx()
                    .pointer_hover_pos()
                    .is_some_and(|p| self.position.is_some_and(|at| hit_rect(at).contains(p)))
                {
                    egui::CursorIcon::Move
                } else {
                    egui::CursorIcon::Text
                });
            }
        }
        if let Some(at) = self.position {
            let painter = ui
                .painter()
                .with_clip_rect(photo.rect.intersect(photo.clip));
            if let Some(texture) = &self.texture {
                painter.add(texture.draft(photo, at));
            }
            painter.rect_stroke(
                hit_rect(at),
                2.0,
                (1.0, ui.visuals().selection.bg_fill),
                egui::StrokeKind::Inside,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        document::{Pixels, Size},
        ui::canvas::Camera,
    };

    #[test]
    fn preview_cache_culls_marks_and_discards_textures_from_a_previous_branch() {
        let ctx = egui::Context::default();
        let size = Size::checked(100, 100).unwrap();
        let geo = Geometry::new(size);
        let ink = Ink {
            color: Color32::RED,
            size: 4.0,
        };
        let mark = |x, y| Annotation::pen(geo, &[pos2(x, y)], ink).unwrap();
        let mut doc =
            crate::document::Document::new(Pixels::new(size, vec![0; size.bytes()]).unwrap());
        doc.annotate(mark(20.0, 20.0));
        let first = doc.revision();
        doc.annotate(mark(80.0, 80.0));
        let second = doc.revision();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0));
        let mut cache = PreviewCache::default();
        let paint = |cache: &mut PreviewCache, doc: &crate::document::Document, clip| {
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                let preview = Preview {
                    rect,
                    clip,
                    geometry: geo,
                    adjustments: Default::default(),
                };
                let painter = ui.painter().with_clip_rect(clip);
                let slot = painter.add(egui::Shape::Noop);
                cache.paint(&painter, slot, &preview, doc.revision(), doc.annotations());
            });
        };

        paint(
            &mut cache,
            &doc,
            Rect::from_min_max(Pos2::ZERO, pos2(50.0, 50.0)),
        );
        let first_texture = cache.textures[&first].handle.id();
        assert!(!cache.textures.contains_key(&second));
        paint(&mut cache, &doc, rect);
        assert!(cache.textures.contains_key(&second));
        assert!(doc.undo());
        paint(&mut cache, &doc, rect);
        assert!(!cache.textures.contains_key(&second));
        assert!(doc.redo());
        paint(&mut cache, &doc, rect);
        assert!(cache.textures.contains_key(&second));
        assert!(doc.undo());
        doc.annotate(mark(30.0, 30.0));
        paint(&mut cache, &doc, rect);
        assert_eq!(cache.textures.len(), 2);
        assert!(!cache.textures.contains_key(&second));
        assert!(cache.textures.contains_key(&doc.revision()));
        assert_eq!(cache.textures[&first].handle.id(), first_texture);
    }

    #[test]
    fn large_strokes_share_a_layer_and_undo_invalidates_it() {
        let ctx = egui::Context::default();
        let size = Size::checked(1024, 1024).unwrap();
        let geometry = Geometry::new(size);
        let mut doc =
            crate::document::Document::new(Pixels::new(size, vec![0; size.bytes()]).unwrap());
        for _ in 0..5 {
            doc.annotate(
                Annotation::pen(
                    geometry,
                    &[pos2(0., 0.), pos2(1024., 1024.)],
                    Ink {
                        color: Color32::RED,
                        size: 6.,
                    },
                )
                .unwrap(),
            );
        }
        let mut cache = PreviewCache::default();
        let paint = |cache: &mut PreviewCache, doc: &crate::document::Document| {
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                let rect = Rect::from_min_size(Pos2::ZERO, vec2(512., 512.));
                let preview = Preview {
                    rect,
                    clip: rect,
                    geometry,
                    adjustments: Default::default(),
                };
                let painter = ui.painter();
                cache.paint(
                    painter,
                    painter.add(egui::Shape::Noop),
                    &preview,
                    doc.revision(),
                    doc.annotations(),
                );
            });
        };
        paint(&mut cache, &doc);
        assert!(cache.layer.is_some());
        assert_eq!(cache.bytes, 0);
        doc.undo();
        paint(&mut cache, &doc);
        assert!(cache.layer.is_none());
        assert_eq!(cache.textures.len(), 4);
    }

    #[test]
    fn text_break_uses_the_configured_shortcut_and_keeps_the_caret() {
        let ctx = egui::Context::default();
        let settings = crate::settings::Settings::default();
        let Tool::Text(mut text) = Tool::text(Size::checked(160, 140).unwrap()) else {
            unreachable!();
        };
        text.position = Some(Pos2::ZERO);
        text.focus = true;
        let key = |modifiers| egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let mut frame = |events| {
            let _ = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let _ = text.input(ui, &settings.keys.editor, false);
                },
            );
        };
        frame(vec![]);
        frame(vec![
            egui::Event::Text("Uma".into()),
            key(egui::Modifiers::SHIFT),
            egui::Event::Text("linha".into()),
            key(egui::Modifiers::NONE),
        ]);
        assert_eq!(text.value, "Uma\nlinha");
    }

    #[test]
    fn pen_commits_one_stroke_and_text_draft_can_be_moved() {
        let ctx = egui::Context::default();
        let size = Size::checked(160, 140).unwrap();
        let geometry = Geometry::new(size);
        let mut camera = Camera::default();
        let mut pen = Tool::pen(size);
        let mut text = Tool::text(size);
        let mut photo = Rect::NOTHING;
        let mut marks = Vec::new();
        let mut frame = |tool: &mut Tool, events| {
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360.0, 280.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let (preview, response) = camera.show(ui, geometry, None, true, false);
                    photo = preview.rect;
                    if let Some(mark) = tool.canvas(ui, &preview, &response, true) {
                        marks.push(mark);
                    }
                },
            );
            photo
        };
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        let image = frame(&mut pen, vec![]);
        let point = |x, y| image.min + vec2(x, y);
        let (start, end) = (point(20.0, 20.0), point(48.0, 20.0));
        frame(
            &mut pen,
            vec![egui::Event::PointerMoved(start), press(start, true)],
        );
        frame(&mut pen, vec![egui::Event::PointerMoved(end)]);
        frame(&mut pen, vec![press(end, false)]);
        assert!(!pen.has_draft());

        let at = point(24.0, 50.0);
        frame(
            &mut text,
            vec![egui::Event::PointerMoved(at), press(at, true)],
        );
        frame(&mut text, vec![press(at, false)]);
        let Tool::Text(draft) = &mut text else {
            unreachable!()
        };
        assert_eq!(draft.position, Some(pos2(24.0, 50.0)));
        draft.value = "Café".into();
        let from = point(27.0, 55.0);
        let to = point(42.0, 65.0);
        frame(
            &mut text,
            vec![egui::Event::PointerMoved(from), press(from, true)],
        );
        frame(&mut text, vec![egui::Event::PointerMoved(to)]);
        frame(&mut text, vec![press(to, false)]);
        let Tool::Text(draft) = text else {
            unreachable!()
        };
        assert_eq!(draft.position, Some(pos2(39.0, 60.0)));
        assert!(draft.annotation(geometry).is_some());
        assert_eq!(marks.len(), 1);
        let mut output = Pixels::new(size, vec![0; size.bytes()]).unwrap();
        marks[0]
            .prepare(geometry)
            .unwrap()
            .composite(&mut output, 0, geometry.size.height);
        assert_eq!(output.rgba[(20 * 160 + 34) * 4 + 3], 255);
    }
}
