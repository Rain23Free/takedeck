//! Bending finished drawings: everything painted since a mark is cut out with a convex
//! outline and moved point by point (turning, mirroring, 3D cube, round windows …).

use eframe::egui::{self, epaint::Vertex, layers::ShapeIdx, pos2, Color32, Mesh, Painter, Pos2, Rect, Shape};

/// How many shapes the layer has so far (start mark for `warp`).
pub fn mark(p: &Painter) -> usize {
    p.ctx().graphics_mut(|g| g.entry(p.layer_id()).next_idx().0)
}

pub fn corners(r: Rect) -> Vec<Pos2> {
    vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()]
}

fn between(a: &Vertex, b: &Vertex, t: f32) -> Vertex {
    let c = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    let (ca, cb) = (a.color, b.color);
    Vertex {
        pos: a.pos + (b.pos - a.pos) * t,
        uv: a.uv + (b.uv - a.uv) * t,
        color: Color32::from_rgba_premultiplied(c(ca.r(), cb.r()), c(ca.g(), cb.g()), c(ca.b(), cb.b()), c(ca.a(), cb.a())),
    }
}

/// Cuts a polygon with a convex outline (clockwise on the screen).
fn cut(poly: Vec<Vertex>, outline: &[Pos2]) -> Vec<Vertex> {
    let mut poly = poly;
    for i in 0..outline.len() {
        let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
        let side = |v: &Vertex| (b.x - a.x) * (v.pos.y - a.y) - (b.y - a.y) * (v.pos.x - a.x);
        if poly.iter().all(|v| side(v) >= 0.0) {
            continue;
        }
        let mut out = Vec::with_capacity(poly.len() + 1);
        for k in 0..poly.len() {
            let (p, q) = (&poly[k], &poly[(k + 1) % poly.len()]);
            let (sp, sq) = (side(p), side(q));
            if sp >= 0.0 {
                out.push(*p);
            }
            if (sp >= 0.0) != (sq >= 0.0) {
                out.push(between(p, q, sp / (sp - sq)));
            }
        }
        poly = out;
        if poly.len() < 3 {
            return Vec::new();
        }
    }
    poly
}

fn split(m: &mut Mesh, t: [Vertex; 3], max: f32, depth: u32, map: &dyn Fn(Pos2) -> Pos2) {
    let d = [t[0].pos.distance(t[1].pos), t[1].pos.distance(t[2].pos), t[2].pos.distance(t[0].pos)];
    if depth > 0 && max > 0.0 && d.iter().any(|x| *x > max) {
        let (ab, bc, ca) = (between(&t[0], &t[1], 0.5), between(&t[1], &t[2], 0.5), between(&t[2], &t[0], 0.5));
        for part in [[t[0], ab, ca], [ab, t[1], bc], [ca, bc, t[2]], [ab, bc, ca]] {
            split(m, part, max, depth - 1, map);
        }
        return;
    }
    let base = m.vertices.len() as u32;
    for v in t {
        m.vertices.push(Vertex { pos: map(v.pos), ..v });
    }
    m.indices.extend([base, base + 1, base + 2]);
}

