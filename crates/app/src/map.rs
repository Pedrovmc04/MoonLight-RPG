//! Desenho do mapa: câmera, pedaços da imagem, grade, névoa e tokens.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
};

use eframe::egui::{
    self, Align2, Color32, ColorImage, Context, CornerRadius, Painter, Pos2, Rect, Shape, Stroke,
    TextureFilter, TextureHandle, TextureId, TextureOptions, Vec2,
    epaint::{PathShape, RectShape},
    pos2, vec2,
};
use moonlight_core::{
    docs::ImageId,
    light::{BRIGHT, DIM, Light, Sheet as LightSheet, Wall, WallKind},
    scene::{
        self, AreaKind, Fog, Grid, GridKind, LifeView, Pt, SceneView, Shape as Drawn, TokenView,
        tile_rect,
    },
};

use crate::{
    design::{Tokens, on_color, strong},
    icons::{self, Icon},
};

/// Cor da névoa nos dois temas: escura, para nunca confundir com o mapa.
const FOG: Color32 = Color32::from_rgb(12, 14, 20);
/// Texturas criadas por quadro, para um mapa grande não travar a tela ao abrir.
const UPLOADS: usize = 3;
const ZOOM: std::ops::RangeInclusive<f32> = 0.02..=8.0;

pub fn point(p: Pt) -> Pos2 {
    pos2(p.x as f32, p.y as f32)
}

pub fn whole(p: Pos2) -> Pt {
    Pt::new(p.x.round() as i32, p.y.round() as i32)
}

pub fn rgb([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// Ponto do mapa no meio da tela.
    pub center: Pos2,
    pub zoom: f32,
}

impl Camera {
    pub fn fit(scene: &SceneView, area: Rect) -> Self {
        let size = vec2(scene.width as f32, scene.height as f32);
        let zoom = (area.width() / size.x).min(area.height() / size.y) * 0.96;
        Self {
            center: (size / 2.0).to_pos2(),
            zoom: zoom.clamp(*ZOOM.start(), *ZOOM.end()),
        }
    }

    pub fn to_screen(self, area: Rect, p: Pos2) -> Pos2 {
        area.center() + (p - self.center) * self.zoom
    }

    pub fn to_map(self, area: Rect, p: Pos2) -> Pos2 {
        self.center + (p - area.center()) / self.zoom
    }

    /// Aproxima mantendo no lugar o que está sob o ponteiro.
    pub fn zoom_at(&mut self, area: Rect, at: Pos2, factor: f32) {
        let fixed = self.to_map(area, at);
        self.zoom = (self.zoom * factor).clamp(*ZOOM.start(), *ZOOM.end());
        self.center = fixed - (at - area.center()) / self.zoom;
    }

    /// Não deixa o mapa sumir da tela.
    pub fn hold(&mut self, scene: &SceneView) {
        let end = pos2(scene.width as f32, scene.height as f32);
        self.center = self.center.clamp(Pos2::ZERO, end);
    }
}

/// O lugar da tela em que o mapa aparece.
#[derive(Clone, Copy)]
pub struct Lens<'a> {
    pub area: Rect,
    pub camera: Camera,
    pub painter: &'a Painter,
    pub t: &'a Tokens,
}

type Ready = (ImageId, u32, Option<ColorImage>);

/// A imagem da cena em pedaços, só na memória.
pub struct MapTiles {
    id: Option<ImageId>,
    ready: HashMap<u32, TextureHandle>,
    queue: VecDeque<(u32, ColorImage)>,
    pub failed: bool,
    tx: Sender<Ready>,
    rx: Receiver<Ready>,
}

impl Default for MapTiles {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            id: None,
            ready: HashMap::new(),
            queue: VecDeque::new(),
            failed: false,
            tx,
            rx,
        }
    }
}

impl MapTiles {
    /// Diz se a imagem mudou.
    pub fn turn_to(&mut self, id: Option<ImageId>) -> bool {
        let new = self.id != id;
        if new {
            self.id = id;
            self.ready.clear();
            self.queue.clear();
            self.failed = false;
        }
        new
    }

