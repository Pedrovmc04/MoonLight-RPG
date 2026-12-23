//! Ícones de traço, desenhados em uma grade de 24 x 24.

use std::f32::consts::{PI, TAU};

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Alert,
    Area,
    Back,
    Book,
    Fit,
    Fog,
    FolderPlus,
    Pdf,
    Group,
    Pin,
    Pointer,
    Redo,
    Ruler,
    Swords,
    Text,
    Undo,
    Check,
    Close,
    ChevronDown,
    ChevronRight,
    Copy,
    Cards,
    Die,
    Door,
    Document,
    Enter,
    Eye,
    Image,
    Map,
    Moon,
    Lamp,
    Link,
    Lock,
    Macro,
    Music,
    Next,
    PanelLeft,
    PanelRight,
    Pause,
    Pencil,
    Play,
    Previous,
    People,
    Person,
    Plus,
    Minus,
    Secret,
    Send,
    Shield,
    Sliders,
    Star,
    Stop,
    Table,
    Trash,
    Volume,
    Wall,
    Whisper,
}

pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let scale = rect.width().min(rect.height()) / 24.0;
    let origin = rect.center() - vec2(12.0, 12.0) * scale;
    let at = |(x, y): (f32, f32)| origin + vec2(x, y) * scale;
    let stroke = Stroke::new(1.8 * scale, color);
    let open = |points: &[(f32, f32)]| {
        painter.add(Shape::line(
            points.iter().copied().map(at).collect(),
            stroke,
        ));
    };
    let closed = |points: &[(f32, f32)]| {
        painter.add(Shape::closed_line(
            points.iter().copied().map(at).collect(),
            stroke,
        ));
    };
    let ring = |c, r: f32| {
        painter.circle_stroke(at(c), r * scale, stroke);
    };
    let spot = |c| {
        painter.circle_filled(at(c), 1.3 * scale, color);
    };
    match icon {
        Icon::FolderPlus => {
            closed(&[
                (2., 5.),
                (9., 5.),
                (11.5, 7.5),
                (22., 7.5),
                (22., 20.),
                (2., 20.),
            ]);
            open(&[(8., 13.5), (16., 13.5)]);
            open(&[(12., 9.5), (12., 17.5)]);
        }
        Icon::Pdf => {
            open(&[(5., 9.), (5., 2.), (14., 2.), (19., 7.), (19., 9.)]);
            open(&[(14., 2.), (14., 7.), (19., 7.)]);
            open(&[(2., 20.), (2., 12.), (6., 12.), (6., 16.), (2., 16.)]);
            closed(&[
                (10., 12.),
                (13., 12.),
                (15., 14.),
                (15., 18.),
                (13., 20.),
                (10., 20.),
            ]);
            open(&[(18., 20.), (18., 12.), (23., 12.)]);
            open(&[(18., 16.), (22., 16.)]);
        }
        Icon::Alert => {
            closed(&[(12.0, 4.0), (21.0, 20.0), (3.0, 20.0)]);
            open(&[(12.0, 10.0), (12.0, 14.5)]);
            spot((12.0, 17.2));
        }
        Icon::Area => {
            closed(&[(5.0, 19.0), (12.0, 4.0), (20.0, 14.0)]);
            spot((5.0, 19.0));
        }
        Icon::Book => {
            closed(&[
                (12.0, 6.5),
                (8.0, 4.5),
                (3.0, 4.5),
                (3.0, 18.5),
                (8.0, 18.5),
                (12.0, 20.5),
                (16.0, 18.5),
                (21.0, 18.5),
                (21.0, 4.5),
                (16.0, 4.5),
            ]);
            open(&[(12.0, 6.5), (12.0, 20.5)]);
        }
        Icon::Fit => {
            open(&[(4.0, 9.0), (4.0, 4.0), (9.0, 4.0)]);
            open(&[(15.0, 4.0), (20.0, 4.0), (20.0, 9.0)]);
            open(&[(20.0, 15.0), (20.0, 20.0), (15.0, 20.0)]);
            open(&[(9.0, 20.0), (4.0, 20.0), (4.0, 15.0)]);
        }
        Icon::Fog => {
            for (y, from, to) in [
                (6.0, 7.0, 18.0),
                (10.0, 3.0, 20.0),
                (14.0, 5.0, 21.0),
                (18.0, 7.0, 16.0),
            ] {
                open(&[(from, y), (to, y)]);
            }
        }
        Icon::Group => {
            ring((7.5, 8.0), 3.5);
            ring((16.5, 8.0), 3.5);
            ring((12.0, 16.0), 3.5);
        }
        Icon::Pin => {
            ring((12.0, 12.0), 3.0);
            ring((12.0, 12.0), 8.5);
        }
        Icon::Pointer => closed(&[(6.0, 3.5), (18.5, 12.5), (12.7, 13.4), (9.5, 19.5)]),
        Icon::Undo | Icon::Redo => {
            let flip = |x: f32| if icon == Icon::Undo { x } else { 24.0 - x };
            open(&[(8.0, 4.5), (3.5, 9.0), (8.0, 13.5)].map(|(x, y)| (flip(x), y)));
            open(
                &[
                    (3.5, 9.0),
                    (15.0, 9.0),
                    (19.0, 11.0),
                    (20.5, 14.5),
                    (19.0, 18.0),
                    (15.0, 20.0),
                    (9.0, 20.0),
                ]
                .map(|(x, y)| (flip(x), y)),
            );
        }
        Icon::Ruler => {
            closed(&[(3.0, 16.0), (16.0, 3.0), (21.0, 8.0), (8.0, 21.0)]);
            for d in [0.0, 4.0, 8.0] {
                open(&[(7.0 + d, 12.0 - d), (9.4 + d, 14.4 - d)]);
            }
        }
        Icon::Swords => {
            open(&[(4.0, 4.0), (17.0, 17.0)]);
            open(&[(20.0, 4.0), (7.0, 17.0)]);
            open(&[(13.5, 18.5), (18.5, 13.5)]);
            open(&[(10.5, 18.5), (5.5, 13.5)]);
            open(&[(17.0, 17.0), (20.0, 20.0)]);
            open(&[(7.0, 17.0), (4.0, 20.0)]);
        }
        Icon::Text => {
            open(&[(5.0, 8.0), (5.0, 5.0), (19.0, 5.0), (19.0, 8.0)]);
            open(&[(12.0, 5.0), (12.0, 19.0)]);
            open(&[(9.0, 19.0), (15.0, 19.0)]);
        }
        Icon::Back => open(&[(15.0, 5.0), (8.0, 12.0), (15.0, 19.0)]),
        Icon::Check => open(&[(5.0, 12.5), (10.0, 17.5), (19.0, 7.0)]),
        Icon::Close => {
            open(&[(6.5, 6.5), (17.5, 17.5)]);
            open(&[(17.5, 6.5), (6.5, 17.5)]);
        }
        Icon::ChevronDown => open(&[(6.0, 9.0), (12.0, 15.0), (18.0, 9.0)]),
        Icon::ChevronRight => open(&[(9.0, 6.0), (15.0, 12.0), (9.0, 18.0)]),
        Icon::Copy => {
            closed(&[(8.0, 8.0), (20.0, 8.0), (20.0, 20.0), (8.0, 20.0)]);
            open(&[(4.0, 15.0), (4.0, 4.0), (15.0, 4.0)]);
        }
        Icon::Cards => {
            closed(&[(9.0, 3.5), (20.0, 3.5), (20.0, 17.0), (9.0, 17.0)]);
            open(&[
                (6.0, 7.0),
                (4.0, 7.0),
                (4.0, 20.5),
                (15.0, 20.5),
                (15.0, 19.5),
            ]);
        }
        Icon::Door => {
            closed(&[(6.0, 3.5), (18.0, 3.5), (18.0, 20.5), (6.0, 20.5)]);
            spot((14.8, 12.5));
        }
        Icon::Lamp => {
            closed(&[
                (12.0, 3.0),
                (16.5, 9.0),
                (17.0, 14.0),
                (14.5, 18.0),
                (9.5, 18.0),
                (7.0, 14.0),
                (8.5, 10.0),
                (10.5, 9.5),
            ]);
            open(&[(9.0, 21.0), (15.0, 21.0)]);
        }
        Icon::Lock => {
            closed(&[(5.5, 11.0), (18.5, 11.0), (18.5, 20.5), (5.5, 20.5)]);
            open(&[
                (8.0, 11.0),
                (8.0, 6.5),
                (10.0, 4.0),
                (14.0, 4.0),
                (16.0, 6.5),
                (16.0, 11.0),
            ]);
        }
        Icon::Macro => closed(&[
            (13.5, 2.5),
            (5.0, 13.5),
            (11.0, 13.5),
            (9.5, 21.5),
            (19.0, 10.0),
            (12.5, 10.0),
        ]),
        Icon::Music => {
            open(&[(9.0, 17.5), (9.0, 5.5), (19.0, 3.5), (19.0, 15.5)]);
            ring((6.5, 17.5), 2.5);
            ring((16.5, 15.5), 2.5);
        }
        Icon::Next | Icon::Previous => {
            let flip = |x: f32| if icon == Icon::Next { x } else { 24.0 - x };
            closed(&[(6.0, 5.0), (16.0, 12.0), (6.0, 19.0)].map(|(x, y)| (flip(x), y)));
            open(&[(18.5, 5.0), (18.5, 19.0)].map(|(x, y)| (flip(x), y)));
        }
        Icon::Pause => {
            closed(&[(6.0, 5.0), (9.5, 5.0), (9.5, 19.0), (6.0, 19.0)]);
            closed(&[(14.5, 5.0), (18.0, 5.0), (18.0, 19.0), (14.5, 19.0)]);
        }
        Icon::Play => closed(&[(7.0, 4.5), (19.0, 12.0), (7.0, 19.5)]),
        Icon::Stop => closed(&[(6.0, 6.0), (18.0, 6.0), (18.0, 18.0), (6.0, 18.0)]),
        Icon::Table => {
            closed(&[(3.5, 4.5), (20.5, 4.5), (20.5, 19.5), (3.5, 19.5)]);
            open(&[(8.5, 4.5), (8.5, 19.5)]);
            for y in [9.5, 14.5] {
                open(&[(3.5, y), (20.5, y)]);
            }
        }
        Icon::Volume => {
            closed(&[
                (3.5, 9.5),
                (7.0, 9.5),
                (12.0, 5.0),
                (12.0, 19.0),
                (7.0, 14.5),
                (3.5, 14.5),
            ]);
            open(&[(15.0, 9.0), (16.5, 12.0), (15.0, 15.0)]);
            open(&[(18.0, 6.5), (20.5, 12.0), (18.0, 17.5)]);
        }
        Icon::Wall => {
            closed(&[(3.5, 5.0), (20.5, 5.0), (20.5, 19.0), (3.5, 19.0)]);
            for y in [9.7, 14.3] {
                open(&[(3.5, y), (20.5, y)]);
            }
            for (x, y) in [(9.0, 5.0), (15.0, 9.7), (9.0, 14.3)] {
                open(&[(x, y), (x, y + 4.7)]);
            }
        }
        Icon::Die => {
            closed(&[
                (12.0, 3.0),
                (20.0, 7.5),
                (20.0, 16.5),
                (12.0, 21.0),
                (4.0, 16.5),
                (4.0, 7.5),
            ]);
            closed(&[(12.0, 7.5), (16.5, 15.0), (7.5, 15.0)]);
        }
        Icon::Document => {
            closed(&[
                (6.0, 3.0),
                (14.0, 3.0),
                (18.5, 7.5),
                (18.5, 21.0),
                (6.0, 21.0),
            ]);
            for y in [11.0, 14.5] {
                open(&[(9.0, y), (15.5, y)]);
            }
        }
        Icon::Enter => {
            open(&[(11.0, 4.0), (20.0, 4.0), (20.0, 20.0), (11.0, 20.0)]);
            open(&[(3.0, 12.0), (14.0, 12.0)]);
            open(&[(10.0, 8.0), (14.0, 12.0), (10.0, 16.0)]);
        }
        Icon::Eye => {
            closed(&EYE);
            ring((12.0, 12.0), 2.6);
        }
        Icon::Image => {
            closed(&[(3.0, 5.0), (21.0, 5.0), (21.0, 19.0), (3.0, 19.0)]);
            open(&[
                (4.0, 17.5),
                (9.5, 11.5),
                (13.5, 16.0),
                (16.0, 13.5),
                (20.0, 17.5),
            ]);
            ring((16.0, 9.0), 1.5);
        }
        Icon::Link => {
            open(&[
                (10.5, 7.0),
                (7.0, 7.0),
                (3.5, 9.5),
                (3.5, 14.5),
                (7.0, 17.0),
                (10.5, 17.0),
            ]);
            open(&[
                (13.5, 7.0),
                (17.0, 7.0),
                (20.5, 9.5),
                (20.5, 14.5),
                (17.0, 17.0),
                (13.5, 17.0),
            ]);
            open(&[(8.0, 12.0), (16.0, 12.0)]);
        }
        Icon::Map => {
            closed(&[
                (3.0, 6.0),
                (9.0, 4.0),
                (15.0, 6.0),
                (21.0, 4.0),
                (21.0, 18.0),
                (15.0, 20.0),
                (9.0, 18.0),
                (3.0, 20.0),
            ]);
            open(&[(9.0, 4.0), (9.0, 18.0)]);
            open(&[(15.0, 6.0), (15.0, 20.0)]);
        }
        Icon::Moon => closed(&crescent()),
        Icon::PanelLeft | Icon::PanelRight => {
            closed(&[(3.0, 5.0), (21.0, 5.0), (21.0, 19.0), (3.0, 19.0)]);
            let x = if icon == Icon::PanelLeft { 9.0 } else { 15.0 };
            open(&[(x, 5.0), (x, 19.0)]);
        }
        Icon::Pencil => {
            closed(&[
                (4.0, 20.0),
                (5.0, 15.5),
                (16.0, 4.5),
                (19.5, 8.0),
                (8.5, 19.0),
            ]);
            open(&[(13.5, 7.0), (17.0, 10.5)]);
        }
        Icon::People => {
            ring((9.0, 8.0), 3.5);
            open(&[
                (3.0, 20.0),
                (3.6, 16.2),
                (6.0, 14.5),
                (12.0, 14.5),
                (14.4, 16.2),
                (15.0, 20.0),
            ]);
            ring((17.0, 9.0), 2.5);
            open(&[(17.0, 14.0), (20.0, 15.4), (21.0, 19.0)]);
        }
        Icon::Person => {
            ring((12.0, 8.0), 4.0);
            open(&[
                (4.5, 20.5),
                (5.2, 16.8),
                (8.5, 14.8),
                (15.5, 14.8),
                (18.8, 16.8),
                (19.5, 20.5),
            ]);
        }
        Icon::Minus => open(&[(5.0, 12.0), (19.0, 12.0)]),
        Icon::Plus => {
            open(&[(12.0, 5.0), (12.0, 19.0)]);
            open(&[(5.0, 12.0), (19.0, 12.0)]);
        }
        Icon::Secret => {
            closed(&EYE);
            ring((12.0, 12.0), 2.6);
            open(&[(4.5, 19.5), (19.5, 4.5)]);
        }
        Icon::Send => {
            closed(&[(4.0, 4.0), (21.0, 12.0), (4.0, 20.0), (7.0, 12.0)]);
            open(&[(7.0, 12.0), (13.0, 12.0)]);
        }
        Icon::Shield => closed(&[
            (12.0, 3.0),
            (20.0, 6.0),
            (19.0, 14.0),
            (12.0, 21.0),
            (5.0, 14.0),
            (4.0, 6.0),
        ]),
        Icon::Sliders => {
            for (y, x) in [(7.0, 9.0), (17.0, 15.0)] {
                open(&[(3.0, y), (x - 2.6, y)]);
                open(&[(x + 2.6, y), (21.0, y)]);
                ring((x, y), 2.6);
            }
        }
        Icon::Star => {
            let points: Vec<_> = (0..10)
                .map(|i| {
                    let r = if i % 2 == 0 { 9.5 } else { 4.2 };
                    let a = i as f32 / 10.0 * TAU - PI / 2.0;
                    (12.0 + r * a.cos(), 12.5 + r * a.sin())
                })
                .collect();
            closed(&points);
        }
        Icon::Trash => {
            open(&[(4.0, 7.0), (20.0, 7.0)]);
            open(&[(9.0, 7.0), (9.0, 4.0), (15.0, 4.0), (15.0, 7.0)]);
            open(&[(6.0, 7.0), (7.0, 20.0), (17.0, 20.0), (18.0, 7.0)]);
        }
        Icon::Whisper => {
            closed(&[
                (4.0, 5.0),
                (20.0, 5.0),
                (20.0, 16.0),
                (12.0, 16.0),
                (8.0, 20.0),
                (8.0, 16.0),
                (4.0, 16.0),
            ]);
            for x in [8.5, 12.0, 15.5] {
                spot((x, 10.5));
            }
        }
    }
}

