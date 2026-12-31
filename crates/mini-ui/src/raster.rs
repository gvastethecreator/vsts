//! Headless rendering of an editor to RGBA pixels: egui's own tessellated meshes, filled on the
//! CPU. Screenshots then need no window, focus or desktop.

use std::collections::HashMap;

use crate::egui::{self, epaint::Primitive, Color32, ImageData, Pos2, RawInput, Rect, TextureId, ViewportId, ViewportInfo};

struct Texture {
    size: [usize; 2],
    pixels: Vec<Color32>,
}

/// Runs `frames` editor frames `dt` seconds apart (calling `between` before each) and returns the
/// last one as RGBA rows of `size * scale` pixels.
pub fn render(size: (u32, u32), scale: f32, frames: usize, dt: f64, frame: &mut dyn FnMut(&mut egui::Ui), between: &mut dyn FnMut()) -> (u32, u32, Vec<u8>) {
    let ctx = egui::Context::default();
    crate::setup(&ctx);
    let mut textures: HashMap<TextureId, Texture> = HashMap::new();
    let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(size.0 as f32, size.1 as f32));
    let mut shapes = Vec::new();
    for i in 0..frames.max(1) {
        between();
        let mut input = RawInput { screen_rect: Some(screen), time: Some(i as f64 * dt), ..Default::default() };
        input.viewports.insert(ViewportId::ROOT, ViewportInfo { native_pixels_per_point: Some(scale), ..Default::default() });
        let mut out = ctx.run_ui(input, &mut *frame);
        for (id, deltas) in out.textures_delta.set.drain() {
            for delta in deltas {
                let (dsize, pixels): ([usize; 2], Vec<Color32>) = match &delta.image {
                    ImageData::Color(image) => (image.resolution(), image.pixels().to_vec()),
                };
                match delta.pos {
                    None => {
                        textures.insert(id, Texture { size: dsize, pixels });
                    }
                    Some([x0, y0]) => {
                        if let Some(t) = textures.get_mut(&id) {
                            for y in 0..dsize[1] {
                                for x in 0..dsize[0] {
                                    t.pixels[(y0 + y) * t.size[0] + x0 + x] = pixels[y * dsize[0] + x];
                                }
                            }
                        }
                    }
                }
            }
        }
        for id in out.textures_delta.free.drain() {
            if i + 1 < frames {
                textures.remove(&id);
            }
        }
        shapes = out.shapes;
    }
    let primitives = ctx.tessellate(shapes, scale);
    let (w, h) = ((size.0 as f32 * scale).round() as usize, (size.1 as f32 * scale).round() as usize);
    let mut img = vec![[0.0f32; 4]; w * h];
    for prim in primitives {
        let Primitive::Mesh(mesh) = prim.primitive else { continue };
        let Some(tex) = textures.get(&mesh.texture_id) else { continue };
        let clip = prim.clip_rect;
        let (cx0, cy0) = ((clip.min.x * scale).max(0.0) as usize, (clip.min.y * scale).max(0.0) as usize);
        let (cx1, cy1) = (((clip.max.x * scale).ceil() as usize).min(w), ((clip.max.y * scale).ceil() as usize).min(h));
        for tri in mesh.indices.chunks_exact(3) {
            let v = [mesh.vertices[tri[0] as usize], mesh.vertices[tri[1] as usize], mesh.vertices[tri[2] as usize]];
            let p = v.map(|v| (v.pos.x * scale, v.pos.y * scale));
            let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
            if area.abs() < 1e-8 {
                continue;
            }
            let x0 = (p.iter().map(|q| q.0).fold(f32::MAX, f32::min).floor().max(0.0) as usize).max(cx0);
            let x1 = (p.iter().map(|q| q.0).fold(f32::MIN, f32::max).ceil() as usize).min(cx1);
            let y0 = (p.iter().map(|q| q.1).fold(f32::MAX, f32::min).floor().max(0.0) as usize).max(cy0);
            let y1 = (p.iter().map(|q| q.1).fold(f32::MIN, f32::max).ceil() as usize).min(cy1);
            for y in y0..y1 {
                for x in x0..x1 {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let edge = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0) * (py - a.1) - (px - a.0) * (b.1 - a.1);
                    let w0 = edge(p[1], p[2]) / area;
                    let w1 = edge(p[2], p[0]) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                        continue;
                    }
                    let mix = |f: &dyn Fn(usize) -> f32| w0 * f(0) + w1 * f(1) + w2 * f(2);
                    let u = mix(&|i| v[i].uv.x);
                    let t = mix(&|i| v[i].uv.y);
                    let texel = sample(tex, u, t);
                    let mut src = [0.0f32; 4];
                    for (c, s) in src.iter_mut().enumerate() {
                        let vc = mix(&|i| f32::from(v[i].color.to_array()[c]) / 255.0);
                        *s = vc * texel[c];
                    }
                    let dst = &mut img[y * w + x];
                    for c in 0..4 {
                        dst[c] = src[c] + dst[c] * (1.0 - src[3]);
                    }
                }
            }
        }
    }
    let bytes = img.iter().flat_map(|px| [px[0], px[1], px[2]].map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8).into_iter().chain([255])).collect();
    (w as u32, h as u32, bytes)
}

/// Bilinear premultiplied texel at normalized coordinates, as 0..1 floats.
fn sample(tex: &Texture, u: f32, v: f32) -> [f32; 4] {
    let (tw, th) = (tex.size[0], tex.size[1]);
    let x = (u * tw as f32 - 0.5).clamp(0.0, (tw - 1) as f32);
    let y = (v * th as f32 - 0.5).clamp(0.0, (th - 1) as f32);
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(tw - 1), (y0 + 1).min(th - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let at = |x: usize, y: usize| tex.pixels[y * tw + x].to_array().map(|c| f32::from(c) / 255.0);
    let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    std::array::from_fn(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy)
}