    /// O mestre tem o arquivo inteiro.
    pub fn whole(&mut self, ctx: &Context, id: ImageId, bytes: Option<Vec<u8>>) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let map = bytes.and_then(|b| scene::decode_map(&b).ok());
            let Some(map) = map else {
                let _ = tx.send((id, 0, None));
                ctx.request_repaint();
                return;
            };
            let (width, height) = map.dimensions();
            for index in 0.. {
                let Some([x0, y0, x1, y1]) = tile_rect(width, height, index) else {
                    break;
                };
                let mut rgb = Vec::with_capacity(((x1 - x0) * (y1 - y0) * 3) as usize);
                let row = width as usize * 3;
                for y in y0 as usize..y1 as usize {
                    let line = &map.as_raw()[y * row..(y + 1) * row];
                    rgb.extend_from_slice(&line[x0 as usize * 3..x1 as usize * 3]);
                }
                let size = [(x1 - x0) as usize, (y1 - y0) as usize];
                if tx
                    .send((id, index, Some(ColorImage::from_rgb(size, &rgb))))
                    .is_err()
                {
                    break;
                }
                ctx.request_repaint();
            }
        });
    }

    /// O jogador recebe pedaço por pedaço, já sem o que a névoa cobre.
    pub fn piece(&mut self, ctx: &Context, id: ImageId, index: u32, bytes: Arc<[u8]>) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let fits = scene::check_map(&bytes).is_ok_and(|(w, h)| w.max(h) <= scene::TILE);
            let tile = fits.then(|| image::load_from_memory(&bytes).ok()).flatten();
            let tile = tile.map(|tile| {
                let tile = tile.into_rgb8();
                let size = [tile.width() as usize, tile.height() as usize];
                ColorImage::from_rgb(size, &tile)
            });
            let _ = tx.send((id, index, tile));
            ctx.request_repaint();
        });
    }

    pub fn poll(&mut self, ctx: &Context) {
        while let Ok((id, index, tile)) = self.rx.try_recv() {
            if self.id != Some(id) {
                continue;
            }
            match tile {
                Some(tile) => {
                    self.queue.retain(|(i, _)| *i != index);
                    self.queue.push_back((index, tile));
                }
                None => self.failed = true,
            }
        }
        for _ in 0..UPLOADS {
            let Some((index, tile)) = self.queue.pop_front() else {
                break;
            };
            let options = TextureOptions::LINEAR.with_mipmap_mode(Some(TextureFilter::Linear));
            self.ready
                .insert(index, ctx.load_texture("mapa", tile, options));
        }
        if !self.queue.is_empty() {
            ctx.request_repaint();
        }
    }

    pub fn loading(&self, scene: &SceneView) -> bool {
        self.id.is_some() && !self.failed && self.ready.is_empty() && scene.fog.is_none()
    }
}

/// O que escurece o mapa: a névoa, o que só se lembra e a luz fraca.
pub fn shade(size: (u32, u32), fog: Option<&Fog>, light: Option<&LightSheet>) -> ColorImage {
    let (width, height, _) = Fog::new(size.0, size.1).size();
    let veil = |alpha| Color32::from_rgba_unmultiplied(FOG.r(), FOG.g(), FOG.b(), alpha);
    let (dim, remembered) = (veil(85), veil(170));
    let pixels = (0..width * height).map(|i| {
        let (x, y) = (i % width, i / width);
        if fog.is_some_and(|f| !f.is_open(x, y)) {
            return FOG;
        }
        match light.map(|l| l.level(x, y)) {
            None | Some(BRIGHT) => Color32::TRANSPARENT,
            Some(DIM) => dim,
            Some(_) => remembered,
        }
    });
    ColorImage::new([width as usize, height as usize], pixels.collect())
}

