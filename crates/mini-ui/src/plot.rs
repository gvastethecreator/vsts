//! Drawing helpers for live views: curves, filled areas, grids and axis mappings.

use crate::egui::{epaint::Mesh, pos2, Color32, Painter, Pos2, Rect, Shape, Stroke};

/// x position of `freq` on a 20 Hz .. 20 kHz log axis across `rect`.
pub fn freq_x(rect: Rect, freq: f32) -> f32 {
    rect.left() + rect.width() * ((freq.max(1.0) / 20.0).ln() / 1000f32.ln())
}

/// The frequency at x on the same axis.
pub fn x_freq(rect: Rect, x: f32) -> f32 {
    20.0 * 1000f32.powf((x - rect.left()) / rect.width())
}

/// y position of `db` with `top_db` at the top and `bottom_db` at the bottom of `rect`.
pub fn db_y(rect: Rect, db: f32, top_db: f32, bottom_db: f32) -> f32 {
    let t = ((top_db - db) / (top_db - bottom_db)).clamp(0.0, 1.0);
    rect.top() + rect.height() * t
}

pub fn line(painter: &Painter, points: Vec<Pos2>, width: f32, color: Color32) {
    if points.len() >= 2 {
        painter.add(Shape::line(points, Stroke::new(width, color)));
    }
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

/// Vertical lines at the usual decade frequencies and horizontal lines at `dbs`.
pub fn freq_grid(painter: &Painter, rect: Rect, dbs: &[f32], top_db: f32, bottom_db: f32, color: Color32) {
    for f in [50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0] {
        let x = freq_x(rect, f);
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, color));
    }
    for &db in dbs {
        let y = db_y(rect, db, top_db, bottom_db);
        painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0_f32, color));
    }
}