const EYE: [(f32, f32); 8] = [
    (2.5, 12.0),
    (7.0, 7.4),
    (12.0, 6.0),
    (17.0, 7.4),
    (21.5, 12.0),
    (17.0, 16.6),
    (12.0, 18.0),
    (7.0, 16.6),
];

/// Lua crescente: arco de fora e arco de dentro.
fn crescent() -> Vec<(f32, f32)> {
    let outer = (0..=20).map(|i| {
        let a = 5.2 - i as f32 / 20.0 * 4.35;
        (12.0 + 9.0 * a.cos(), 12.0 + 9.0 * a.sin())
    });
    let (start, end) = (
        (12.0 + 9.0 * 0.85f32.cos(), 12.0 + 9.0 * 0.85f32.sin()),
        (12.0 + 9.0 * 5.2f32.cos(), 12.0 + 9.0 * 5.2f32.sin()),
    );
    // Curva de Bézier que volta por dentro.
    let control = (8.0, 10.5);
    let inner = (1..14).map(move |i| {
        let t = i as f32 / 14.0;
        let u = 1.0 - t;
        let mix = |a: f32, b: f32, c: f32| u * u * a + 2.0 * u * t * b + t * t * c;
        (
            mix(start.0, control.0, end.0),
            mix(start.1, control.1, end.1),
        )
    });
    outer.chain(inner).collect()
}

/// Silhueta de cada dado, para reconhecer pelo formato e não só pelo número.
pub fn die_outline(sides: u32, center: Pos2, r: f32) -> Vec<Pos2> {
    let ring = |n: usize, turn: f32, r: f32| {
        (0..n)
            .map(|i| {
                let a = (i as f32 + turn) / n as f32 * TAU - PI / 2.0;
                center + vec2(a.cos(), a.sin()) * r
            })
            .collect::<Vec<_>>()
    };
    match sides {
        4 => ring(3, 0.0, r * 1.15)
            .into_iter()
            .map(|p| pos2(p.x, p.y + r * 0.1))
            .collect(),
        6 => ring(4, 0.5, r * 1.15),
        8 => ring(4, 0.0, r * 1.1),
        10 => [(0.0, -1.1), (1.0, 0.15), (0.0, 1.05), (-1.0, 0.15)]
            .map(|(x, y)| center + vec2(x, y) * r)
            .to_vec(),
        12 => ring(5, 0.0, r * 1.05),
        20 => ring(6, 0.0, r * 1.05),
        _ => ring(24, 0.0, r),
    }
}