impl Lens<'_> {
    pub fn at(&self, p: Pos2) -> Pos2 {
        self.camera.to_screen(self.area, p)
    }

    fn place(&self, [x0, y0, x1, y1]: [f32; 4]) -> Rect {
        Rect::from_min_max(self.at(pos2(x0, y0)), self.at(pos2(x1, y1)))
    }

    fn scene_rect(&self, scene: &SceneView) -> Rect {
        self.place([0.0, 0.0, scene.width as f32, scene.height as f32])
    }

    pub fn map(&self, scene: &SceneView, tiles: &MapTiles) {
        let all = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        self.painter
            .rect_filled(self.scene_rect(scene), 0.0, self.t.surface);
        for (index, texture) in &tiles.ready {
            let Some(rect) = tile_rect(scene.width, scene.height, *index) else {
                continue;
            };
            let rect = self.place(rect.map(|v| v as f32));
            if rect.intersects(self.area) {
                self.painter.image(texture.id(), rect, all, Color32::WHITE);
            }
        }
        let edge = Stroke::new(1.0, self.t.border);
        self.painter
            .rect_stroke(self.scene_rect(scene), 0.0, edge, egui::StrokeKind::Outside);
    }

    pub fn shade(&self, scene: &SceneView, texture: TextureId, opacity: u8) {
        let (width, height, step) = Fog::new(scene.width, scene.height).size();
        let end = [scene.width, scene.height].map(|v| v as f32);
        let uv = pos2(
            end[0] / (width * step) as f32,
            end[1] / (height * step) as f32,
        );
        self.painter.image(
            texture,
            self.scene_rect(scene),
            Rect::from_min_max(Pos2::ZERO, uv),
            Color32::from_white_alpha(opacity),
        );
    }

    pub fn grid(&self, scene: &SceneView) {
        let grid = &scene.grid;
        let side = grid.side() as f32 * self.camera.zoom;
        // Fechada demais, a grade viraria uma mancha.
        if grid.kind == GridKind::None || side < 7.0 {
            return;
        }
        let area = self.scene_rect(scene).intersect(self.area);
        if !area.is_positive() {
            return;
        }
        let painter = self.painter.with_clip_rect(area);
        let ink = if scene.map.is_some() {
            Color32::from_black_alpha(95)
        } else {
            self.t.border
        };
        let stroke = Stroke::new(1.0, ink);
        if grid.kind == GridKind::Square {
            let origin = self.at(pos2(grid.dx as f32, grid.dy as f32));
            let lines = |from: f32, to: f32, origin: f32| {
                let first = ((from - origin) / side).ceil() as i64;
                let last = ((to - origin) / side).floor() as i64;
                (first..=last).map(move |n| origin + n as f32 * side)
            };
            for x in lines(area.left(), area.right(), origin.x) {
                painter.vline(x, area.y_range(), stroke);
            }
            for y in lines(area.top(), area.bottom(), origin.y) {
                painter.hline(area.x_range(), y, stroke);
            }
            return;
        }
        // Cada hexágono desenha três lados; os outros três são dos vizinhos.
        let radius = side / 3f32.sqrt();
        let turn = if grid.kind == GridKind::HexRows {
            30.0
        } else {
            0.0
        };
        let corner = |center: Pos2, n: i32| {
            let angle = (turn + 60.0 * n as f32).to_radians();
            center + vec2(angle.cos(), angle.sin()) * radius
        };
        let near = |p: Pos2| grid.cell_of(whole(self.camera.to_map(self.area, p)));
        let corners = [
            area.left_top(),
            area.right_top(),
            area.left_bottom(),
            area.right_bottom(),
        ]
        .map(near);
        let range = |f: fn(&(i32, i32)) -> i32| {
            let all = corners.iter().map(f);
            all.clone().min().unwrap_or(0) - 1..=all.max().unwrap_or(0) + 1
        };
        let around = area.expand(side);
        let mut shapes = Vec::new();
        for q in range(|c| c.0) {
            for r in range(|c| c.1) {
                let center = self.at(center_of(grid, q, r));
                if around.contains(center) {
                    let points = (0..4).map(|n| corner(center, n)).collect();
                    shapes.push(Shape::line(points, stroke));
                }
            }
        }
        painter.extend(shapes);
    }

    pub fn drawn(&self, grid: &Grid, shape: &Drawn, color: Color32, hidden: bool, chosen: bool) {
        let thick = if chosen { 4.0 } else { 2.5 };
        let stroke = Stroke::new(thick, color);
        let fill = color.gamma_multiply(0.22);
        match shape {
            Drawn::Free(points) => {
                let points = points.iter().map(|p| self.at(point(*p))).collect();
                self.painter.add(Shape::line(points, stroke));
            }
            Drawn::Text { at, text } => {
                let size = (grid.side() as f32 * 0.5 * self.camera.zoom).clamp(9.0, 72.0);
                let mut font = strong().resolve(&self.painter.ctx().global_style());
                font.size = size.round();
                let at = self.at(point(*at));
                let galley = self
                    .painter
                    .layout_no_wrap(text.clone(), font, on_color(color));
                let back = Align2::CENTER_CENTER
                    .anchor_size(at, galley.size())
                    .expand2(vec2(6.0, 2.0));
                self.painter.rect_filled(back, 4.0, color);
                if chosen {
                    let edge = Stroke::new(2.0, self.t.accent_text);
                    self.painter
                        .rect_stroke(back, 4.0, edge, egui::StrokeKind::Outside);
                }
                self.painter
                    .galley(back.min + vec2(6.0, 2.0), galley, Color32::WHITE);
            }
            Drawn::Area { kind, from, to } => {
                let (from, to) = (self.at(point(*from)), self.at(point(*to)));
                let way = to - from;
                let aside = way.rot90() / way.length().max(1.0);
                let polygon = |points: Vec<Pos2>| {
                    self.painter
                        .add(PathShape::convex_polygon(points, fill, stroke));
                };
                match kind {
                    AreaKind::Circle => {
                        self.painter.circle(from, way.length(), fill, stroke);
                    }
                    AreaKind::Cone => {
                        let half = aside * way.length() / 2.0;
                        polygon(vec![from, to + half, to - half]);
                    }
                    AreaKind::Line => {
                        let half = aside * grid.side() as f32 * self.camera.zoom / 2.0;
                        polygon(vec![from + half, to + half, to - half, from - half]);
                    }
                    AreaKind::Square => {
                        let side = way.x.abs().max(way.y.abs());
                        let corner = from + vec2(side * way.x.signum(), side * way.y.signum());
                        let rect = Rect::from_two_pos(from, corner);
                        self.painter
                            .rect(rect, 0.0, fill, stroke, egui::StrokeKind::Middle);
                    }
                }
            }
        }
        if hidden && let Some(at) = shape.anchors().first() {
            self.badge(self.at(point(*at)), Icon::Secret);
        }
    }

    /// Uma parede inteira, para o mestre.
    pub fn wall(&self, wall: &Wall, chosen: bool) {
        let ends = [self.at(point(wall.a)), self.at(point(wall.b))];
        let ink = match wall.kind {
            WallKind::Wall => Color32::from_rgb(255, 178, 64),
            WallKind::Window => Color32::from_rgb(110, 205, 255),
            WallKind::Door => Color32::from_rgb(222, 140, 255),
        };
        let thick = if chosen { 6.0 } else { 3.5 };
        let dark = Stroke::new(thick + 3.0, Color32::from_black_alpha(170));
        self.painter.line_segment(ends, dark);
        let stroke = Stroke::new(thick, ink);
        if wall.kind == WallKind::Wall {
            self.painter.line_segment(ends, stroke);
        } else {
            // Tracejada: dá para ver que não é parede mesmo sem a cor.
            let dashes = Shape::dashed_line(&ends, stroke, 8.0, 5.0);
            self.painter.extend(dashes);
        }
        for end in ends {
            self.painter.circle_filled(end, thick * 0.9, ink);
        }
    }

    /// Porta como todos veem: uma folha no vão, aberta ou fechada.
    pub fn door(&self, wall: &Wall, icon: Option<Icon>, hot: bool) {
        let (a, b) = (self.at(point(wall.a)), self.at(point(wall.b)));
        let way = b - a;
        let end = if wall.open {
            a + way.rot90() * 0.8 + way * 0.25
        } else {
            b
        };
        let wood = Color32::from_rgb(150, 98, 52);
        let thick = (way.length() * 0.12).clamp(3.0, 9.0);
        let dark = Stroke::new(thick + 3.0, Color32::from_black_alpha(200));
        self.painter.line_segment([a, end], dark);
        self.painter
            .line_segment([a, end], Stroke::new(thick, wood));
        if hot || icon.is_some() {
            self.badge(a + way / 2.0, icon.unwrap_or(Icon::Door));
        }
    }

    pub fn lamp(&self, grid: &Grid, light: &Light, chosen: bool) {
        let at = self.at(point(light.at));
        let long = |tenths: u16| f32::from(tenths) / 10.0 * grid.side() as f32 * self.camera.zoom;
        let ink = Color32::from_rgb(255, 214, 110);
        if light.on || chosen {
            for (reach, width) in [(light.glow.bright, 2.0), (light.glow.dim, 1.0)] {
                self.painter
                    .circle_stroke(at, long(reach), Stroke::new(width, ink));
            }
        }
        let (back, front) = if light.on {
            (ink, Color32::BLACK)
        } else {
            (self.t.raised, self.t.muted)
        };
        let edge = if chosen {
            Stroke::new(3.0, self.t.accent_text)
        } else {
            Stroke::new(1.5, Color32::from_black_alpha(190))
        };
        self.painter.circle(at, 12.0, back, edge);
        let rect = Rect::from_center_size(at, Vec2::splat(17.0));
        icons::paint(self.painter, rect, Icon::Lamp, front);
    }

    fn badge(&self, at: Pos2, icon: Icon) {
        self.painter.circle_filled(at, 9.0, self.t.raised);
        let rect = Rect::from_center_size(at, Vec2::splat(13.0));
        icons::paint(self.painter, rect, icon, self.t.text);
    }

    pub fn label(&self, at: Pos2, text: &str) {
        let font = strong().resolve(&self.painter.ctx().global_style());
        let galley = self
            .painter
            .layout_no_wrap(text.to_owned(), font, self.t.text);
        let rect = Align2::CENTER_BOTTOM
            .anchor_size(at - vec2(0.0, 10.0), galley.size())
            .expand2(vec2(8.0, 3.0));
        self.painter.rect_filled(rect, 6.0, self.t.raised);
        let edge = Stroke::new(1.0, self.t.border);
        self.painter
            .rect_stroke(rect, 6.0, edge, egui::StrokeKind::Inside);
        self.painter
            .galley(rect.min + vec2(8.0, 3.0), galley, self.t.text);
    }

    /// Nome acima do token, por cima dos vizinhos.
    pub fn name(&self, token: &TokenView, at: Pos2, side: f32) {
        if let Some(name) = &token.name {
            let radius = token.size.cells() * side * self.camera.zoom / 2.0;
            self.label(self.at(at) + vec2(0.0, 6.0 - radius), name);
        }
    }

    pub fn token(&self, token: &TokenView, at: Pos2, side: f32, look: TokenLook) {
        let t = self.t;
        let center = self.at(at);
        let radius = token.size.cells() * side * self.camera.zoom / 2.0 * 0.92;
        let rect = Rect::from_center_size(center, Vec2::splat(radius * 2.0));
        if !rect.expand(radius * 0.5 + 8.0).intersects(self.area) {
            return;
        }
        let painter = self.painter;
        let faded = if token.hidden { 0.5 } else { 1.0 };
        let color = rgb(token.look.color).gamma_multiply(faded);
        if look.turn {
            let glow = t.accent.gamma_multiply(0.45);
            painter.circle_filled(center, radius + (radius * 0.22).max(6.0), glow);
        }
        match look.picture {
            Some(texture) => {
                painter.circle_filled(center, radius, color);
                let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                let tint = Color32::WHITE.gamma_multiply(faded);
                let round = CornerRadius::same(radius.min(255.0) as u8);
                painter.add(RectShape::filled(rect, round, tint).with_texture(texture, whole));
            }
            None => {
                painter.circle_filled(center, radius, color);
                if radius > 6.0 {
                    let mut font = strong().resolve(&painter.ctx().global_style());
                    // De dois em dois, para o zoom não encher a memória de letras.
                    font.size = ((radius * 0.42).round() * 2.0).clamp(8.0, 120.0);
                    let ink = on_color(rgb(token.look.color));
                    let text = initials(token.name.as_deref());
                    painter.text(center, Align2::CENTER_CENTER, text, font, ink);
                }
            }
        }
        let ring = if look.selected {
            Stroke::new(3.0, t.accent_text)
        } else if token.player {
            Stroke::new((radius * 0.08).clamp(1.5, 3.0), Color32::WHITE)
        } else {
            Stroke::new(
                (radius * 0.08).clamp(1.0, 3.0),
                Color32::from_black_alpha(170),
            )
        };
        painter.circle_stroke(center, radius, ring);
        if let Some(part) = token.life.part() {
            if part == 0.0 && token.life != LifeView::Unknown {
                let d = radius * 0.6;
                let cross = Stroke::new((radius * 0.16).max(2.0), t.error);
                for (a, b) in [(vec2(d, d), vec2(-d, -d)), (vec2(d, -d), vec2(-d, d))] {
                    painter.line_segment([center + a, center + b], cross);
                }
            }
            if radius > 7.0 {
                let height = (radius * 0.18).clamp(4.0, 10.0);
                let bar = Rect::from_center_size(
                    pos2(center.x, rect.bottom() + height * 0.2),
                    vec2(radius * 1.7, height),
                );
                painter.rect_filled(bar.expand(1.0), height, Color32::from_black_alpha(210));
                let color = if part > 0.5 {
                    Color32::from_rgb(76, 175, 80)
                } else if part > 0.25 {
                    Color32::from_rgb(240, 170, 40)
                } else {
                    Color32::from_rgb(229, 72, 66)
                };
                let mut full = bar;
                full.max.x = bar.left() + bar.width() * part;
                painter.rect_filled(full, height, color);
            }
        }
        if !token.conditions.is_empty() && radius > 9.0 {
            let at = center + vec2(radius, -radius) * 0.72;
            let size = (radius * 0.3).clamp(8.0, 14.0);
            painter.circle(at, size, t.raised, Stroke::new(1.5, t.warn));
            let mut font = strong().resolve(&painter.ctx().global_style());
            font.size = (size * 1.2).round();
            let count = token.conditions.len().to_string();
            painter.text(at, Align2::CENTER_CENTER, count, font, t.text);
        }
        if token.hidden && radius > 9.0 {
            self.badge(center + vec2(-radius, -radius) * 0.72, Icon::Secret);
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TokenLook {
    pub picture: Option<TextureId>,
    pub selected: bool,
    pub turn: bool,
}

fn center_of(grid: &Grid, q: i32, r: i32) -> Pos2 {
    let side = grid.side() as f32;
    let radius = side / 3f32.sqrt();
    let (q, r) = (q as f32, r as f32);
    let at = if grid.kind == GridKind::HexRows {
        vec2((q + r / 2.0) * side, 1.5 * radius * r)
    } else {
        vec2(1.5 * radius * q, (r + q / 2.0) * side)
    };
    pos2(grid.dx as f32, grid.dy as f32) + at
}

/// Inicial, com o número do fim do nome: “Goblin 12” vira “G12”.
pub fn initials(name: Option<&str>) -> String {
    let Some(name) = name else {
        return "?".into();
    };
    let digits = name.len() - name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let mut text: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
    if digits > 0 && digits < name.len() && digits <= 3 {
        text.push_str(&name[name.len() - digits..]);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        let area = Rect::from_min_size(pos2(100.0, 50.0), vec2(800.0, 600.0));
        let mut camera = Camera {
            center: pos2(1000.0, 1000.0),
            zoom: 0.5,
        };
        let at = pos2(333.0, 444.0);
        let before = camera.to_map(area, at);
        camera.zoom_at(area, at, 3.0);
        assert!((camera.to_map(area, at) - before).length() < 0.01);
        assert!((camera.to_screen(area, before) - at).length() < 0.01);
    }

    #[test]
    fn initials_carry_the_number() {
        assert_eq!(initials(Some("Goblin 12")), "G12");
        assert_eq!(initials(Some("ágata")), "Á");
        assert_eq!(initials(Some("7")), "7");
        assert_eq!(initials(None), "?");
    }
}
