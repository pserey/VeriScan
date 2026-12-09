//! Small vector icons for item edits, drawn with the painter so they do not
//! depend on font glyphs.

use std::f32::consts::PI;

use eframe::egui::{
    self, Color32, Pos2, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, Widget,
    WidgetInfo, vec2,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Crop,
    RotateLeft,
    RotateRight,
    FlipHorizontal,
}

impl Icon {
    /// The action's name, for tooltips and screen readers.
    pub fn label(self) -> &'static str {
        match self {
            Icon::Crop => "Crop item",
            Icon::RotateLeft => "Rotate left",
            Icon::RotateRight => "Rotate right",
            Icon::FlipHorizontal => "Flip horizontally",
        }
    }

    fn shortcut(self) -> Option<&'static str> {
        match self {
            Icon::RotateLeft => Some("["),
            Icon::RotateRight => Some("]"),
            _ => None,
        }
    }

    /// Paints the icon inside `rect`.
    pub fn paint(self, painter: &egui::Painter, rect: Rect, colour: Color32) {
        let stroke = Stroke::new(1.5, colour);
        let c = rect.center();
        let s = rect.width().min(rect.height()) / 2.0;
        match self {
            Icon::Crop => {
                // Two interlocking corners.
                let (a, b) = (s * 0.55, s * 0.95);
                painter.add(Shape::line(
                    vec![c + vec2(-a, -b), c + vec2(-a, a), c + vec2(b, a)],
                    stroke,
                ));
                painter.add(Shape::line(
                    vec![c + vec2(-b, -a), c + vec2(a, -a), c + vec2(a, b)],
                    stroke,
                ));
            }
            Icon::RotateLeft | Icon::RotateRight => {
                // An open circle with an arrowhead at its upper end; the left
                // turn is the mirror image of the right one.
                let mirror = if self == Icon::RotateLeft { -1.0 } else { 1.0 };
                let r = s * 0.62;
                let at = |deg: f32| {
                    let t = deg * PI / 180.0;
                    c + vec2(mirror * r * t.cos(), r * t.sin())
                };
                let (start, end) = (-20.0_f32, 245.0_f32);
                let points: Vec<Pos2> = (0..=24)
                    .map(|i| at(start + (end - start) * i as f32 / 24.0))
                    .collect();
                painter.add(Shape::line(points, stroke));
                // Clockwise on screen (y down) is increasing angle.
                let t = end * PI / 180.0;
                let tangent = vec2(-mirror * t.sin(), t.cos());
                let normal = vec2(-tangent.y, tangent.x);
                let tip = at(end);
                let head = s * 0.34;
                painter.add(Shape::convex_polygon(
                    vec![
                        tip + tangent * head,
                        tip - tangent * head * 0.5 + normal * head,
                        tip - tangent * head * 0.5 - normal * head,
                    ],
                    colour,
                    Stroke::NONE,
                ));
            }
            Icon::FlipHorizontal => {
                // A dashed mirror line between a shape and its reflection.
                painter.extend(Shape::dashed_line(
                    &[c + vec2(0.0, -s), c + vec2(0.0, s)],
                    Stroke::new(1.5, colour),
                    2.5,
                    2.0,
                ));
                let (gap, w, h) = (s * 0.25, s * 0.75, s * 0.7);
                painter.add(Shape::convex_polygon(
                    vec![
                        c + vec2(-gap - w, -h),
                        c + vec2(-gap, 0.0),
                        c + vec2(-gap - w, h),
                    ],
                    Color32::TRANSPARENT,
                    stroke,
                ));
                painter.add(Shape::convex_polygon(
                    vec![
                        c + vec2(gap + w, -h),
                        c + vec2(gap, 0.0),
                        c + vec2(gap + w, h),
                    ],
                    colour,
                    stroke,
                ));
            }
        }
    }
}

/// A square button that shows an icon, with the action's name as its
/// tooltip and accessible label.
pub struct IconButton {
    icon: Icon,
}

impl IconButton {
    pub fn new(icon: Icon) -> Self {
        Self { icon }
    }
}

impl Widget for IconButton {
    fn ui(self, ui: &mut Ui) -> Response {
        let side = ui.spacing().interact_size.y;
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(side + 4.0), Sense::click());
        let label = self.icon.label();
        response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
        if ui.is_rect_visible(rect) {
            let visuals = ui.style().interact(&response);
            let painter = ui.painter();
            painter.rect(
                rect,
                visuals.corner_radius,
                visuals.weak_bg_fill,
                visuals.bg_stroke,
                StrokeKind::Inside,
            );
            let inner = Rect::from_center_size(rect.center(), Vec2::splat(side * 0.62));
            self.icon.paint(painter, inner, visuals.fg_stroke.color);
        }
        let tip = match self.icon.shortcut() {
            Some(key) => format!("{label} ({key})"),
            None => label.to_owned(),
        };
        response.on_hover_text(tip)
    }
}
