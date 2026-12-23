//! Projeção de sólidos convexos sobre a mesa. A animação usa os valores do chat.

use std::{
    collections::HashMap,
    f32::consts::TAU,
    ops::{Add, Mul, Sub},
    time::Duration,
};

use eframe::egui::{
    self, Color32, FontId, Id, LayerId, Order, Painter, Pos2, Rect, Shape, Stroke, StrokeKind,
    epaint::Mesh, vec2,
};
use moonlight_core::{
    dice::{Roll, RolledTerm},
    model::Audience,
};

use crate::design::Tokens;

const MAX_VISUAL_DICE: usize = 8;
const FLIGHT: f32 = 1.18;
const STAGGER: f32 = 0.065;
const HOLD: f32 = 1.25;
const FADE: f32 = 0.38;
const CAMERA: V = V(0.0, 0.57, 0.822);
const LIGHT: V = V(-0.42, -0.48, 0.77);

#[derive(Default)]
pub struct DiceOverlay {
    active: Option<Throw>,
    solids: HashMap<u32, Solid>,
}

struct Throw {
    start: f64,
    dice: Vec<VisualDie>,
    heading: String,
    expression: String,
    total: String,
}

#[derive(Clone, Copy)]
struct VisualDie {
    sides: u32,
    value: u32,
    kept: bool,
    markings: Markings,
}

#[derive(Clone, Copy)]
enum Markings {
    Standard,
    Tens,
    Units,
}

impl DiceOverlay {
    pub fn start(&mut self, ctx: &egui::Context, roll: &Roll, name: &str, audience: &Audience) {
        let mut dice = Vec::new();
        let mut extra = 0;
        for term in &roll.terms {
            let RolledTerm::Dice {
                sides,
                dice: rolled,
                ..
            } = term
            else {
                continue;
            };
            for die in rolled {
                let slots = if *sides == 100 { 2 } else { 1 };
                if dice.len() + slots > MAX_VISUAL_DICE {
                    extra += 1;
                    continue;
                }
                if *sides == 100 {
                    let value = die.value % 100;
                    for (digit, markings) in
                        [(value / 10, Markings::Tens), (value % 10, Markings::Units)]
                    {
                        dice.push(VisualDie {
                            sides: 10,
                            value: digit + 1,
                            kept: die.kept,
                            markings,
                        });
                    }
                } else {
                    let sides = match sides {
                        2 | 4 | 6 | 8 | 10 | 12 | 20 => *sides,
                        _ => 0,
                    };
                    dice.push(VisualDie {
                        sides,
                        value: die.value,
                        kept: die.kept,
                        markings: Markings::Standard,
                    });
                }
            }
        }
        if dice.is_empty() {
            return;
        }
        for die in &dice {
            self.solids
                .entry(die.sides)
                .or_insert_with(|| Solid::new(die.sides));
        }
        let heading = match audience {
            Audience::GmOnly => format!("{name} · Rolagem secreta"),
            _ => name.to_owned(),
        };
        let detail = roll
            .label
            .as_deref()
            .map(|label| format!("{label} · "))
            .unwrap_or_default();
        let more = if extra > 0 {
            format!(" · +{extra} no chat")
        } else {
            String::new()
        };
        self.active = Some(Throw {
            start: ctx.input(|i| i.time),
            dice,
            heading,
            expression: format!("{detail}{}{more}", roll.expr),
            total: roll.total.to_string(),
        });
        ctx.request_repaint();
    }

    pub fn show(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(throw) = &self.active else { return };
        let age = (ctx.input(|i| i.time) - throw.start).max(0.0) as f32;
        let landed = FLIGHT + (throw.dice.len() - 1) as f32 * STAGGER;
        let fade = 1.0 - ((age - landed - HOLD) / FADE).clamp(0.0, 1.0);
        if fade <= 0.0 {
            self.active = None;
            return;
        }

        let screen = ctx.content_rect();
        let paint = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::unique("dice-overlay")));
        let columns = throw.dice.len().min(4);
        let rows = throw.dice.len().div_ceil(columns);
        let scale = (screen.width().min(screen.height()) * 0.092).clamp(26.0, 56.0);
        let spacing = scale * 2.43;
        let center = screen.center() + vec2(0.0, -scale * 0.18);
        let row_y = |row: usize| center.y + (row as f32 - (rows - 1) as f32 * 0.5) * spacing;
        for (i, die) in throw.dice.iter().enumerate() {
            let row = i / columns;
            let row_len = (throw.dice.len() - row * columns).min(columns);
            let slot = (i % columns) as f32 - (row_len - 1) as f32 * 0.5;
            let end = Pos2::new(center.x + slot * spacing, row_y(row));
            let time = (age - i as f32 * STAGGER) / FLIGHT;
            if time >= 0.0 {
                self.solids[&die.sides].draw(&paint, screen, *die, i, end, scale, time, fade);
            }
        }

        if age >= landed {
            let opacity = fade * ((age - landed) / 0.18).clamp(0.0, 1.0);
            let card = Pos2::new(center.x, row_y(rows - 1) + scale * 0.55 + 24.0);
            throw.result(&paint, t, card, screen.width(), opacity);
        }
        if age < landed + 0.18 || fade < 1.0 {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_secs_f32(landed + HOLD - age + 0.01));
        }
    }
}

