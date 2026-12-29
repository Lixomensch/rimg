use egui::{
    Color32, CursorIcon, PointerButton, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

use crate::{
    document::{Crop, CropSelection, Size},
    graphics::Preview,
};

const MIN_ZOOM: f32 = 0.0001;
const MAX_ZOOM: f32 = 32.0;

#[derive(Clone, Copy)]
enum CropDrag {
    Bounds {
        anchor: [u32; 2],
        grab_offset: Vec2,
        cursor: CursorIcon,
    },
    Move {
        initial: Crop,
        origin: Pos2,
    },
    Pan,
}

fn crop_corners(crop: Crop) -> [[u32; 2]; 4] {
    let [x, y] = [crop.x, crop.y];
    let [right, bottom] = [x + crop.size.width, y + crop.size.height];
    [[x, y], [right, y], [right, bottom], [x, bottom]]
}

fn to_screen(photo: Rect, zoom: f32, [x, y]: [u32; 2]) -> Pos2 {
    photo.min + vec2(x as f32, y as f32) * zoom
}

fn to_image(photo: Rect, zoom: f32, pointer: Pos2) -> [f32; 2] {
    let point = (pointer - photo.min) / zoom;
    [point.x, point.y]
}

impl CropDrag {
    fn at(selection: CropSelection, photo: Rect, zoom: f32, origin: Pos2) -> Self {
        if selection.awaiting_draw() {
            if photo.contains(origin) {
                let anchor = to_image(photo, zoom, origin).map(|n| n.round().max(0.0) as u32);
                return Self::Bounds {
                    anchor,
                    grab_offset: Vec2::ZERO,
                    cursor: CursorIcon::Crosshair,
                };
            }
            return Self::Pan;
        }

        let corners = crop_corners(selection.rect);
        let min = to_screen(photo, zoom, corners[0]);
        let max = to_screen(photo, zoom, corners[2]);
        let selected = Rect::from_min_max(min, max);
        let handle_radius = (selected.width().min(selected.height()) / 3.0).min(13.0);
        if let Some((index, corner)) = corners.iter().enumerate().find_map(|(index, &point)| {
            let corner = to_screen(photo, zoom, point);
            (corner.distance(origin) <= handle_radius).then_some((index, corner))
        }) {
            return Self::Bounds {
                anchor: corners[(index + 2) % 4],
                grab_offset: corner - origin,
                cursor: if index % 2 == 0 {
                    CursorIcon::ResizeNwSe
                } else {
                    CursorIcon::ResizeNeSw
                },
            };
        }
        if selected.contains(origin) {
            Self::Move {
                initial: selection.rect,
                origin,
            }
        } else {
            Self::Pan
        }
    }

    fn cursor(self, dragging: bool) -> CursorIcon {
        match self {
            Self::Bounds { cursor, .. } => cursor,
            Self::Move { .. } if !dragging => CursorIcon::Move,
            Self::Pan if !dragging => CursorIcon::Grab,
            Self::Move { .. } | Self::Pan => CursorIcon::Grabbing,
        }
    }

    fn update(
        self,
        selection: &mut CropSelection,
        bounds: Size,
        photo: Rect,
        zoom: f32,
        pointer: Pos2,
    ) {
        match self {
            Self::Bounds {
                anchor,
                grab_offset,
                ..
            } => selection.drag(anchor, to_image(photo, zoom, pointer + grab_offset), bounds),
            Self::Move { initial, origin } => {
                let delta = (pointer - origin) / zoom;
                selection.rect =
                    initial.moved(delta.x.round() as i32, delta.y.round() as i32, bounds);
            }
            Self::Pan => {}
        }
    }
}

#[derive(Default)]
pub struct Camera {
    zoom: Option<f32>,
    offset: Vec2,
    crop_drag: Option<CropDrag>,
}

impl Camera {
    pub fn fit(&mut self) {
        *self = Self::default();
    }

    pub fn reset_crop_drag(&mut self) {
        self.crop_drag = None;
    }

    pub fn actual(&mut self, pixels_per_point: f32) {
        self.zoom = Some(1.0 / pixels_per_point);
        self.offset = Vec2::ZERO;
    }

    pub fn magnification(&self, area: Rect, size: Size) -> f32 {
        self.zoom.unwrap_or_else(|| {
            ((area.width() - 32.0) / size.width as f32)
                .min((area.height() - 32.0) / size.height as f32)
                .clamp(MIN_ZOOM, 1.0)
        })
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        geometry: crate::document::Geometry,
        crop: Option<&mut CropSelection>,
        interactive: bool,
        primary_pan: bool,
    ) -> (Preview, egui::Response) {
        let size = geometry.size;
        let (area, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let mut zoom = self.magnification(area, size);
        let dimensions = vec2(size.width as f32, size.height as f32);
        let photo_rect = |offset: Vec2, zoom: f32| {
            Rect::from_center_size(area.center() + offset, dimensions * zoom)
        };
        if interactive && response.hovered() && self.crop_drag.is_none() {
            let scroll = ui.input(|input| input.smooth_scroll_delta.y);
            if let Some(pointer) = ui.ctx().pointer_hover_pos()
                && scroll != 0.0
            {
                let new_zoom = (zoom * (scroll * 0.003).exp()).clamp(MIN_ZOOM, MAX_ZOOM);
                let distance = pointer - (area.center() + self.offset);
                self.offset += distance * (1.0 - new_zoom / zoom);
                self.zoom = Some(new_zoom);
                zoom = new_zoom;
            }
        }
        if !interactive || crop.is_none() {
            self.crop_drag = None;
        }
        if let Some(selection) = crop.as_deref()
            && interactive
            && response.drag_started_by(PointerButton::Primary)
            && let Some(origin) = ui.input(|input| input.pointer.press_origin())
        {
            self.crop_drag = Some(CropDrag::at(
                *selection,
                photo_rect(self.offset, zoom),
                zoom,
                origin,
            ));
        }
        if interactive
            && (response.dragged_by(PointerButton::Middle)
                || (response.dragged_by(PointerButton::Primary)
                    && ((crop.is_none() && primary_pan)
                        || matches!(self.crop_drag, Some(CropDrag::Pan)))))
        {
            let limit = (dimensions * zoom + area.size()) / 2.0 - Vec2::splat(24.0);
            self.offset = (self.offset + response.drag_delta())
                .clamp(-limit.max(Vec2::ZERO), limit.max(Vec2::ZERO));
        }
        let rect = photo_rect(self.offset, zoom);
        if let Some(selection) = crop {
            if interactive
                && (response.dragged_by(PointerButton::Primary)
                    || response.drag_stopped_by(PointerButton::Primary))
                && let Some(drag) = self.crop_drag
                && let Some(pointer) = response.interact_pointer_pos()
            {
                drag.update(selection, size, rect, zoom, pointer);
            }
            if response.drag_stopped() {
                self.crop_drag = None;
            }
            let handles = crop_corners(selection.rect);
            let selected = Rect::from_min_max(
                to_screen(rect, zoom, handles[0]),
                to_screen(rect, zoom, handles[2]),
            );
            let painter = ui.painter().with_clip_rect(area);
            let dim = Color32::from_black_alpha(150);
            for (min, max) in [
                (rect.min, pos2(rect.max.x, selected.min.y)),
                (pos2(rect.min.x, selected.max.y), rect.max),
                (
                    pos2(rect.min.x, selected.min.y),
                    pos2(selected.min.x, selected.max.y),
                ),
                (
                    pos2(selected.max.x, selected.min.y),
                    pos2(rect.max.x, selected.max.y),
                ),
            ] {
                painter.rect_filled(Rect::from_min_max(min, max), 0, dim);
            }
            let accent = ui.visuals().selection.bg_fill;
            if selected.width() >= 48.0 && selected.height() >= 48.0 {
                let grid = Stroke::new(1.0_f32, Color32::from_white_alpha(85));
                for fraction in [1.0 / 3.0, 2.0 / 3.0] {
                    let x = selected.left() + selected.width() * fraction;
                    let y = selected.top() + selected.height() * fraction;
                    painter
                        .line_segment([pos2(x, selected.top()), pos2(x, selected.bottom())], grid);
                    painter
                        .line_segment([pos2(selected.left(), y), pos2(selected.right(), y)], grid);
                }
            }
            painter.rect_stroke(
                selected,
                0,
                Stroke::new(1.0_f32, accent),
                StrokeKind::Inside,
            );
            let handle = selected.width().min(selected.height()).clamp(0.0, 36.0) / 3.0;
            for ([x, y], [dx, dy]) in
                handles
                    .into_iter()
                    .zip([[1.0, 1.0], [-1.0, 1.0], [-1.0, -1.0], [1.0, -1.0]])
            {
                let corner = to_screen(rect, zoom, [x, y]);
                painter.line_segment(
                    [corner, corner + vec2(dx * handle, 0.0)],
                    Stroke::new(3.0_f32, accent),
                );
                painter.line_segment(
                    [corner, corner + vec2(0.0, dy * handle)],
                    Stroke::new(3.0_f32, accent),
                );
            }
            if interactive
                && matches!(
                    self.crop_drag,
                    Some(CropDrag::Bounds { .. } | CropDrag::Move { .. })
                )
            {
                let size = selection.rect.size;
                let galley = painter.layout_no_wrap(
                    format!("{} × {} px", size.width, size.height),
                    egui::FontId::monospace(12.0),
                    ui.visuals().text_color(),
                );
                let badge = galley.size() + vec2(12.0, 8.0);
                let y = if selected.top() - area.top() >= badge.y + 6.0 {
                    selected.top() - badge.y - 6.0
                } else {
                    selected.bottom() + 6.0
                };
                let position = pos2(selected.center().x - badge.x / 2.0, y)
                    .clamp(area.min, (area.max - badge).max(area.min));
                painter.rect_filled(
                    Rect::from_min_size(position, badge),
                    4,
                    ui.visuals().extreme_bg_color,
                );
                painter.galley(position + vec2(6.0, 4.0), galley, ui.visuals().text_color());
            }
            if interactive {
                if let Some(drag) = self.crop_drag {
                    ui.ctx().set_cursor_icon(drag.cursor(true));
                } else if response.hovered()
                    && let Some(pointer) = ui.ctx().pointer_hover_pos()
                {
                    ui.ctx().set_cursor_icon(
                        CropDrag::at(*selection, rect, zoom, pointer).cursor(false),
                    );
                }
            }
        }
        (
            Preview {
                rect,
                clip: area,
                geometry,
                adjustments: Default::default(),
            },
            response,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{AspectRatio, Geometry};

    struct Canvas {
        ctx: egui::Context,
        camera: Camera,
        selection: CropSelection,
        geometry: Geometry,
        dimensions: Option<String>,
    }

    impl Canvas {
        fn frame(&mut self, events: Vec<egui::Event>) -> Rect {
            let mut rect = Rect::NOTHING;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(500.0, 400.0))),
                events,
                ..Default::default()
            };
            let output = self.ctx.run_ui(input, |ui| {
                rect = self
                    .camera
                    .show(ui, self.geometry, Some(&mut self.selection), true, true)
                    .0
                    .rect;
            });
            self.dimensions = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text().ends_with(" px") => {
                    Some(text.galley.text().to_owned())
                }
                _ => None,
            });
            rect
        }

        fn drag(&mut self, from: Pos2, to: Pos2) -> Rect {
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![egui::Event::PointerMoved(from), button(from, true)]);
            self.frame(vec![egui::Event::PointerMoved(to)]);
            self.frame(vec![button(to, false)])
        }
    }

    #[test]
    fn crop_badge_tracks_the_current_dimensions_before_release() {
        let bounds = Size::checked(200, 160).unwrap();
        let mut canvas = Canvas {
            ctx: egui::Context::default(),
            camera: Camera::default(),
            selection: CropSelection::new(bounds, None).unwrap(),
            geometry: Geometry::new(bounds),
            dimensions: None,
        };
        let photo = canvas.frame(Vec::new());
        assert!(canvas.dimensions.is_none());
        let start = photo.min + vec2(20.0, 20.0);
        canvas.frame(vec![
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        canvas.frame(vec![egui::Event::PointerMoved(start + vec2(40.0, 30.0))]);
        assert_eq!(canvas.dimensions.as_deref(), Some("40 × 30 px"));
        canvas.frame(vec![egui::Event::PointerMoved(start + vec2(80.0, 45.0))]);
        assert_eq!(canvas.dimensions.as_deref(), Some("80 × 45 px"));
    }

    #[test]
    fn crop_draws_once_then_moves_resizes_and_pans_until_redraw() {
        let bounds = Size::checked(200, 160).unwrap();
        let mut canvas = Canvas {
            ctx: egui::Context::default(),
            camera: Camera::default(),
            selection: CropSelection::new(bounds, Some(AspectRatio::parse("2:1").unwrap()))
                .unwrap(),
            geometry: Geometry::new(bounds),
            dimensions: None,
        };
        let photo = canvas.frame(Vec::new());
        let at = |x, y| photo.min + vec2(x, y);

        canvas.drag(at(30., 40.), at(110., 80.));
        assert_eq!(
            canvas.selection.rect,
            Crop {
                x: 30,
                y: 40,
                size: Size {
                    width: 80,
                    height: 40
                }
            }
        );
        assert!(!canvas.selection.awaiting_draw());

        canvas.drag(at(65., 55.), at(85., 70.));
        assert_eq!(
            canvas.selection.rect,
            Crop {
                x: 50,
                y: 55,
                size: Size {
                    width: 80,
                    height: 40
                }
            }
        );

        // Pick up the handle from slightly inside the corner.
        canvas.drag(at(126., 92.), at(146., 102.));
        let resized = Crop {
            x: 50,
            y: 55,
            size: Size {
                width: 100,
                height: 50,
            },
        };
        assert_eq!(canvas.selection.rect, resized);

        let panned = canvas.drag(at(10., 10.), at(25., 30.));
        assert_eq!(canvas.selection.rect, resized);
        assert_eq!(panned.min - photo.min, vec2(15.0, 20.0));

        canvas.selection.redraw();
        assert!(canvas.selection.awaiting_draw());
        canvas.drag(panned.min + vec2(20., 25.), panned.min + vec2(80., 55.));
        assert_eq!(
            canvas.selection.rect,
            Crop {
                x: 20,
                y: 25,
                size: Size {
                    width: 60,
                    height: 30
                }
            }
        );
        assert!(!canvas.selection.awaiting_draw());
    }
}
