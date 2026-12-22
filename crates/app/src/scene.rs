//! A noite de luar da tela inicial, desenhada com as cores do tema.

use std::f32::consts::PI;

use eframe::egui::{Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

use crate::design::Tokens;

/// Cor do céu no alto, onde ficam os textos.
pub fn sky(t: &Tokens) -> Color32 {
    t.bg.lerp_to_gamma(t.accent, if t.dark { 0.16 } else { 0.14 })
}

/// Preenche `rect` com céu, lua, serras, cristais e pinheiros. A colina da frente tem a
/// cor do fundo, então o que vier embaixo continua o desenho.
pub fn paint(painter: &Painter, rect: Rect, t: &Tokens) {
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let (w, h) = (rect.width(), rect.height());
    let at = |x: f32, y: f32| pos2(rect.left() + w * x, rect.top() + h * y);
    let mix = |amount: f32| t.bg.lerp_to_gamma(t.accent, amount);

    // Céu: mais claro perto do horizonte.
    let glow = if t.dark { mix(0.34) } else { mix(0.03) };
    gradient(&painter, rect, sky(t), glow);

    let moon = at(0.76, 0.37);
    let r = (h * 0.21).min(w * 0.13);
    let lit = if t.dark {
        Color32::WHITE.lerp_to_gamma(t.accent, 0.14)
    } else {
        t.bg.lerp_to_gamma(t.accent, 0.62)
    };
    halo(
        &painter,
        moon,
        0.0,
        r * 2.6,
        lit.gamma_multiply(if t.dark { 0.22 } else { 0.16 }),
    );

    if t.dark {
        for (x, y, size) in STARS {
            let p = at(x, y);
            if p.distance(moon) > r * 1.4 {
                painter.circle_filled(p, size, lit.gamma_multiply(0.75));
            }
        }
    }

    let faint = lit.gamma_multiply(if t.dark { 0.34 } else { 0.42 });
    rune_ring(&painter, moon, r * 1.42, faint);
    wire_d20(&painter, moon, r * 1.12, faint);
    crescent(&painter, moon, r, lit);

    // Da serra mais distante (perto da cor do céu) à colina da frente (cor do fundo).
    let layer = |i: f32| {
        if t.dark {
            glow.lerp_to_gamma(t.bg, i)
        } else {
            mix(0.16 + i * 0.26)
        }
    };
    let far = |x: f32| 0.66 - 0.10 * peak(x, 2.3, 0.4) - 0.05 * peak(x, 5.1, 1.7);
    let middle = |x: f32| 0.78 - 0.09 * peak(x, 1.7, 2.6) - 0.03 * peak(x, 6.3, 0.2);
    ridge(&painter, rect, layer(0.30), far);
    ridge(&painter, rect, layer(0.55), middle);

    let stone = layer(0.80);
    let near = |x: f32| 0.87 - 0.05 * (x * 5.0 + 0.6).sin() - 0.02 * (x * 13.0).sin();
    for (x, size) in PINES {
        pine(&painter, at(x, near(x) + 0.02), h * size, stone);
    }
    ridge(&painter, rect, stone, near);
    let facet = stone.lerp_to_gamma(t.accent, 0.6);
    for (x, size, lean) in CRYSTALS {
        crystal(
            &painter,
            at(x, near(x) + 0.03),
            h * size,
            lean,
            stone,
            facet,
        );
    }

    let front = |x: f32| 0.965 - 0.03 * (x * 4.0 + 3.0).sin();
    ridge(&painter, rect, t.bg, front);
}

const STARS: [(f32, f32, f32); 16] = [
    (0.05, 0.62, 1.0),
    (0.12, 0.10, 1.3),
    (0.22, 0.05, 0.9),
    (0.31, 0.52, 1.0),
    (0.37, 0.13, 1.4),
    (0.42, 0.36, 0.9),
    (0.47, 0.08, 1.0),
    (0.51, 0.47, 1.2),
    (0.56, 0.20, 1.5),
    (0.60, 0.40, 0.9),
    (0.64, 0.07, 1.0),
    (0.87, 0.06, 1.3),
    (0.91, 0.42, 1.0),
    (0.94, 0.18, 1.5),
    (0.97, 0.34, 0.9),
    (0.99, 0.08, 1.0),
];
/// Posição, altura e inclinação.
const CRYSTALS: [(f32, f32, f32); 4] = [
    (0.585, 0.13, -0.35),
    (0.600, 0.22, -0.10),
    (0.622, 0.17, 0.18),
    (0.638, 0.10, 0.42),
];
const PINES: [(f32, f32); 11] = [
    (0.02, 0.22),
    (0.06, 0.29),
    (0.10, 0.20),
    (0.15, 0.25),
    (0.21, 0.15),
    (0.84, 0.16),
    (0.88, 0.25),
    (0.91, 0.19),
    (0.94, 0.31),
    (0.98, 0.24),
    (0.40, 0.11),
];

/// Onda de picos suaves entre 0 e 1.
fn peak(x: f32, frequency: f32, phase: f32) -> f32 {
    (x * frequency * std::f32::consts::PI + phase).sin().abs()
}

fn gradient(painter: &Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(mesh));
}