impl Throw {
    fn result(&self, paint: &Painter, t: &Tokens, at: Pos2, width: f32, opacity: f32) {
        let width = (width - 32.0).clamp(180.0, 370.0);
        let card = Rect::from_center_size(at + vec2(0.0, 30.0), vec2(width, 60.0));
        let ink = |color: Color32| color.gamma_multiply(opacity);
        paint.rect_filled(
            card.translate(vec2(0.0, 4.0)),
            12,
            ink(Color32::from_black_alpha(90)),
        );
        paint.rect(
            card,
            12,
            ink(t.surface),
            Stroke::new(1.0, ink(t.border)),
            StrokeKind::Inside,
        );
        let value = paint.layout_no_wrap(
            self.total.clone(),
            FontId::proportional(28.0),
            ink(t.accent_text),
        );
        let value_at = card.right_center() - vec2(value.size().x + 14.0, value.size().y * 0.5);
        let text_width = (value_at.x - card.left() - 32.0).max(0.0);
        for (text, size, color, y) in [
            (&self.heading, 15.0, t.text, 10.0),
            (&self.expression, 13.0, t.muted, 32.0),
        ] {
            let left = card.left_top() + vec2(14.0, y);
            let galley = paint.layout(
                text.clone(),
                FontId::proportional(size),
                ink(color),
                text_width,
            );
            let clip = Rect::from_min_size(left, vec2(text_width, 20.0));
            paint.with_clip_rect(clip).galley(left, galley, ink(color));
        }
        paint.galley(value_at, value, ink(t.accent_text));
    }
}

#[derive(Clone, Copy, Debug)]
struct V(f32, f32, f32);

impl Add for V {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self(self.0 + rhs.0, self.1 + rhs.1, self.2 + rhs.2)
    }
}

impl Sub for V {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        self + rhs * -1.0
    }
}

impl Mul<f32> for V {
    type Output = Self;
    fn mul(self, rhs: f32) -> Self {
        Self(self.0 * rhs, self.1 * rhs, self.2 * rhs)
    }
}

impl V {
    fn dot(self, other: Self) -> f32 {
        self.0 * other.0 + self.1 * other.1 + self.2 * other.2
    }

    fn cross(self, other: Self) -> Self {
        Self(
            self.1 * other.2 - self.2 * other.1,
            self.2 * other.0 - self.0 * other.2,
            self.0 * other.1 - self.1 * other.0,
        )
    }

    fn unit(self) -> Self {
        self * self.dot(self).sqrt().recip()
    }

    fn rotate(self, axis: Self, (sin, cos): (f32, f32)) -> Self {
        self * cos + axis.cross(self) * sin + axis * (axis.dot(self) * (1.0 - cos))
    }
}

const ZERO: V = V(0.0, 0.0, 0.0);

struct Face {
    vertices: Vec<usize>,
    normal: V,
    center: V,
    right: V,
    radius: f32,
}

struct Solid {
    vertices: Vec<V>,
    faces: Vec<Face>,
}

fn ring(count: usize, phase: f32, z: f32) -> impl Iterator<Item = V> {
    (0..count).map(move |i| {
        let (sin, cos) = (TAU * i as f32 / count as f32 + phase).sin_cos();
        V(cos, sin, z)
    })
}

