//! Drawing helpers for live views: filled areas and axis mappings.

use crate::egui::{epaint::Mesh, pos2, Color32, Painter, Pos2, Rect, Shape};

/// The frequency at x on a 20 Hz .. 20 kHz log axis across `rect`.
pub fn x_freq(rect: Rect, x: f32) -> f32 {
    20.0 * 1000f32.powf((x - rect.left()) / rect.width())
}

/// y position of `db` with `top_db` at the top and `bottom_db` at the bottom of `rect`.
pub fn db_y(rect: Rect, db: f32, top_db: f32, bottom_db: f32) -> f32 {
    let t = ((top_db - db) / (top_db - bottom_db)).clamp(0.0, 1.0);
    rect.top() + rect.height() * t
}

/// Fills between a curve and a horizontal baseline (any shape, not only convex).
pub fn fill_under(painter: &Painter, points: &[Pos2], base_y: f32, color: Color32) {
    if points.len() < 2 {
        return;
    }
    let mut mesh = Mesh::default();
    for p in points {
        mesh.colored_vertex(*p, color);
        mesh.colored_vertex(pos2(p.x, base_y), color);
    }
    for i in 0..points.len() as u32 - 1 {
        let a = i * 2;
        mesh.add_triangle(a, a + 1, a + 2);
        mesh.add_triangle(a + 1, a + 3, a + 2);
    }
    painter.add(Shape::mesh(mesh));
}
