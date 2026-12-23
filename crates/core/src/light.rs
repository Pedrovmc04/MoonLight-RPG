//! Luz e visão: paredes, fontes de luz e o que um olho alcança. Só contas; quem decide o
//! que cada pessoa recebe é a mesa, no computador do mestre.
//!
//! O resultado é uma folha com um nível por quadradinho, do mesmo tamanho da névoa.

use std::hash::Hash;

use serde::{Deserialize, Serialize};

use crate::scene::{Fog, MAX_SIDE, Pt, SceneId, ids};

pub const MAX_WALLS: usize = 1500;
pub const MAX_LIGHTS: usize = 200;
/// Maior alcance de luz ou de visão, em décimos de casa.
pub const MAX_REACH: u16 = 2000;

/// Níveis da folha.
pub const DARK: u8 = 0;
pub const DIM: u8 = 1;
pub const BRIGHT: u8 = 2;

ids!(WallId, LightId);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum WallKind {
    #[default]
    Wall,
    /// Deixa ver, não deixa passar.
    Window,
    Door,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Wall {
    pub id: WallId,
    pub scene: SceneId,
    pub a: Pt,
    pub b: Pt,
    pub kind: WallKind,
    /// Só portas abrem.
    pub open: bool,
    /// Os jogadores não abrem.
    pub locked: bool,
    /// Porta que os jogadores não sabem que existe enquanto está fechada.
    pub secret: bool,
}

impl Wall {
    pub fn new(scene: SceneId, a: Pt, b: Pt, kind: WallKind, secret: bool) -> Self {
        Self {
            id: WallId::random(),
            scene,
            a,
            b,
            kind,
            open: false,
            locked: false,
            secret: secret && kind == WallKind::Door,
        }
    }

    pub fn fits(&self) -> bool {
        let near =
            |p: &Pt| p.x.unsigned_abs() <= 2 * MAX_SIDE && p.y.unsigned_abs() <= 2 * MAX_SIDE;
        let door = self.kind == WallKind::Door;
        self.a != self.b
            && near(&self.a)
            && near(&self.b)
            && (door || !(self.open || self.locked || self.secret))
    }

    pub fn stops_sight(&self) -> bool {
        match self.kind {
            WallKind::Wall => true,
            WallKind::Window => false,
            WallKind::Door => !self.open,
        }
    }

    pub fn stops_steps(&self) -> bool {
        self.kind != WallKind::Door || !self.open
    }

    /// Se ir direto de um ponto a outro atravessa esta parede.
    pub fn crosses(&self, from: Pt, to: Pt) -> bool {
        meet((xy(from), xy(to)), (xy(self.a), xy(self.b))).is_some()
    }

    /// Distância de um ponto até ela, em pontos do mapa.
    pub fn distance(&self, at: Pt) -> f64 {
        away((xy(self.a), xy(self.b)), xy(at))
    }

    /// Parte deste trecho coberta pelo traço a–b, na ordem das pontas originais.
    /// Uma quina em comum ou um cruzamento não substitui nada.
    pub fn overlap(&self, a: Pt, b: Pt) -> Option<(Pt, Pt)> {
        let vector = |p: Pt, q: Pt| {
            (
                i64::from(q.x) - i64::from(p.x),
                i64::from(q.y) - i64::from(p.y),
            )
        };
        let (dx, dy) = vector(self.a, self.b);
        let along = |p| {
            let (x, y) = vector(self.a, p);
            dx * x + dy * y
        };
        let (lo, hi) = if along(a) <= along(b) { (a, b) } else { (b, a) };
        let end = along(self.b);
        if along(hi) <= 0 || along(lo) >= end || along(lo) == along(hi) {
            return None;
        }

        // Em diagonais, encaixar no mapa arredonda cada coordenada para um
        // inteiro. Use a reta mais longa como referência para esse arredondamento.
        let on_line = |p, q, r| {
            let (x, y) = vector(p, q);
            let (u, v) = vector(p, r);
            2 * (x * v - y * u).abs() < x.abs() + y.abs()
        };
        let (p, q, r, s) = if along(hi) - along(lo) > end {
            (lo, hi, self.a, self.b)
        } else {
            (self.a, self.b, lo, hi)
        };
        if !on_line(p, q, r) || !on_line(p, q, s) {
            return None;
        }
        Some((
            if along(lo) <= 0 { self.a } else { lo },
            if along(hi) >= end { self.b } else { hi },
        ))
    }
}

/// Alcance de uma luz, em décimos de casa a partir do centro.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Glow {
    pub bright: u16,
    /// Onde a luz fraca termina. Conta também a parte clara.
    pub dim: u16,
}