/// Moves everything painted since `start` with `map`. `outline` (convex, clockwise) cuts first;
/// `fine` = longest edge that is moved in one piece (0 = straight mapping, no need to divide);
/// `bound` limits the result.
pub fn warp(p: &Painter, start: usize, outline: Option<&[Pos2]>, fine: f32, bound: Rect, map: &dyn Fn(Pos2) -> Pos2) {
    let ctx = p.ctx();
    let ppp = ctx.pixels_per_point();
    let opts = ctx.tessellation_options(|o| *o);
    let (tex, discs) = ctx.fonts(|f| (f.font_image_size(), f.texture_atlas().lock().prepared_discs()));
    let mut tess = egui::epaint::Tessellator::new(ppp, opts, tex, discs);
    ctx.graphics_mut(|g| {
        let list = g.entry(p.layer_id());
        let end = list.next_idx().0;
        for i in start..end {
            list.mutate_shape(ShapeIdx(i), |cs| {
                let clip = cs.clip_rect;
                let mut parts = Vec::new();
                let mut todo = vec![std::mem::replace(&mut cs.shape, Shape::Noop)];
                while let Some(s) = todo.pop() {
                    match s {
                        // popped from the end: keep the painting order
                        Shape::Vec(v) => todo.extend(v.into_iter().rev()),
                        Shape::Noop | Shape::Callback(_) => {}
                        s => parts.push(s),
                    }
                }
                let border = clip.is_finite().then(|| corners(clip));
                let mut done = Vec::new();
                for s in parts {
                    let mut m = Mesh::default();
                    tess.tessellate_shape(s, &mut m);
                    let mut out = Mesh::with_texture(m.texture_id);
                    for t in m.indices.chunks_exact(3) {
                        let mut poly: Vec<Vertex> = t.iter().map(|k| m.vertices[*k as usize]).collect();
                        if let Some(b) = &border {
                            poly = cut(poly, b);
                        }
                        if let (Some(o), false) = (outline, poly.is_empty()) {
                            poly = cut(poly, o);
                        }
                        for k in 1..poly.len().saturating_sub(1) {
                            split(&mut out, [poly[0], poly[k], poly[k + 1]], fine, 5, map);
                        }
                    }
                    if !out.is_empty() {
                        done.push(Shape::mesh(out));
                    }
                }
                cs.shape = Shape::Vec(done);
                cs.clip_rect = bound;
            });
        }
    });
}

/// A circle as outline.
pub fn circle(c: Pos2, r: f32) -> Vec<Pos2> {
    (0..72)
        .map(|k| {
            let a = k as f32 / 72.0 * std::f32::consts::TAU;
            c + egui::vec2(a.cos(), a.sin()) * r
        })
        .collect()
}

/// One upright side of a turning cube: `turn` in quarter turns (0 = seen from the front,
/// 1 = turned away to the left), `size` = 1 fills the picture when seen from the front.
pub fn cube_side(r: Rect, turn: f32, size: f32) -> impl Fn(Pos2) -> Pos2 {
    let a = turn * std::f32::consts::FRAC_PI_2;
    let (sn, cs) = a.sin_cos();
    move |q: Pos2| {
        // unit cube with half width 1, the viewer at distance 4 from the front side
        let (u, v) = ((q.x - r.center().x) / (r.width() / 2.0), (q.y - r.center().y) / (r.height() / 2.0));
        let (x, z) = (u * cs - sn, 1.0 - (u * sn + cs));
        let k = 4.0 / (4.0 + z) * size;
        pos2(r.center().x + x * k * r.width() / 2.0, r.center().y + v * k * r.height() / 2.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cutting_and_cube() {
        let v = |x: f32, y: f32| Vertex { pos: pos2(x, y), uv: pos2(x / 10.0, y / 10.0), color: Color32::WHITE };
        let r = Rect::from_min_max(pos2(0.0, 0.0), pos2(5.0, 5.0));
        let p = cut(vec![v(0.0, 0.0), v(10.0, 0.0), v(10.0, 10.0)], &corners(r));
        assert!(p.len() >= 3 && p.iter().all(|v| v.pos.x <= 5.001 && v.pos.y <= 5.001));
        assert!(p.iter().all(|v| (v.uv.x * 10.0 - v.pos.x).abs() < 1e-3));
        assert!(cut(vec![v(6.0, 6.0), v(9.0, 6.0), v(9.0, 9.0)], &corners(r)).is_empty());
        // seen from the front the side is the picture itself, a quarter turn shows only its edge
        let r = Rect::from_min_max(pos2(0.0, 0.0), pos2(160.0, 90.0));
        let f = cube_side(r, 0.0, 1.0);
        assert!(f(r.left_top()).distance(r.left_top()) < 1e-3 && f(r.right_bottom()).distance(r.right_bottom()) < 1e-3);
        let f = cube_side(r, 1.0, 1.0);
        assert!((f(r.left_top()).x - f(r.left_bottom()).x).abs() < 1e-3 && f(r.right_top()).x < 1.0);
    }
}