impl Solid {
    fn new(sides: u32) -> Self {
        let cube = [-1.0, 1.0].into_iter().flat_map(|x| {
            [-1.0, 1.0]
                .into_iter()
                .flat_map(move |y| [-1.0, 1.0].map(|z| V(x, y, z)))
        });
        let ico = || {
            let phi = (1.0 + 5.0_f32.sqrt()) * 0.5;
            [-1.0, 1.0]
                .into_iter()
                .flat_map(move |sign| {
                    [-phi, phi].into_iter().flat_map(move |long| {
                        [V(0.0, sign, long), V(long, 0.0, sign), V(sign, long, 0.0)]
                    })
                })
                .collect()
        };
        let vertices = match sides {
            4 => cube.filter(|p| p.0 * p.1 * p.2 > 0.0).collect(),
            6 => cube.collect(),
            8 => vec![
                V(1., 0., 0.),
                V(-1., 0., 0.),
                V(0., 1., 0.),
                V(0., -1., 0.),
                V(0., 0., 1.),
                V(0., 0., -1.),
            ],
            10 => {
                let height = 0.5;
                let antiprism = ring(5, 0.0, height)
                    .chain(ring(5, TAU / 10.0, -height))
                    .collect();
                Self::hull(antiprism).dual_vertices()
            }
            12 => Self::hull(ico()).dual_vertices(),
            20 => ico(),
            _ => {
                let (edges, depth) = if sides == 2 { (24, 0.16) } else { (8, 0.35) };
                ring(edges, 0.0, depth)
                    .chain(ring(edges, 0.0, -depth))
                    .collect()
            }
        };
        let radius = vertices
            .iter()
            .map(|v| v.dot(*v))
            .fold(0.0, f32::max)
            .sqrt();
        Self::hull(vertices.into_iter().map(|v| v * radius.recip()).collect())
    }

    fn dual_vertices(&self) -> Vec<V> {
        self.faces
            .iter()
            .map(|face| face.normal * face.normal.dot(face.center).recip())
            .collect()
    }

    /// Cada plano de apoio do casco gera uma face, incluindo as coplanares.
    fn hull(vertices: Vec<V>) -> Self {
        const EPS: f32 = 0.0001;
        let mut faces = Vec::<Face>::new();
        let len = vertices.len();
        for a in 0..len {
            for b in a + 1..len {
                for c in b + 1..len {
                    let normal = (vertices[b] - vertices[a]).cross(vertices[c] - vertices[a]);
                    if normal.dot(normal) < EPS * EPS {
                        continue;
                    }
                    let mut normal = normal.unit();
                    let mut plane = normal.dot(vertices[a]);
                    if plane < 0.0 {
                        normal = normal * -1.0;
                        plane = -plane;
                    }
                    if vertices.iter().any(|v| normal.dot(*v) > plane + EPS)
                        || faces.iter().any(|face| face.normal.dot(normal) > 1.0 - EPS)
                    {
                        continue;
                    }
                    let mut indices: Vec<_> = (0..len)
                        .filter(|&i| (normal.dot(vertices[i]) - plane).abs() < EPS)
                        .collect();
                    let center = indices.iter().fold(ZERO, |p, &i| p + vertices[i])
                        * (indices.len() as f32).recip();
                    let axis = (vertices[a] - center).unit();
                    let across = normal.cross(axis);
                    indices.sort_by(|&i, &j| {
                        let angle = |i: usize| {
                            (vertices[i] - center)
                                .dot(across)
                                .atan2((vertices[i] - center).dot(axis))
                        };
                        angle(i).total_cmp(&angle(j))
                    });
                    let radius = indices
                        .iter()
                        .zip(indices.iter().cycle().skip(1))
                        .map(|(&i, &j)| {
                            let edge = (vertices[j] - vertices[i]).unit();
                            (center - vertices[i]).cross(edge).dot(normal).abs()
                        })
                        .fold(f32::INFINITY, f32::min);
                    let right = (vertices[indices[1]] - vertices[indices[0]]).unit();
                    faces.push(Face {
                        vertices: indices,
                        normal,
                        center,
                        right,
                        radius,
                    });
                }
            }
        }
        Self { vertices, faces }
    }

    fn result_face(&self, die: VisualDie) -> usize {
        match die.sides {
            0 => self.faces.iter().position(|f| f.normal.2 > 0.99).unwrap(),
            2 => self
                .faces
                .iter()
                .position(|f| f.normal.2 * if die.value == 1 { 1.0 } else { -1.0 } > 0.99)
                .unwrap(),
            _ => die.value.saturating_sub(1) as usize % self.faces.len(),
        }
    }