impl Glow {
    pub fn fits(&self) -> bool {
        self.bright <= self.dim && (1..=MAX_REACH).contains(&self.dim)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Light {
    pub id: LightId,
    pub scene: SceneId,
    pub at: Pt,
    pub glow: Glow,
    pub on: bool,
}

/// Como um token enxerga. Os alcances são em décimos de casa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Sight {
    pub blind: bool,
    /// Zero: até onde houver luz.
    pub range: u16,
    /// Até onde vê sem luz nenhuma.
    pub dark: u16,
}

impl Sight {
    pub fn fits(&self) -> bool {
        self.range <= MAX_REACH && self.dark <= MAX_REACH
    }
}

/// Luz da cena sem contar as fontes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Ambient {
    #[default]
    Bright,
    Dim,
    Dark,
}

impl Ambient {
    fn level(self) -> u8 {
        match self {
            Self::Bright => BRIGHT,
            Self::Dim => DIM,
            Self::Dark => DARK,
        }
    }
}

type P = (f64, f64);
type Seg = (P, P);

fn xy(p: Pt) -> P {
    (f64::from(p.x), f64::from(p.y))
}

/// Onde dois trechos se cruzam, contando as pontas.
fn meet((a, b): Seg, (c, d): Seg) -> Option<P> {
    let (r, s) = ((b.0 - a.0, b.1 - a.1), (d.0 - c.0, d.1 - c.1));
    let cross = r.0 * s.1 - r.1 * s.0;
    if cross.abs() < 1e-9 {
        return None;
    }
    let q = (c.0 - a.0, c.1 - a.1);
    let t = (q.0 * s.1 - q.1 * s.0) / cross;
    let u = (q.0 * r.1 - q.1 * r.0) / cross;
    let inside = |v: f64| (-1e-9..=1.0 + 1e-9).contains(&v);
    (inside(t) && inside(u)).then_some((a.0 + t * r.0, a.1 + t * r.1))
}

fn away((a, b): Seg, p: P) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = (dx * dx + dy * dy).max(1e-9);
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / length).clamp(0.0, 1.0);
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

/// O que barra a vista em uma cena, com os cantos já achados.
#[derive(Debug, Default)]
pub struct Barriers {
    segs: Vec<Seg>,
    corners: Vec<P>,
}

impl Barriers {
    pub fn new<'a>(walls: impl Iterator<Item = &'a Wall>) -> Self {
        let segs: Vec<Seg> = walls
            .filter(|w| w.stops_sight())
            .map(|w| (xy(w.a), xy(w.b)))
            .collect();
        let mut corners: Vec<P> = segs.iter().flat_map(|(a, b)| [*a, *b]).collect();
        for (i, one) in segs.iter().enumerate() {
            corners.extend(segs[i + 1..].iter().filter_map(|other| meet(*one, *other)));
        }
        corners.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        corners.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6);
        Self { segs, corners }
    }

    /// Contorno do que se alcança a partir de um ponto, dentro de um quadrado.
    fn outline(&self, eye: P, reach: f64) -> Vec<P> {
        let near = |p: &P| (p.0 - eye.0).abs() <= reach && (p.1 - eye.1).abs() <= reach;
        // Uma parede bem embaixo do olho não tampa nada: é quem está no vão da porta.
        let mut segs: Vec<Seg> = self
            .segs
            .iter()
            .filter(|s| (0.5..=reach).contains(&away(**s, eye)))
            .map(|(a, b)| ((a.0 - eye.0, a.1 - eye.1), (b.0 - eye.0, b.1 - eye.1)))
            .collect();
        let r = reach;
        let square = [(-r, -r), (r, -r), (r, r), (-r, r)];
        segs.extend((0..4).map(|i| (square[i], square[(i + 1) % 4])));
        let corners = self.corners.iter().filter(|p| near(p));
        let corners = corners.map(|p| (p.0 - eye.0, p.1 - eye.1)).chain(square);
        let mut angles: Vec<f64> = corners
            .flat_map(|p| {
                let angle = p.1.atan2(p.0);
                [angle - 1e-5, angle, angle + 1e-5]
            })
            .collect();
        angles.sort_by(f64::total_cmp);
        angles.dedup();
        angles
            .into_iter()
            .map(|angle| {
                let (dy, dx) = angle.sin_cos();
                let mut best = f64::MAX;
                for (a, b) in &segs {
                    let s = (b.0 - a.0, b.1 - a.1);
                    let cross = dx * s.1 - dy * s.0;
                    if cross.abs() < 1e-12 {
                        continue;
                    }
                    let t = (a.0 * s.1 - a.1 * s.0) / cross;
                    let u = (a.0 * dy - a.1 * dx) / cross;
                    if t > 0.0 && t < best && (-1e-9..=1.0 + 1e-9).contains(&u) {
                        best = t;
                    }
                }
                let t = if best == f64::MAX { 0.0 } else { best };
                (eye.0 + dx * t, eye.1 + dy * t)
            })
            .collect()
    }
}

