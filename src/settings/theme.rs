use super::Settings;
use egui::{Color32, Context, FontId, Stroke, TextStyle, Theme, Visuals, vec2};
use serde::Deserialize;

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Colors {
    background: Option<String>,
    surface: Option<String>,
    foreground: Option<String>,
    accent: Option<String>,
    error: Option<String>,
    canvas: Option<String>,
}

impl Colors {
    fn palette(&self) -> Result<[Color32; 6], String> {
        let fields = [
            ("background", &self.background),
            ("surface", &self.surface),
            ("foreground", &self.foreground),
            ("accent", &self.accent),
            ("error", &self.error),
            ("canvas", &self.canvas),
        ];
        let mut palette = [Color32::BLACK; 6];
        for ((role, value), color) in fields.into_iter().zip(&mut palette) {
            let hex = value
                .as_deref()
                .and_then(|value| value.strip_prefix('#'))
                .filter(|hex| hex.len() == 6)
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .ok_or_else(|| format!("color.toml: {role} must be a color in #RRGGBB format"))?;
            *color = Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
        }
        Ok(palette)
    }
}

pub(super) fn parse_palette(colors: &str) -> Result<[Color32; 6], String> {
    let colors: Colors = toml::from_str(colors).map_err(|error| format!("color.toml: {error}"))?;
    colors.palette()
}

impl Settings {
    pub fn apply_theme(&self, ctx: &Context) {
        let [background, surface, foreground, accent, error, _] = self.palette;
        let theme = if luminance(background) < 0.31 {
            Theme::Dark
        } else {
            Theme::Light
        };
        let mut visuals = match theme {
            Theme::Dark => Visuals::dark(),
            Theme::Light => Visuals::light(),
        };
        visuals.panel_fill = background;
        visuals.window_fill = surface;
        visuals.extreme_bg_color = background;
        visuals.override_text_color = Some(foreground);
        visuals.weak_text_color = Some(mix(foreground, surface, 0.34));
        visuals.window_stroke = Stroke::new(1.0_f32, mix(surface, foreground, 0.16));
        visuals.window_corner_radius = 4.into();
        visuals.menu_corner_radius = 4.into();
        visuals.selection.bg_fill = accent;
        visuals.selection.stroke = Stroke::new(1.0_f32, ink_on(accent));
        visuals.error_fg_color = error;
        for (widget, intensity) in [
            (&mut visuals.widgets.inactive, 0.08),
            (&mut visuals.widgets.hovered, 0.16),
            (&mut visuals.widgets.active, 0.23),
            (&mut visuals.widgets.open, 0.16),
        ] {
            let fill = mix(surface, foreground, intensity);
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::NONE;
            widget.fg_stroke.color = foreground;
            widget.corner_radius = 2.into();
            widget.expansion = 0.0;
        }
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, mix(surface, accent, 0.55));
        visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, accent);
        ctx.set_theme(theme);
        ctx.style_mut_of(theme, |style| {
            style.visuals = visuals;
            for (text, font) in &mut style.text_styles {
                *font = FontId::monospace(match text {
                    TextStyle::Heading => 17.0,
                    TextStyle::Small => 11.0,
                    _ => 13.0,
                });
            }
            style.spacing.item_spacing = vec2(6.0, 5.0);
            style.spacing.button_padding = vec2(9.0, 4.0);
            style.spacing.interact_size.y = 25.0;
        });
    }
}

fn luminance(color: Color32) -> f32 {
    let linear = |channel: u8| {
        let value = f32::from(channel) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
}

pub fn ink_on(fill: Color32) -> Color32 {
    if luminance(fill) > 0.179 {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

fn mix(a: Color32, b: Color32, amount: f32) -> Color32 {
    let channel =
        |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * amount).round() as u8;
    Color32::from_rgb(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
    )
}