/// Anel que some para fora.
fn halo(painter: &Painter, center: Pos2, inner: f32, outer: f32, color: Color32) {
    const N: u32 = 48;
    let mut mesh = Mesh::default();
    for i in 0..N {
        let a = i as f32 / N as f32 * std::f32::consts::TAU;
        let dir = vec2(a.cos(), a.sin());
        mesh.colored_vertex(center + dir * inner, color);
        mesh.colored_vertex(center + dir * outer, Color32::TRANSPARENT);
        let (a, b, next) = (2 * i, 2 * i + 1, 2 * ((i + 1) % N));
        mesh.add_triangle(a, b, next);
        mesh.add_triangle(b, next + 1, next);
    }
    painter.add(Shape::mesh(mesh));
}

fn ridge(painter: &Painter, rect: Rect, color: Color32, height: impl Fn(f32) -> f32) {
    let steps = (rect.width() / 6.0).ceil().max(2.0) as u32;
    let mut mesh = Mesh::default();
    let mut edge = Vec::new();
    for i in 0..=steps {
        let x = i as f32 / steps as f32;
        let top = pos2(
            rect.left() + rect.width() * x,
            rect.top() + rect.height() * height(x),
        );
        mesh.colored_vertex(top, color);
        mesh.colored_vertex(pos2(top.x, rect.bottom()), color);
        edge.push(top);
        if i > 0 {
            let n = 2 * i;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n - 1, n, n + 1);
        }
    }
    painter.add(Shape::mesh(mesh));
    // A linha suaviza o serrilhado da malha.
    painter.add(Shape::line(edge, Stroke::new(1.5, color)));
}

fn pine(painter: &Painter, base: Pos2, height: f32, color: Color32) {
    for (from, to, half) in [(0.12, 0.55, 0.24), (0.36, 0.78, 0.18), (0.60, 1.0, 0.12)] {
        painter.add(Shape::convex_polygon(
            vec![
                base + vec2(-half, -from) * height,
                base + vec2(0.0, -to) * height,
                base + vec2(half, -from) * height,
            ],
            color,
            Stroke::NONE,
        ));
    }
    let trunk = Rect::from_min_max(
        base + vec2(-0.03, -0.14) * height,
        base + vec2(0.03, 0.10) * height,
    );
    painter.rect_filled(trunk, 0.0, color);
}

/// Lua crescente: faixa entre o arco de fora e o arco de dentro.
fn crescent(painter: &Painter, center: Pos2, r: f32, color: Color32) {
    const N: u32 = 40;
    // O disco que recorta a lua fica acima e à direita.
    let (cut, cut_r) = (vec2(0.46, -0.30) * r, r * 0.86);
    let d = cut.length();
    let toward = cut.angle();
    // Ângulo, visto do centro da lua, onde os dois círculos se cruzam.
    let half = ((r * r + d * d - cut_r * cut_r) / (2.0 * r * d)).acos();
    let inner_half = ((cut_r * cut_r + d * d - r * r) / (2.0 * cut_r * d)).acos();
    let polar = |a: f32| vec2(a.cos(), a.sin());
    let full = std::f32::consts::TAU;
    let mut mesh = Mesh::default();
    let (mut outer, mut inner) = (Vec::new(), Vec::new());
    for i in 0..=N {
        let k = i as f32 / N as f32;
        let a = toward + half + k * (full - 2.0 * half);
        let b = toward + PI - inner_half * (1.0 - 2.0 * k);
        outer.push(center + polar(a) * r);
        inner.push(center + cut + polar(b) * cut_r);
        mesh.colored_vertex(outer[i as usize], color);
        mesh.colored_vertex(inner[i as usize], color);
        if i > 0 {
            let n = 2 * i;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n - 1, n, n + 1);
        }
    }
    painter.add(Shape::mesh(mesh));
    let edge = Stroke::new(1.2, color);
    painter.add(Shape::line(outer, edge));
    painter.add(Shape::line(inner, edge));
}