/// Uma folha de níveis do tamanho da névoa de uma cena.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sheet {
    width: u32,
    height: u32,
    step: u32,
    levels: Vec<u8>,
}

impl Sheet {
    fn new(scene: (u32, u32), level: u8) -> Self {
        let (width, height, step) = Fog::new(scene.0, scene.1).size();
        Self {
            width,
            height,
            step,
            levels: vec![level; width as usize * height as usize],
        }
    }

    pub fn size(&self) -> (u32, u32, u32) {
        (self.width, self.height, self.step)
    }

    pub fn level(&self, x: u32, y: u32) -> u8 {
        self.levels[y as usize * self.width as usize + x as usize]
    }

    pub fn at(&self, p: Pt) -> u8 {
        let cell = |v: i32, max: u32| {
            let v = u32::try_from(v).ok()? / self.step;
            Some(v.min(max.saturating_sub(1)))
        };
        cell(p.x, self.width)
            .zip(cell(p.y, self.height))
            .map_or(DARK, |(x, y)| self.level(x, y))
    }

    /// Visita os quadradinhos dentro de um contorno e a até `reach` do centro.
    fn inside(
        &mut self,
        shape: &[P],
        eye: P,
        reach: f64,
        mut visit: impl FnMut(&mut u8, usize, f64),
    ) {
        let step = f64::from(self.step);
        let mut rows: Vec<Vec<f64>> = vec![Vec::new(); self.height as usize];
        let row = |y: f64| (y / step - 0.5).ceil().clamp(0.0, f64::from(self.height)) as usize;
        for (i, a) in shape.iter().enumerate() {
            let b = shape[(i + 1) % shape.len()];
            let (low, high) = if a.1 <= b.1 { (*a, b) } else { (b, *a) };
            for (y, cuts) in rows
                .iter_mut()
                .enumerate()
                .take(row(high.1))
                .skip(row(low.1))
            {
                let at = (y as f64 + 0.5) * step;
                cuts.push(low.0 + (at - low.1) * (high.0 - low.0) / (high.1 - low.1));
            }
        }
        let column = |x: f64| (x / step - 0.5).ceil().clamp(0.0, f64::from(self.width)) as usize;
        for (y, mut cuts) in rows.into_iter().enumerate() {
            cuts.sort_by(f64::total_cmp);
            let dy = (y as f64 + 0.5) * step - eye.1;
            for pair in cuts.chunks_exact(2) {
                for x in column(pair[0])..column(pair[1]) {
                    let far = ((x as f64 + 0.5) * step - eye.0).hypot(dy);
                    if far <= reach {
                        let i = y * self.width as usize + x;
                        visit(&mut self.levels[i], i, far);
                    }
                }
            }
        }
    }

    /// Apaga o que a névoa cobre.
    pub fn cover(&mut self, fog: &Fog) {
        for y in 0..self.height {
            for x in 0..self.width {
                if !fog.is_open(x, y) {
                    self.levels[y as usize * self.width as usize + x as usize] = DARK;
                }
            }
        }
    }