    fn label(&self, index: usize, die: VisualDie) -> Option<String> {
        match die.sides {
            0 => (self.faces[index].normal.2 > 0.99).then(|| die.value.to_string()),
            2 => {
                let normal = self.faces[index].normal.2;
                (normal.abs() > 0.99).then(|| if normal > 0.0 { "1".into() } else { "2".into() })
            }
            _ => Some(match die.markings {
                Markings::Standard => (index + 1).to_string(),
                Markings::Tens => format!("{index}0"),
                Markings::Units => index.to_string(),
            }),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &self,
        paint: &Painter,
        screen: Rect,
        die: VisualDie,
        i: usize,
        end: Pos2,
        scale: f32,
        time: f32,
        fade: f32,
    ) {
        let side = if i.is_multiple_of(2) { 1.0 } else { -1.0 };
        let settle = time.min(1.0);
        let travel = 1.0 - (1.0 - settle).powf(2.6);
        let start = Pos2::new(
            if side > 0.0 {
                screen.left() - scale
            } else {
                screen.right() + scale
            },
            (screen.bottom() - scale * (1.4 + (i % 4) as f32 * 0.8)).max(end.y),
        );
        let ground = start.lerp(end, travel);
        let bounce = [(0.0, 0.54, 2.15), (0.54, 0.81, 0.65), (0.81, 1.0, 0.21)]
            .into_iter()
            .find_map(|(a, b, height)| {
                (settle < b).then(|| {
                    let x = (settle - a) / (b - a);
                    height * 4.0 * x * (1.0 - x)
                })
            })
            .unwrap_or(0.0);
        let result = &self.faces[self.result_face(die)];
        let rest_up = if die.sides == 4 {
            result.normal * -1.0
        } else {
            result.normal
        };
        let rest_y = rest_up.cross(result.right);
        let spin = ((1.0 - settle).powf(1.35) * TAU * (2.1 + i as f32 * 0.21) * side).sin_cos();
        let twist = ((1.0 - settle).powi(2) * TAU * (0.7 + i as f32 * 0.13)).sin_cos();
        let axis = V(0.21 * side, 0.96, 0.25).unit();
        let turn = |p: V| {
            V(p.dot(result.right), p.dot(rest_y), p.dot(rest_up))
                .rotate(axis, spin)
                .rotate(V(0.0, 0.0, 1.0), twist)
        };
        let points: Vec<_> = self.vertices.iter().map(|&v| turn(v)).collect();
        let floor = points.iter().map(|v| v.2).fold(f32::INFINITY, f32::min);
        let project =
            |v: V| ground + vec2(v.0, CAMERA.2 * v.1 - CAMERA.1 * (v.2 + bounce - floor)) * scale;
        // A sombra fica no chão e perde intensidade na parte mais alta do salto.
        for layer in (0..6).rev() {
            let spread = 0.68 + bounce * 0.14 + layer as f32 * 0.08;
            let color = Color32::from_black_alpha((fade * 34.0 / (1.0 + bounce)) as u8);
            paint.add(Shape::ellipse_filled(
                ground + vec2(scale * 0.12, scale * 0.1),
                vec2(scale * spread, scale * spread * 0.45),
                color,
            ));
        }

        let dim = if die.kept {
            0.0
        } else {
            ((time - 0.85) * 4.0).clamp(0.0, 1.0)
        };
        let base = if matches!(die.markings, Markings::Tens) {
            Color32::from_rgb(35, 104, 126)
        } else {
            Color32::from_rgb(88, 53, 147)
        }
        .lerp_to_gamma(Color32::from_rgb(63, 65, 79), dim);
        let highlight = Color32::from_rgb(199, 178, 255);
        let ink = Color32::from_rgb(255, 235, 182).lerp_to_gamma(Color32::from_gray(177), dim);
        for (index, face) in self.faces.iter().enumerate() {
            let normal = turn(face.normal);
            if normal.dot(CAMERA) <= 0.015 {
                continue;
            }
            let light = normal.dot(LIGHT).max(0.0);
            let color = base.lerp_to_gamma(highlight, light * 0.52);
            let edge = color
                .lerp_to_gamma(Color32::BLACK, 0.29)
                .gamma_multiply(fade);
            let polygon: Vec<_> = face.vertices.iter().map(|&i| project(points[i])).collect();
            let mut mesh = Mesh::default();
            mesh.colored_vertex(project(turn(face.center)), color.gamma_multiply(fade));
            for (point, &vertex) in polygon.iter().zip(&face.vertices) {
                let shade = ((1.0 - points[vertex].dot(LIGHT)) * 0.15).clamp(0.02, 0.35);
                mesh.colored_vertex(
                    *point,
                    color
                        .lerp_to_gamma(Color32::BLACK, shade)
                        .gamma_multiply(fade),
                );
            }
            for n in 0..polygon.len() as u32 {
                mesh.add_triangle(0, n + 1, (n + 1) % polygon.len() as u32 + 1);
            }
            paint.add(Shape::mesh(mesh));
            paint.add(Shape::closed_line(polygon, Stroke::new(1.1, edge)));
            let write = |text: &str, center: V, right: V, size: f32| {
                draw_number(
                    paint,
                    text,
                    |x, y| {
                        let down = face.normal.cross(right);
                        project(turn(center + right * (x * size) + down * (y * size)))
                    },
                    size * scale * 0.11,
                    ink.gamma_multiply(fade),
                );
            };
            if die.sides == 4 {
                // O número lido no d4 é o do vértice que fica no alto.
                for &vertex in &face.vertices {
                    let number = self
                        .faces
                        .iter()
                        .position(|f| !f.vertices.contains(&vertex))
                        .unwrap()
                        + 1;
                    let up = (self.vertices[vertex] - face.center).unit();
                    let center = face.center + (self.vertices[vertex] - face.center) * 0.49;
                    write(
                        &number.to_string(),
                        center,
                        face.normal.cross(up),
                        face.radius * 0.78,
                    );
                }
            } else if let Some(label) = self.label(index, die) {
                let size = face.radius * (1.5 / (label.len() as f32 * 0.66).max(1.0));
                write(&label, face.center, face.right, size);
            }
        }
    }
}

// Algarismos traçados no próprio plano da face, inclusive enquanto o dado gira.
fn draw_number(
    paint: &Painter,
    text: &str,
    project: impl Fn(f32, f32) -> Pos2,
    width: f32,
    color: Color32,
) {
    let digits: &[&[(f32, f32)]] = &[
        &[
            (0.1, 0.0),
            (0.46, 0.0),
            (0.56, 0.15),
            (0.56, 0.85),
            (0.46, 1.0),
            (0.1, 1.0),
            (0.0, 0.85),
            (0.0, 0.15),
            (0.1, 0.0),
        ],
        &[(0.07, 0.22), (0.3, 0.0), (0.3, 1.0)],
        &[
            (0.0, 0.17),
            (0.13, 0.0),
            (0.43, 0.0),
            (0.56, 0.17),
            (0.56, 0.36),
            (0.0, 0.9),
            (0.0, 1.0),
            (0.56, 1.0),
        ],
        &[
            (0.0, 0.1),
            (0.13, 0.0),
            (0.44, 0.0),
            (0.56, 0.16),
            (0.56, 0.36),
            (0.43, 0.5),
            (0.18, 0.5),
            (0.43, 0.5),
            (0.56, 0.65),
            (0.56, 0.85),
            (0.44, 1.0),
            (0.13, 1.0),
            (0.0, 0.9),
        ],
        &[(0.41, 1.0), (0.41, 0.0), (0.0, 0.66), (0.58, 0.66)],
        &[
            (0.56, 0.0),
            (0.0, 0.0),
            (0.0, 0.46),
            (0.43, 0.46),
            (0.56, 0.62),
            (0.56, 0.85),
            (0.43, 1.0),
            (0.12, 1.0),
            (0.0, 0.9),
        ],
        &[
            (0.51, 0.08),
            (0.37, 0.0),
            (0.12, 0.04),
            (0.0, 0.24),
            (0.0, 0.85),
            (0.12, 1.0),
            (0.44, 1.0),
            (0.56, 0.85),
            (0.56, 0.62),
            (0.44, 0.47),
            (0.12, 0.47),
            (0.0, 0.62),
        ],
        &[(0.0, 0.0), (0.56, 0.0), (0.18, 1.0)],
        &[
            (0.13, 0.5),
            (0.0, 0.35),
            (0.0, 0.15),
            (0.12, 0.0),
            (0.44, 0.0),
            (0.56, 0.15),
            (0.56, 0.35),
            (0.43, 0.5),
            (0.13, 0.5),
            (0.0, 0.65),
            (0.0, 0.85),
            (0.12, 1.0),
            (0.44, 1.0),
            (0.56, 0.85),
            (0.56, 0.65),
            (0.43, 0.5),
        ],
        &[
            (0.56, 0.4),
            (0.43, 0.53),
            (0.12, 0.53),
            (0.0, 0.39),
            (0.0, 0.15),
            (0.12, 0.0),
            (0.43, 0.0),
            (0.56, 0.15),
            (0.56, 0.76),
            (0.44, 0.96),
            (0.19, 1.0),
            (0.05, 0.92),
        ],
    ];
    let left = -(text.len() as f32 * 0.76 - 0.20) * 0.5;
    for (index, digit) in text.bytes().enumerate() {
        let x_offset = left + index as f32 * 0.76;
        let points = digits[(digit - b'0') as usize]
            .iter()
            .map(|&(x, y)| project(x_offset + x, y - 0.5))
            .collect();
        paint.add(Shape::line(points, Stroke::new(width.max(0.7), color)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moonlight_core::dice::{Die, Mode};

    #[test]
    fn common_dice_have_a_distinct_landing_for_every_value() {
        for (sides, corners) in [(4, 3), (6, 4), (8, 3), (10, 4), (12, 5), (20, 3)] {
            let solid = Solid::new(sides);
            assert_eq!(solid.faces.len(), sides as usize, "d{sides}");
            for value in 1..=sides {
                let die = VisualDie {
                    sides,
                    value,
                    kept: true,
                    markings: Markings::Standard,
                };
                let index = solid.result_face(die);
                let face = &solid.faces[index];
                assert_eq!(face.vertices.len(), corners, "d{sides}");
                assert_eq!(solid.label(index, die), Some(value.to_string()));
                if sides == 4 {
                    assert_eq!(solid.vertices.len() - face.vertices.len(), 1);
                } else {
                    assert!(
                        solid
                            .faces
                            .iter()
                            .any(|f| f.normal.dot(face.normal) < -0.999),
                        "d{sides} deve repousar em uma face"
                    );
                }
            }
        }
    }

    #[test]
    fn overlay_uses_the_chat_values_and_expires_after_landing() {
        let ctx = egui::Context::default();
        let mut overlay = DiceOverlay::default();
        let roll = Roll {
            expr: "1d100+1d20+1d7".into(),
            mode: Mode::Advantage,
            terms: vec![
                RolledTerm::Dice {
                    negative: false,
                    sides: 100,
                    dice: vec![Die {
                        value: 100,
                        kept: true,
                    }],
                },
                RolledTerm::Dice {
                    negative: false,
                    sides: 20,
                    dice: vec![
                        Die {
                            value: 20,
                            kept: true,
                        },
                        Die {
                            value: 6,
                            kept: false,
                        },
                    ],
                },
                RolledTerm::Dice {
                    negative: false,
                    sides: 7,
                    dice: vec![Die {
                        value: 7,
                        kept: true,
                    }],
                },
            ],
            total: 127,
            label: None,
        };
        let settings = crate::settings::Settings::default();
        let tokens = Tokens::current(&ctx, &settings);
        let input = |time| egui::RawInput {
            time: Some(time),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 780.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input(0.0), |ui| {
            overlay.start(ui.ctx(), &roll, "Mestre", &Audience::GmOnly)
        });
        out.textures_delta.clear();
        let active = overlay.active.as_ref().unwrap();
        assert_eq!(active.heading, "Mestre · Rolagem secreta");
        let labels: Vec<_> = active
            .dice
            .iter()
            .map(|&die| {
                let solid = &overlay.solids[&die.sides];
                solid.label(solid.result_face(die), die).unwrap()
            })
            .collect();
        assert_eq!(labels, ["00", "0", "20", "6", "7"]);
        assert!(!active.dice[3].kept);
        let mut out = ctx.run_ui(input(2.0), |ui| overlay.show(ui.ctx(), &tokens));
        out.textures_delta.clear();
        assert!(
            out.shapes
                .iter()
                .any(|shape| matches!(shape.shape, Shape::Mesh(_)))
        );
        assert!(
            out.shapes.iter().any(
                |shape| matches!(&shape.shape, Shape::Text(text) if text.galley.text() == "127")
            )
        );
        let mut out = ctx.run_ui(input(5.0), |ui| overlay.show(ui.ctx(), &tokens));
        out.textures_delta.clear();
        assert!(
            !out.shapes
                .iter()
                .any(|shape| matches!(shape.shape, Shape::Mesh(_)))
        );
        assert!(overlay.active.is_none());
    }
}