/// Dois círculos finos com sinais inventados entre eles.
fn rune_ring(painter: &Painter, center: Pos2, r: f32, color: Color32) {
    let stroke = Stroke::new(1.2, color);
    painter.circle_stroke(center, r, stroke);
    painter.circle_stroke(center, r * 1.17, stroke);
    const COUNT: usize = 18;
    for i in 0..COUNT {
        let a = i as f32 / COUNT as f32 * std::f32::consts::TAU;
        let out = vec2(a.cos(), a.sin());
        let side = vec2(-out.y, out.x);
        for (x0, y0, x1, y1) in RUNES[i % RUNES.len()] {
            let at = |x: f32, y: f32| center + out * r * (1.035 + 0.10 * y) + side * r * 0.10 * x;
            painter.line_segment([at(*x0, *y0), at(*x1, *y1)], stroke);
        }
    }
}

type Strokes = &'static [(f32, f32, f32, f32)];
const RUNES: [Strokes; 6] = [
    &[
        (0.0, 0.0, 0.0, 1.0),
        (0.0, 1.0, 0.5, 0.6),
        (0.0, 0.6, 0.5, 0.2),
    ],
    &[
        (-0.4, 0.0, -0.4, 1.0),
        (0.4, 0.0, 0.4, 1.0),
        (-0.4, 0.7, 0.4, 0.3),
    ],
    &[
        (0.0, 0.0, 0.0, 1.0),
        (-0.4, 0.6, 0.0, 1.0),
        (0.0, 1.0, 0.4, 0.6),
    ],
    &[(-0.4, 0.0, 0.4, 1.0), (-0.4, 1.0, 0.4, 0.0)],
    &[(0.3, 1.0, -0.3, 0.5), (-0.3, 0.5, 0.3, 0.0)],
    &[
        (-0.3, 0.0, -0.3, 1.0),
        (-0.3, 1.0, 0.4, 0.6),
        (0.4, 0.6, -0.3, 0.3),
    ],
];

/// Um d20 visto de frente, só em linhas.
fn wire_d20(painter: &Painter, center: Pos2, r: f32, color: Color32) {
    let corner = |i: usize, n: usize, r: f32| {
        let a = i as f32 / n as f32 * std::f32::consts::TAU - PI / 2.0;
        center + vec2(a.cos(), a.sin()) * r
    };
    let hull: [Pos2; 6] = std::array::from_fn(|i| corner(i, 6, r));
    let face: [Pos2; 3] = std::array::from_fn(|i| corner(i, 3, r * 0.62));
    let stroke = Stroke::new(1.2, color);
    painter.add(Shape::closed_line(hull.to_vec(), stroke));
    painter.add(Shape::closed_line(face.to_vec(), stroke));
    for (i, p) in face.iter().enumerate() {
        for j in [2 * i + 5, 2 * i, 2 * i + 1] {
            painter.line_segment([*p, hull[j % 6]], stroke);
        }
    }
}

/// Cristal com uma face na sombra e outra virada para a lua.
fn crystal(painter: &Painter, base: Pos2, tall: f32, lean: f32, dark: Color32, light: Color32) {
    let up = vec2(lean, -1.0).normalized() * tall;
    let side = vec2(-up.y, up.x) * 0.16;
    let tip = base + up;
    let neck = base + up * 0.72;
    let face = |points: Vec<Pos2>, color| {
        painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
    };
    face(vec![base - side, neck - side, tip, base], dark);
    face(vec![base, tip, neck + side, base + side], light);
}

/// Tinta para textos sobre o céu.
pub fn title_ink(t: &Tokens) -> Color32 {
    let backs = [0.0, 0.15, 0.25, 0.37].map(|a| t.bg.lerp_to_gamma(t.accent, a));
    crate::design::readable(t.text, &backs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::design::{ThemeId, contrast};

    #[test]
    fn titles_are_readable_over_the_sky() {
        for id in ThemeId::LIGHT.into_iter().chain(ThemeId::DARK) {
            let t = id.tokens();
            let ink = title_ink(&t);
            for amount in [0.0, 0.16, 0.34, 0.37] {
                let back = t.bg.lerp_to_gamma(t.accent, amount);
                assert!(contrast(ink, back) >= 4.5, "{} em {amount}", id.name());
            }
        }
    }
}
