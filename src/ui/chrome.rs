use egui::{Align2, Color32, FontId, Frame, Margin, Sense, Shape, Stroke, Ui, Visuals, pos2, vec2};

use crate::settings;

pub fn outlined_panel(visuals: &Visuals) -> Frame {
    Frame::new()
        .fill(visuals.extreme_bg_color)
        .stroke(Stroke::new(1.0_f32, visuals.selection.bg_fill))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(12, 8))
}

pub fn status_segment(ui: &mut Ui, text: &str, fill: Color32, right_edge: bool) {
    let galley =
        ui.painter()
            .layout_no_wrap(text.into(), FontId::monospace(12.0), settings::ink_on(fill));
    let (rect, _) = ui.allocate_exact_size(vec2(galley.size().x + 26.0, 26.0), Sense::hover());
    let tip = 8.0;
    let (points, label) = if right_edge {
        (
            vec![
                pos2(rect.left() + tip, rect.top()),
                rect.right_top(),
                rect.right_bottom(),
                pos2(rect.left() + tip, rect.bottom()),
                rect.left_center(),
            ],
            rect.translate(vec2(tip / 2.0, 0.0)),
        )
    } else {
        (
            vec![
                rect.left_top(),
                pos2(rect.right() - tip, rect.top()),
                rect.right_center(),
                pos2(rect.right() - tip, rect.bottom()),
                rect.left_bottom(),
            ],
            rect.translate(vec2(-tip / 2.0, 0.0)),
        )
    };
    ui.painter()
        .add(Shape::convex_polygon(points, fill, Stroke::NONE));
    let position = Align2::CENTER_CENTER
        .align_size_within_rect(galley.size(), label)
        .min;
    ui.painter()
        .galley(position, galley, settings::ink_on(fill));
}

pub fn status_frame(visuals: &Visuals) -> Frame {
    Frame::new()
        .fill(visuals.window_fill)
        .stroke(visuals.window_stroke)
        .inner_margin(Margin::ZERO)
}