    /// Trechos seguidos do mesmo nível: tamanho e, nos dois últimos bits, o nível.
    pub fn runs(&self) -> Vec<u32> {
        let same = self.levels.chunk_by(|a, b| a == b);
        same.map(|r| (r.len() as u32) << 2 | u32::from(r[0]))
            .collect()
    }

    pub fn from_runs(scene: (u32, u32), runs: &[u32]) -> Option<Self> {
        if ![scene.0, scene.1]
            .iter()
            .all(|s| (1..=MAX_SIDE).contains(s))
        {
            return None;
        }
        let mut sheet = Self::new(scene, DARK);
        let total: u64 = runs.iter().map(|r| u64::from(r >> 2)).sum();
        if total != sheet.levels.len() as u64 || runs.iter().any(|r| r & 3 > 2) {
            return None;
        }
        let mut at = 0;
        for run in runs {
            let end = at + (run >> 2) as usize;
            sheet.levels[at..end].fill((run & 3) as u8);
            at = end;
        }
        Some(sheet)
    }
}

/// Uma luz com os alcances já em pontos do mapa.
#[derive(Debug, Clone, Copy)]
pub struct Lamp {
    pub at: Pt,
    pub bright: f64,
    pub dim: f64,
}

/// Alguém olhando, com os alcances já em pontos do mapa.
#[derive(Debug, Clone, Copy)]
pub struct Eye {
    pub at: Pt,
    pub range: Option<f64>,
    pub dark: f64,
    /// O espaço que ocupa: esse ele percebe até no escuro.
    pub touch: f64,
}

/// Quanta luz chega a cada lugar da cena.
pub fn lit(scene: (u32, u32), ambient: Ambient, walls: &Barriers, lamps: &[Lamp]) -> Sheet {
    let mut sheet = Sheet::new(scene, ambient.level());
    if ambient == Ambient::Bright {
        return sheet;
    }
    for lamp in lamps {
        let shape = walls.outline(xy(lamp.at), lamp.dim);
        sheet.inside(&shape, xy(lamp.at), lamp.dim, |level, _, far| {
            *level = (*level).max(if far <= lamp.bright { BRIGHT } else { DIM });
        });
    }
    sheet
}

