//! A large, high-contrast pointer painted over the app, with click ripples.
//!
//! Real cursors are tiny in a scaled-down README video, so this one is drawn
//! at about twice the usual size, with a soft halo that follows it and a
//! ripple on every click.

use egui::epaint::{Mesh, PathShape, PathStroke};
use egui::{Color32, Context, Id, LayerId, Order, Pos2, Shape, Stroke, Vec2, pos2, vec2};

/// How long a click ripple lasts, in seconds.
const RIPPLE: f64 = 0.55;

/// The arrow outline, tip at the origin, in "cursor units" (about one point).
const ARROW: [(f32, f32); 7] = [
    (0.0, 0.0),
    (0.0, 17.0),
    (4.3, 13.0),
    (7.2, 19.6),
    (10.0, 18.4),
    (7.1, 11.9),
    (12.6, 11.9),
];

/// Where the pointer is and what it is doing.
#[derive(Debug, Clone)]
pub struct Cursor {
    /// Tip position; `None` hides the pointer.
    pub pos: Option<Pos2>,
    /// The primary button is held down.
    pub pressed: bool,
    /// Click positions and the time each happened.
    pub ripples: Vec<(Pos2, f64)>,
    /// Size multiplier for the arrow.
    pub scale: f32,
    /// Halo and ripple color.
    pub accent: Color32,
}

impl Default for Cursor {
    fn default() -> Self {
        Self {
            pos: None,
            pressed: false,
            ripples: Vec::new(),
            scale: 1.7,
            accent: Color32::from_rgb(255, 196, 0),
        }
    }
}

impl Cursor {
    /// Paints the pointer on top of everything else in `ctx`.
    pub fn paint(&mut self, ctx: &Context) {
        let now = ctx.input(|i| i.time);
        self.ripples.retain(|(_, at)| now - at < RIPPLE);
        let painter = ctx.layer_painter(LayerId::new(Order::Debug, Id::unique("demo-cursor")));

        for (pos, at) in &self.ripples {
            let t = ((now - at) / RIPPLE) as f32;
            let ease = 1.0 - (1.0 - t).powi(3);
            let alpha = (1.0 - t).powf(1.5);
            painter.circle_stroke(
                *pos,
                10.0 + 34.0 * ease,
                Stroke::new(4.0 * (1.0 - t) + 1.0, with_alpha(self.accent, alpha)),
            );
            painter.circle_filled(
                *pos,
                8.0 + 22.0 * ease,
                with_alpha(self.accent, 0.25 * alpha),
            );
        }

        let Some(tip) = self.pos else {
            return;
        };
        let halo = if self.pressed { 15.0 } else { 22.0 };
        let strength = if self.pressed { 0.45 } else { 0.28 };
        painter.circle_filled(tip, halo, with_alpha(self.accent, strength));

        let s = self.scale;
        let points = |offset: Vec2| -> Vec<Pos2> {
            ARROW
                .iter()
                .map(|&(x, y)| tip + vec2(x, y) * s + offset)
                .collect()
        };
        // A soft drop shadow: a few offset copies, fainter the further out.
        for (i, offset) in [vec2(1.5, 2.5), vec2(2.5, 4.0), vec2(3.5, 5.5)]
            .into_iter()
            .enumerate()
        {
            let alpha = 0.22 - i as f32 * 0.06;
            painter.add(fan(
                &points(offset),
                Color32::from_black_alpha((alpha * 255.0) as u8),
            ));
        }
        let outline = points(Vec2::ZERO);
        painter.add(fan(&outline, Color32::WHITE));
        painter.add(PathShape::closed_line(
            outline,
            PathStroke::new(1.6 * s.max(1.0) * 0.8, Color32::from_rgb(12, 12, 16)),
        ));
    }
}

/// Fills a polygon that is star-shaped around its first point (true for the arrow).
fn fan(points: &[Pos2], color: Color32) -> Shape {
    let mut mesh = Mesh::default();
    for p in points {
        mesh.colored_vertex(*p, color);
    }
    for i in 1..points.len() as u32 - 1 {
        mesh.add_triangle(0, i, i + 1);
    }
    Shape::mesh(mesh)
}

fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    let [r, g, b, _] = color.to_array();
    Color32::from_rgba_unmultiplied(r, g, b, (alpha.clamp(0.0, 1.0) * 255.0) as u8)
}

/// Eases a 0–1 progress value in and out.
pub fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// A point on a gentle arc from `from` to `to`, like a hand moving a mouse.
pub fn arc(from: Pos2, to: Pos2, t: f32) -> Pos2 {
    let e = ease_in_out(t);
    let delta = to - from;
    let normal = vec2(-delta.y, delta.x) * 0.08;
    let bend = (std::f32::consts::PI * e).sin();
    pos2(from.x + delta.x * e, from.y + delta.y * e) + normal * bend
}