/// O que estes olhos veem agora.
pub fn seen(scene: (u32, u32), light: &Sheet, walls: &Barriers, eyes: &[Eye]) -> Sheet {
    let mut sheet = Sheet::new(scene, DARK);
    let whole = f64::from(scene.0).hypot(f64::from(scene.1));
    for eye in eyes {
        let reach = eye.range.unwrap_or(whole).max(eye.dark).max(eye.touch);
        let shape = walls.outline(xy(eye.at), reach);
        sheet.inside(&shape, xy(eye.at), reach, |level, i, far| {
            let mut here = if eye.range.is_none_or(|r| far <= r) {
                light.levels[i]
            } else {
                DARK
            };
            if far <= eye.dark.max(eye.touch) {
                here = here.max(DIM);
            }
            *level = (*level).max(here);
        });
    }
    sheet
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: (u32, u32) = (1000, 1000);

    fn wall(a: (i32, i32), b: (i32, i32), kind: WallKind) -> Wall {
        Wall::new(
            SceneId(1),
            Pt::new(a.0, a.1),
            Pt::new(b.0, b.1),
            kind,
            false,
        )
    }

    #[test]
    fn overlap_accepts_rounded_points_on_a_slope_but_not_a_parallel_wall() {
        let slope = wall((0, 0), (300, 100), WallKind::Wall);
        let a = Pt::new(10, 3);
        let b = Pt::new(290, 97);
        assert_eq!(slope.overlap(b, a), Some((a, b)));
        assert_eq!(slope.overlap(Pt::new(0, 1), Pt::new(300, 101)), None);
        assert_eq!(slope.overlap(slope.b, Pt::new(600, 200)), None);
        assert_eq!(slope.overlap(Pt::new(0, 100), Pt::new(300, 0)), None);
    }

    /// Duas salas separadas por uma parede com uma porta no meio.
    fn rooms(kind: WallKind, open: bool) -> Barriers {
        let mut door = wall((500, 450), (500, 550), kind);
        door.open = open;
        Barriers::new(
            [
                wall((500, 0), (500, 450), WallKind::Wall),
                door,
                wall((500, 550), (500, 1000), WallKind::Wall),
            ]
            .iter(),
        )
    }

    fn eye(x: i32, y: i32) -> Eye {
        Eye {
            at: Pt::new(x, y),
            range: None,
            dark: 0.0,
            touch: 20.0,
        }
    }

    #[test]
    fn walls_doors_and_windows() {
        let day = lit(SCENE, Ambient::Bright, &Barriers::default(), &[]);
        let look = |walls: &Barriers, x, y| {
            let sheet = seen(SCENE, &day, walls, &[eye(250, 500)]);
            sheet.at(Pt::new(x, y))
        };
        let shut = rooms(WallKind::Door, false);
        assert_eq!(look(&shut, 100, 900), BRIGHT);
        assert_eq!(look(&shut, 750, 500), DARK);
        for through in [rooms(WallKind::Door, true), rooms(WallKind::Window, false)] {
            assert_eq!(look(&through, 750, 500), BRIGHT, "pelo vão");
            assert_eq!(look(&through, 600, 900), DARK, "fora do ângulo do vão");
        }
    }

    #[test]
    fn light_dark_sight_and_range() {
        let walls = rooms(WallKind::Door, true);
        let lamp = Lamp {
            at: Pt::new(750, 500),
            bright: 60.0,
            dim: 120.0,
        };
        let night = lit(SCENE, Ambient::Dark, &walls, &[lamp]);
        let see = |eye: Eye| seen(SCENE, &night, &walls, &[eye]);
        let plain = see(eye(250, 500));
        let at = |s: &Sheet, x, y| s.at(Pt::new(x, y));
        assert_eq!(at(&plain, 750, 500), BRIGHT, "a tocha ao longe");
        assert_eq!(at(&plain, 660, 500), DIM);
        assert_eq!(at(&plain, 350, 500), DARK, "o escuro no meio do caminho");
        assert_eq!(at(&plain, 250, 510), DIM, "onde pisa");
        let mut keen = eye(250, 500);
        keen.dark = 150.0;
        assert_eq!(at(&see(keen), 350, 500), DIM);
        assert_eq!(at(&see(keen), 450, 500), DARK);
        keen.range = Some(200.0);
        assert_eq!(at(&see(keen), 750, 500), DARK, "longe demais para ele");
    }

    #[test]
    fn a_closed_room_has_no_cracks() {
        // Cantos encostados, cantos cruzados e olho em vários lugares.
        for over in [0, 15] {
            let (a, b) = (300, 700);
            let walls = Barriers::new(
                [
                    wall((a - over, a), (b + over, a), WallKind::Wall),
                    wall((b, a - over), (b, b + over), WallKind::Wall),
                    wall((b + over, b), (a - over, b), WallKind::Wall),
                    wall((a, b + over), (a, a - over), WallKind::Wall),
                ]
                .iter(),
            );
            let day = lit(SCENE, Ambient::Bright, &walls, &[]);
            for (x, y) in [(500, 500), (310, 310), (690, 400), (333, 689), (301, 500)] {
                let sheet = seen(SCENE, &day, &walls, &[eye(x, y)]);
                let (w, h, step) = sheet.size();
                for cy in 0..h {
                    for cx in 0..w {
                        let (px, py) =
                            ((cx * step + step / 2) as i32, (cy * step + step / 2) as i32);
                        let out = |v| v < a - 3 || v > b + 3;
                        if out(px) || out(py) {
                            assert_eq!(sheet.level(cx, cy), DARK, "vazou em {px},{py} de {x},{y}");
                        } else if (a + 5..b - 5).contains(&px) && (a + 5..b - 5).contains(&py) {
                            assert_eq!(sheet.level(cx, cy), BRIGHT, "buraco em {px},{py}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn runs_round_trip_and_bad_ones_are_refused() {
        let walls = rooms(WallKind::Door, true);
        let day = lit(SCENE, Ambient::Dim, &walls, &[]);
        let sheet = seen(SCENE, &day, &walls, &[eye(250, 500)]);
        let runs = sheet.runs();
        assert_eq!(Sheet::from_runs(SCENE, &runs), Some(sheet));
        assert!(Sheet::from_runs((900, 1000), &runs).is_none());
        assert!(Sheet::from_runs(SCENE, &[u32::MAX]).is_none());
        assert!(Sheet::from_runs((0, 5), &[]).is_none());
    }
}
