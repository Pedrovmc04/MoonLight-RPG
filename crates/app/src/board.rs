//! A Cena principal: o que esta pessoa vê do tabuleiro e o que faz nele.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Color32, Context as Egui, CursorIcon, Key, KeyboardShortcut, Modifiers, PointerButton,
    Pos2, Rect, Response, Sense, Stroke, TextureHandle, Ui, WidgetInfo, pos2, vec2,
};
use moonlight_core::{
    docs::ImageId,
    model::{Action, Person},
    net::HostSession,
    scene::{
        AreaKind, BoardUpdate, CombatView, Fog, FogShape, Grid, GridKind, MarkId, MarkView, Pt,
        SceneId, SceneView, Shape, TokenId, TokenView, measure,
    },
    sheet::SheetId,
    srd::srd,
    table::{GmError, SceneList, Table},
};

use crate::{
    board_ui::{Forms, Paint, SIDE_PANEL},
    design::{Tokens, space},
    dock::Tab,
    images::{Images, State},
    map::{Camera, Lens, MapTiles, TokenLook, fog_texture, point, rgb, whole},
    sheets::Sheets,
};

const PING_TIME: Duration = Duration::from_millis(2500);
const GLIDE_TIME: f32 = 0.16;
/// Depois disso, um movimento sem resposta volta para o lugar.
const PATIENCE: Duration = Duration::from_secs(4);

/// Monstro arrastado da biblioteca.
pub struct Dragged(pub u16);

pub enum Ask {
    Act(Action),
    Open(Tab),
    /// Abre ao lado do mapa.
    Beside(Tab),
    Notice(String),
    Good(String),
}

pub struct Context<'a> {
    /// Só existe no computador do mestre.
    pub host: Option<&'a HostSession>,
    pub people: &'a [Person],
    pub sheets: &'a Sheets,
    pub connected: bool,
}

impl Context<'_> {
    /// Faz algo na mesa. Erros viram aviso; no jogador, não faz nada.
    pub fn gm<T>(
        &self,
        out: &mut Vec<Ask>,
        work: impl FnOnce(&mut Table) -> Result<T, GmError>,
    ) -> Option<T> {
        match self.host?.table(work) {
            Ok(done) => Some(done),
            Err(e) => {
                out.push(Ask::Notice(e.to_string()));
                None
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tool {
    #[default]
    Select,
    Ruler,
    Area(AreaKind),
    Draw,
    Text,
    Ping,
    Fog(Brush),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Brush {
    Round,
    Rect,
    Circle,
    Polygon,
}

enum Drag {
    Pan,
    /// De onde o ponteiro saiu e onde está, no mapa.
    Tokens {
        from: Pos2,
        to: Pos2,
    },
    Box {
        from: Pos2,
        to: Pos2,
    },
    Area {
        from: Pt,
        to: Pt,
    },
    Stroke(Vec<Pt>),
}

/// O que estava sob o ponteiro quando o menu abriu.
#[derive(Clone, Copy, Default)]
pub struct Spot {
    pub at: Pt,
    pub token: Option<TokenId>,
    pub mark: Option<MarkId>,
}

#[derive(Default)]
pub struct Board {
    pub scene: Option<SceneView>,
    fog: Option<Fog>,
    fog_picture: Option<TextureHandle>,
    pub tokens: BTreeMap<TokenId, TokenView>,
    pub marks: BTreeMap<MarkId, MarkView>,
    pub combat: Option<CombatView>,
    /// Só do mestre.
    pub list: SceneList,
    pub images: Images,
    tiles: MapTiles,
    /// Imagem de mapa que o mestre ainda precisa ler do arquivo.
    unread: Option<ImageId>,
    camera: Option<Camera>,
    cameras: HashMap<SceneId, Camera>,
    pub selected: BTreeSet<TokenId>,
    pub mark: Option<MarkId>,
    pub tool: Tool,
    drag: Option<Drag>,
    /// Pontos já marcados pela régua ou pelo polígono da névoa.
    path: Vec<Pt>,
    pings: Vec<(Pt, String, Instant)>,
    /// Tokens que acabaram de mudar de lugar, para deslizarem até lá.
    gliding: HashMap<TokenId, (Pos2, Instant)>,
    /// Movimentos enviados e ainda sem resposta.
    sent: HashMap<TokenId, (Pt, Instant)>,
    pub spot: Spot,
    pub paint: Paint,
    pub forms: Forms,
    /// Onde o mapa apareceu no último quadro.
    area: Option<Rect>,
}

impl Board {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Aplica o que chegou. Devolve o próprio token que acabou de ganhar a vez.
    pub fn received(&mut self, update: BoardUpdate) -> Option<TokenId> {
        if let Some(scene) = update.scene {
            let id = |s: &Option<SceneView>| s.as_ref().map(|s| s.id);
            if id(&scene) != id(&self.scene) {
                if let (Some(old), Some(camera)) = (id(&self.scene), self.camera.take()) {
                    self.cameras.insert(old, camera);
                }
                self.camera = id(&scene).and_then(|s| self.cameras.get(&s).copied());
                self.tokens.clear();
                self.marks.clear();
                self.selected.clear();
                self.gliding.clear();
                self.sent.clear();
                self.path.clear();
                (self.mark, self.drag) = (None, None);
            }
            let resized = |s: &Option<SceneView>| s.as_ref().map(|s| (s.width, s.height));
            if resized(&scene) != resized(&self.scene) && id(&scene) == id(&self.scene) {
                self.camera = None;
            }
            let map = scene.as_ref().and_then(|s| s.map);
            if self.tiles.turn_to(map) {
                self.unread = map;
            }
            self.fog = scene
                .as_ref()
                .and_then(|s| Fog::from_runs(s.width, s.height, s.fog.as_ref()?));
            self.fog_picture = None;
            self.scene = scene;
        }
        let now = Instant::now();
        for token in update.tokens {
            self.sent.remove(&token.id);
            if let Some(old) = self.tokens.get(&token.id)
                && old.at != token.at
            {
                self.gliding.insert(token.id, (point(old.at), now));
            }
            self.tokens.insert(token.id, token);
        }
        for id in update.tokens_gone {
            self.tokens.remove(&id);
            self.selected.remove(&id);
        }
        self.marks
            .extend(update.marks.into_iter().map(|m| (m.id, m)));
        for id in update.marks_gone {
            self.marks.remove(&id);
            self.mark = self.mark.filter(|m| *m != id);
        }
        let before = self.combat.as_ref().and_then(|c| c.turn);
        self.combat = update.combat.unwrap_or_else(|| self.combat.take());
        let turn = self.combat.as_ref()?.turn?;
        let own = self.tokens.get(&turn)?.mine;
        (own && before != Some(turn)).then_some(turn)
    }

    pub fn tile(&mut self, ctx: &Egui, map: ImageId, index: u32, bytes: Arc<[u8]>) {
        // O mestre lê a imagem do próprio arquivo.
        self.unread = None;
        self.tiles.piece(ctx, map, index, bytes);
    }

    pub fn pinged(&mut self, at: Pt, name: String) {
        self.pings.push((at, name, Instant::now()));
    }

    pub fn poll(&mut self, ctx: &Egui, host: Option<&HostSession>) {
        if let (Some(id), Some(host)) = (self.unread, host) {
            self.unread = None;
            let bytes = host.table(|t| t.image(id)).ok().flatten();
            self.tiles.whole(ctx, id, bytes);
        }
        self.tiles.poll(ctx);
        self.images.poll(ctx);
    }

    pub fn token_name(&self, id: TokenId) -> &str {
        let token = self.tokens.get(&id);
        token.and_then(|t| t.name.as_deref()).unwrap_or("Criatura")
    }

    /// Ponto do mapa no meio da tela, para pôr coisas novas.
    pub fn middle(&self) -> Pt {
        let Some(scene) = &self.scene else {
            return Pt::default();
        };
        let middle = pos2(scene.width as f32, scene.height as f32) / 2.0;
        whole(self.camera.map_or(middle, |c| c.center))
    }

    pub fn look_at_token(&mut self, id: TokenId) {
        if let (Some(token), Some(camera)) = (self.tokens.get(&id), &mut self.camera) {
            camera.center = point(token.at);
            // De muito longe, o token seria só um ponto.
            let side = self.scene.as_ref().map_or(70.0, |s| s.grid.side() as f32);
            camera.zoom = camera.zoom.max((36.0 / side).min(1.0));
            // O painel do token cobre a direita: ele aparece no que sobra.
            let covered = self
                .area
                .map_or(0.0, |a| SIDE_PANEL.min((a.width() - SIDE_PANEL).max(0.0)));
            camera.center.x += covered / 2.0 / camera.zoom;
            self.selected = BTreeSet::from([id]);
        }
    }

    pub fn fit(&mut self) {
        self.camera = None;
    }

    /// Abre uma ferramenta do mestre sem tapar o mapa, se couber.
    pub fn beside(&self, tab: Tab) -> Ask {
        if self.area.is_some_and(|a| a.width() >= 760.0) {
            Ask::Beside(tab)
        } else {
            Ask::Open(tab)
        }
    }

    pub fn turn_to(&mut self, tool: Tool) {
        self.tool = tool;
        self.path.clear();
        self.drag = None;
        self.mark = None;
    }

    /// Tokens dentro da área desenhada.
    pub fn inside(&self, shape: &Shape) -> Vec<TokenId> {
        let Some(scene) = &self.scene else {
            return Vec::new();
        };
        let tokens = self.tokens.values();
        tokens
            .filter(|t| shape.covers(&scene.grid, t.at))
            .map(|t| t.id)
            .collect()
    }

    /// Onde um token aparece neste quadro.
    fn shown_at(&self, token: &TokenView, now: Instant) -> Pos2 {
        if let Some((to, _)) = self.sent.get(&token.id) {
            return point(*to);
        }
        let end = point(token.at);
        self.gliding.get(&token.id).map_or(end, |(from, since)| {
            let part = (now - *since).as_secs_f32() / GLIDE_TIME;
            from.lerp(end, 1.0 - (1.0 - part.min(1.0)).powi(3))
        })
    }

    fn token_under(&self, at: Pos2) -> Option<TokenId> {
        let side = self.scene.as_ref()?.grid.side() as f32;
        // Os menores ficam por cima, como no desenho.
        let hit = self.in_order().into_iter().rev().find(|t| {
            let reach = t.size.cells() * side / 2.0;
            point(t.at).distance(at) <= reach
        });
        hit.map(|t| t.id)
    }

    fn in_order(&self) -> Vec<&TokenView> {
        let mut all: Vec<_> = self.tokens.values().collect();
        all.sort_by(|a, b| b.size.cells().total_cmp(&a.size.cells()));
        all
    }

    fn mark_under(&self, at: Pos2, slack: f32) -> Option<MarkId> {
        let grid = self.scene.as_ref()?.grid;
        let near = |m: &&MarkView| match &m.shape {
            Shape::Free(points) => points
                .windows(2)
                .any(|p| to_segment(at, point(p[0]), point(p[1])) <= slack),
            Shape::Text { at: center, text } => {
                let height = grid.side() as f32 * 0.4;
                let width = height * 0.4 * text.chars().count() as f32;
                let gap = at - point(*center);
                gap.x.abs() <= width.max(slack) && gap.y.abs() <= height.max(slack)
            }
            area => area.covers(&grid, whole(at)),
        };
        self.marks.values().rev().find(near).map(|m| m.id)
    }

    #[cfg(test)]
    pub fn on_screen(&self, p: Pt) -> Option<Pos2> {
        Some(self.camera?.to_screen(self.area?, point(p)))
    }

    #[cfg(test)]
    pub fn revealed(&self, p: Pt) -> bool {
        self.fog.as_ref().is_some_and(|f| f.shows(p))
    }

    pub fn show_map(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let Some(scene) = self.scene.clone() else {
            return;
        };
        let area = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(area, Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::labeled(egui::Role::Canvas, true, "Mapa da cena"));
        self.area = Some(area);
        let mut camera = self.camera.unwrap_or_else(|| Camera::fit(&scene, area));
        self.steer(ui, &response, area, &mut camera);
        camera.hold(&scene);
        self.camera = Some(camera);
        let pointer = response.hover_pos().or(response.interact_pointer_pos());
        // Quem sai da janela no meio de um arrasto continua arrastando.
        let held = response.dragged() || response.drag_stopped();
        let last = ui.input(|i| i.pointer.interact_pos()).filter(|_| held);
        let pointer = pointer.or(last);
        let pointer = pointer.map(|p| camera.to_map(area, p));
        self.keys(ui, &response, &scene, cx, out);
        self.work(ui, &response, &scene, camera, area, pointer, cx, out);
        if let Some(dropped) = response.dnd_release_payload::<Dragged>()
            && let (Some(at), Some(monster)) = (pointer, srd().monsters.get(usize::from(dropped.0)))
        {
            let (id, seeds) = (scene.id, [monster.seed(1)]);
            cx.gm(out, |t| t.add_tokens(id, &seeds, whole(at), true));
        }

        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0.0, t.bg);
        let lens = Lens {
            area,
            camera,
            painter: &painter,
            t,
        };
        self.draw(ui, &lens, &scene, pointer, cx.host.is_some());
        if self.tiles.loading(&scene) {
            lens.painter.text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                "Abrindo o mapa…",
                egui::TextStyle::Body.resolve(ui.style()),
                t.muted,
            );
        }
        let hovered = pointer
            .filter(|_| response.hovered() && self.drag.is_none())
            .and_then(|p| self.token_under(p));
        if let Some(token) = hovered.and_then(|id| self.tokens.get(&id)) {
            response
                .clone()
                .on_hover_ui_at_pointer(|ui| crate::board_ui::token_card(ui, t, token));
        }
        response.context_menu(|ui| self.menu(ui, t, cx, out));
    }

    fn steer(&mut self, ui: &Ui, response: &Response, area: Rect, camera: &mut Camera) {
        if let Some(at) = response.hover_pos() {
            let factor = ui.input(|i| i.zoom_delta() * (i.smooth_scroll_delta().y * 0.0035).exp());
            if factor != 1.0 {
                camera.zoom_at(area, at, factor);
            }
        }
        let pan = matches!(self.drag, Some(Drag::Pan))
            || response.dragged_by(PointerButton::Middle)
            || response.dragged_by(PointerButton::Secondary);
        if pan {
            camera.center -= response.drag_delta() / camera.zoom;
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
    }

    pub fn zoom(&mut self, factor: f32) {
        if let (Some(camera), Some(area)) = (&mut self.camera, self.area) {
            camera.zoom_at(area, area.center(), factor);
        }
    }

    fn keys(
        &mut self,
        ui: &Ui,
        response: &Response,
        scene: &SceneView,
        cx: &Context,
        out: &mut Vec<Ask>,
    ) {
        if response.clicked() || response.drag_started() {
            response.request_focus();
        }
        let ctx = ui.ctx();
        // Escrevendo em um campo, as teclas são do campo.
        if ctx.text_edit_focused() || egui::Popup::is_any_open(ctx) {
            return;
        }
        let shortcut = |modifiers, key| {
            ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(modifiers, key)))
        };
        if cx.host.is_some() {
            let again = shortcut(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                || shortcut(Modifiers::COMMAND, Key::Y);
            if again {
                cx.gm(out, |t| t.redo());
            } else if shortcut(Modifiers::COMMAND, Key::Z) {
                cx.gm(out, |t| t.undo());
            }
        }
        if !response.has_focus() {
            return;
        }
        ctx.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                    ..Default::default()
                },
            );
        });
        let pressed = |key| ctx.input(|i| i.key_pressed(key));
        if pressed(Key::Escape) {
            if self.tool == Tool::Select {
                self.selected.clear();
            }
            self.turn_to(Tool::Select);
        }
        if pressed(Key::Delete) {
            if let Some(mark) = self.mark.take() {
                out.push(Ask::Act(Action::RemoveMark(mark)));
            } else if cx.host.is_some() && !self.selected.is_empty() {
                self.forms.removing = self.selected.iter().copied().collect();
            }
        }
        if pressed(Key::Plus) || pressed(Key::Equals) {
            self.zoom(1.25);
        }
        if pressed(Key::Minus) {
            self.zoom(0.8);
        }
        let step = [
            (Key::ArrowLeft, (-1, 0)),
            (Key::ArrowRight, (1, 0)),
            (Key::ArrowUp, (0, -1)),
            (Key::ArrowDown, (0, 1)),
        ];
        for (key, (dx, dy)) in step {
            if pressed(key) {
                let side = scene.grid.side();
                let to = |at: Pt| {
                    Pt::new(
                        at.x + (f64::from(dx) * side) as i32,
                        at.y + (f64::from(dy) * side) as i32,
                    )
                };
                self.send_moves(scene, to, cx, out);
            }
        }
    }

    /// Leva os tokens escolhidos que são de quem mexe.
    fn send_moves(
        &mut self,
        scene: &SceneView,
        to: impl Fn(Pt) -> Pt,
        cx: &Context,
        out: &mut Vec<Ask>,
    ) {
        let now = Instant::now();
        let mut moves = Vec::new();
        for id in &self.selected {
            let Some(token) = self.tokens.get(id).filter(|t| t.mine) else {
                continue;
            };
            let end = to(token.at);
            let end = Pt::new(
                end.x.clamp(0, scene.width as i32),
                end.y.clamp(0, scene.height as i32),
            );
            if scene.grid.snap(end, token.size) != token.at {
                moves.push((*id, end));
                self.sent
                    .insert(*id, (scene.grid.snap(end, token.size), now));
            }
        }
        if moves.is_empty() {
            return;
        }
        if cx.host.is_some() {
            if cx.gm(out, |t| t.move_tokens(&moves)).is_none() {
                self.sent.clear();
            }
            return;
        }
        for (token, to) in moves {
            out.push(Ask::Act(Action::MoveToken { token, to }));
        }
    }

    /// O mestre recusou algo: o que estava otimista volta.
    pub fn rejected(&mut self) {
        self.sent.clear();
    }

    #[allow(clippy::too_many_arguments)]
    fn work(
        &mut self,
        ui: &Ui,
        response: &Response,
        scene: &SceneView,
        camera: Camera,
        area: Rect,
        pointer: Option<Pos2>,
        cx: &Context,
        out: &mut Vec<Ask>,
    ) {
        let Some(at) = pointer else {
            return;
        };
        let slack = 7.0 / camera.zoom;
        if ui.input(|i| i.pointer.secondary_pressed()) && response.hovered() {
            self.spot = Spot {
                at: whole(at),
                token: self.token_under(at),
                mark: self.mark_under(at, slack),
            };
            if self.tool == Tool::Ruler || matches!(self.tool, Tool::Fog(_)) {
                self.path.clear();
            }
        }
        let main = PointerButton::Primary;
        // O arrasto só começa depois de alguns pontos: a origem é onde o botão desceu.
        let origin = ui.input(|i| i.pointer.press_origin());
        let origin = origin.map_or(at, |p| camera.to_map(area, p));
        let shift = ui.input(|i| i.modifiers.shift);
        let grid = scene.grid;
        if response.drag_started_by(main) {
            self.drag = Some(match self.tool {
                Tool::Select => match self.token_under(origin) {
                    Some(id) if self.tokens[&id].mine => {
                        if !self.selected.contains(&id) {
                            self.choose(id, shift);
                        }
                        Drag::Tokens {
                            from: origin,
                            to: at,
                        }
                    }
                    _ if shift => Drag::Box {
                        from: origin,
                        to: at,
                    },
                    _ => Drag::Pan,
                },
                Tool::Area(_) => Drag::Area {
                    from: half_snap(&grid, whole(origin)),
                    to: whole(at),
                },
                Tool::Draw | Tool::Fog(Brush::Round) => Drag::Stroke(vec![whole(origin)]),
                Tool::Fog(Brush::Rect | Brush::Circle) => Drag::Area {
                    from: whole(origin),
                    to: whole(at),
                },
                Tool::Ruler => {
                    if self.path.is_empty() {
                        self.path.push(self.on_cell(&grid, origin));
                    }
                    Drag::Stroke(Vec::new())
                }
                _ => Drag::Pan,
            });
        }
        let whole_cells = |from: Pt, to: Pos2| {
            // Áreas crescem de casa em casa.
            let way = to - point(from);
            let side = grid.side() as f32;
            let cells = (way.length() / side).round().max(1.0);
            whole(point(from) + way.normalized() * cells * side)
        };
        if response.dragged_by(main) || response.drag_stopped_by(main) {
            match &mut self.drag {
                Some(Drag::Tokens { to, .. } | Drag::Box { to, .. }) => *to = at,
                Some(Drag::Area { from, to }) => {
                    *to = if matches!(self.tool, Tool::Area(_)) {
                        whole_cells(*from, at)
                    } else {
                        whole(at)
                    };
                }
                Some(Drag::Stroke(points)) if self.tool != Tool::Ruler => {
                    let far = points
                        .last()
                        .is_none_or(|p| point(*p).distance(at) * camera.zoom > 4.0);
                    if far && points.len() < moonlight_core::scene::MAX_POINTS {
                        points.push(whole(at));
                    }
                }
                _ => {}
            }
        }
        if response.drag_stopped_by(main)
            && let Some(drag) = self.drag.take()
        {
            self.finish(drag, scene, at, cx, out);
        }
        if !response.clicked_by(main) {
            if response.double_clicked() {
                self.path.clear();
            }
            return;
        }
        match self.tool {
            Tool::Select => match self.token_under(at) {
                Some(id) => {
                    if response.double_clicked() {
                        self.open_token(id, cx, out);
                    } else {
                        self.choose(id, shift);
                        self.mark = None;
                    }
                }
                None => {
                    if !shift {
                        self.selected.clear();
                    }
                    self.mark = self.mark_under(at, slack);
                }
            },
            Tool::Ruler => {
                if response.double_clicked() {
                    self.path.clear();
                } else {
                    let at = self.on_cell(&grid, at);
                    self.path.push(at);
                }
            }
            Tool::Ping => out.push(Ask::Act(Action::Ping(whole(at)))),
            Tool::Text => self.forms.text = Some((whole(at), String::new())),
            Tool::Fog(Brush::Round) => {
                self.finish(Drag::Stroke(vec![whole(at)]), scene, at, cx, out);
            }
            Tool::Fog(Brush::Polygon) => {
                let closes = self.path.len() >= 3
                    && (response.double_clicked()
                        || point(self.path[0]).distance(at) * camera.zoom < 12.0);
                if closes {
                    let shape = FogShape::Polygon(std::mem::take(&mut self.path));
                    self.cover(scene, &shape, cx, out);
                } else {
                    self.path.push(whole(at));
                }
            }
            _ => {}
        }
    }

    fn on_cell(&self, grid: &Grid, at: Pos2) -> Pt {
        match grid.kind {
            GridKind::None => whole(at),
            _ => grid.center(grid.cell_of(whole(at))),
        }
    }

    fn choose(&mut self, id: TokenId, add: bool) {
        if !add {
            self.selected.clear();
            self.selected.insert(id);
        } else if !self.selected.remove(&id) {
            self.selected.insert(id);
        }
    }

    fn cover(&self, scene: &SceneView, shape: &FogShape, cx: &Context, out: &mut Vec<Ask>) {
        if self.fog.is_none() {
            out.push(Ask::Notice(
                "A névoa está desligada nesta cena. Ligue antes de pintar.".into(),
            ));
            return;
        }
        let (id, open) = (scene.id, self.paint.reveal);
        cx.gm(out, |t| t.paint_fog(id, shape, open));
    }

    fn finish(
        &mut self,
        drag: Drag,
        scene: &SceneView,
        at: Pos2,
        cx: &Context,
        out: &mut Vec<Ask>,
    ) {
        match (drag, self.tool) {
            (Drag::Tokens { from, to }, _) => {
                let moved = to - from;
                let shift = |p: Pt| whole(point(p) + moved);
                self.send_moves(scene, shift, cx, out);
            }
            (Drag::Box { from, to }, _) => {
                let area = Rect::from_two_pos(from, to);
                let inside = self.tokens.values().filter(|t| area.contains(point(t.at)));
                self.selected.extend(inside.map(|t| t.id));
            }
            (Drag::Area { from, to }, Tool::Area(kind)) if from != to => {
                self.add_mark(Shape::Area { kind, from, to }, out);
            }
            (Drag::Area { from, to }, Tool::Fog(Brush::Rect)) => {
                self.cover(scene, &FogShape::Rect(from, to), cx, out);
            }
            (Drag::Area { from, to }, Tool::Fog(Brush::Circle)) => {
                let radius = from.distance(to).round() as u32;
                let center = from;
                self.cover(scene, &FogShape::Circle { center, radius }, cx, out);
            }
            (Drag::Stroke(points), Tool::Fog(_)) => {
                let radius = self.brush_radius(scene).round() as u32;
                self.cover(scene, &FogShape::Brush { points, radius }, cx, out);
            }
            (Drag::Stroke(points), Tool::Draw) if points.len() >= 2 => {
                self.add_mark(Shape::Free(points), out);
            }
            (Drag::Stroke(_), Tool::Ruler) => {
                let end = self.on_cell(&scene.grid, at);
                self.path.push(end);
            }
            _ => {}
        }
    }

    pub fn add_mark(&self, shape: Shape, out: &mut Vec<Ask>) {
        out.push(Ask::Act(Action::AddMark {
            shape,
            color: self.paint.color,
            hidden: self.paint.secret,
        }));
    }

    fn brush_radius(&self, scene: &SceneView) -> f32 {
        self.paint.brush * scene.grid.side() as f32 / 2.0
    }

    /// Ficha, descrição do monstro ou edição, o que existir primeiro.
    pub fn open_token(&mut self, id: TokenId, cx: &Context, out: &mut Vec<Ask>) {
        if let Some(sheet) = self.tokens.get(&id).and_then(|t| t.sheet) {
            out.push(Ask::Open(Tab::Sheet(sheet)));
        } else if let Some(tab) = self.monster_tab(id, cx) {
            out.push(Ask::Open(tab));
        } else if cx.host.is_some() {
            self.forms.editing = Some(id);
            self.selected = BTreeSet::from([id]);
        }
    }

    pub fn monster_tab(&self, id: TokenId, cx: &Context) -> Option<Tab> {
        let monster = cx.host?.table(|t| t.find_token(id)?.monster.clone())?;
        let at = srd().monsters.iter().position(|m| m.id == monster)?;
        Some(Tab::Monster(at as u16))
    }

    pub fn sheet_tokens(&self, sheet: SheetId) -> bool {
        self.tokens.values().any(|t| t.sheet == Some(sheet))
    }

    fn draw(&mut self, ui: &Ui, lens: &Lens, scene: &SceneView, pointer: Option<Pos2>, gm: bool) {
        let ctx = ui.ctx();
        let now = Instant::now();
        let t = lens.t;
        lens.map(scene, &self.tiles);
        lens.grid(scene);
        if let Some(fog) = &self.fog {
            let picture = self
                .fog_picture
                .get_or_insert_with(|| fog_texture(ctx, fog));
            // O mestre continua vendo o que está coberto.
            lens.fog(scene, fog, picture.id(), if gm { 165 } else { 255 });
        }
        for mark in self.marks.values() {
            let chosen = self.mark == Some(mark.id);
            lens.drawn(
                &scene.grid,
                &mark.shape,
                rgb(mark.color),
                mark.hidden,
                chosen,
            );
            if chosen && let Shape::Area { from, to, .. } = &mark.shape {
                self.measure_area(lens, scene, &mark.shape, *from, *to);
            }
        }
        let calm = ui.style().animation_time == 0.0;
        self.gliding
            .retain(|_, (_, since)| !calm && now - *since < Duration::from_secs_f32(GLIDE_TIME));
        self.sent.retain(|_, (_, since)| now - *since < PATIENCE);
        if !self.gliding.is_empty() {
            ctx.request_repaint();
        } else if !self.sent.is_empty() {
            ctx.request_repaint_after(PATIENCE);
        }
        let side = scene.grid.side() as f32;
        let turn = self.combat.as_ref().and_then(|c| c.turn);
        let moving = match &self.drag {
            Some(Drag::Tokens { from, to }) => Some(*to - *from),
            _ => None,
        };
        let order: Vec<TokenView> = self.in_order().into_iter().cloned().collect();
        for token in &order {
            let selected = self.selected.contains(&token.id);
            let picture = token.look.image.and_then(|id| match self.images.get(id) {
                State::Ready(texture) => Some(texture.id()),
                _ => None,
            });
            let look = TokenLook {
                picture,
                selected,
                turn: turn == Some(token.id),
            };
            let at = self.shown_at(token, now);
            lens.token(token, at, side, look);
            if let Some(moved) = moving.filter(|_| selected && token.mine) {
                let to = at + moved;
                let end = scene.grid.snap(whole(to), token.size);
                let ink = Stroke::new(2.5, t.accent_text);
                lens.painter
                    .line_segment([lens.at(at), lens.at(point(end))], ink);
                lens.painter.circle_stroke(
                    lens.at(point(end)),
                    token.size.cells() * side * lens.camera.zoom / 2.0,
                    ink,
                );
                lens.token(token, to, side, look);
                let cells = scene.grid.steps(token.at, end);
                lens.label(lens.at(point(end)), &scene.scale.show(cells));
            }
        }
        if moving.is_none() {
            for token in order.iter().filter(|t| self.selected.contains(&t.id)) {
                lens.name(token, self.shown_at(token, now), side);
            }
        }
        self.draw_work(lens, scene, pointer);
        self.pings.retain(|(_, _, since)| now - *since < PING_TIME);
        for (at, name, since) in &self.pings {
            let part = (now - *since).as_secs_f32() / PING_TIME.as_secs_f32();
            let center = lens.at(point(*at));
            let ink = t.accent.gamma_multiply(1.0 - part);
            for n in 0..3 {
                let wave = if calm {
                    n as f32 / 3.0
                } else {
                    (part * 3.0 + n as f32 / 3.0).fract()
                };
                lens.painter
                    .circle_stroke(center, 8.0 + wave * 42.0, Stroke::new(4.0, ink));
            }
            lens.label(center - vec2(0.0, space::M), name);
        }
        if !self.pings.is_empty() {
            if calm {
                ctx.request_repaint_after(PING_TIME);
            } else {
                ctx.request_repaint();
            }
        }
    }

    fn measure_area(&self, lens: &Lens, scene: &SceneView, shape: &Shape, from: Pt, to: Pt) {
        let cells = from.distance(to) / scene.grid.side();
        let size = scene.scale.show(cells.round().max(1.0));
        let text = match self.inside(shape).len() {
            0 => size,
            1 => format!("{size}, 1 criatura"),
            n => format!("{size}, {n} criaturas"),
        };
        lens.label(lens.at(point(to)), &text);
    }

    /// O que está sendo feito agora: medida, área, traço ou névoa.
    fn draw_work(&self, lens: &Lens, scene: &SceneView, pointer: Option<Pos2>) {
        let ink = rgb(self.paint.color);
        let t = lens.t;
        let edge = Stroke::new(2.5, t.accent_text);
        let line = |points: Vec<Pos2>| {
            // Contorno escuro para ler sobre qualquer mapa.
            let dark = Stroke::new(5.0, Color32::from_black_alpha(130));
            lens.painter.line(points.clone(), dark);
            lens.painter.line(points, edge);
        };
        match (&self.drag, self.tool) {
            (Some(Drag::Box { from, to }), _) => {
                let rect = Rect::from_two_pos(lens.at(*from), lens.at(*to));
                let fill = t.accent_text.gamma_multiply(0.15);
                lens.painter
                    .rect(rect, 0.0, fill, edge, egui::StrokeKind::Inside);
            }
            (Some(Drag::Area { from, to }), Tool::Area(kind)) if from != to => {
                let shape = Shape::Area {
                    kind,
                    from: *from,
                    to: *to,
                };
                lens.drawn(&scene.grid, &shape, ink, false, false);
                self.measure_area(lens, scene, &shape, *from, *to);
            }
            (Some(Drag::Area { from, to }), Tool::Fog(Brush::Rect)) => {
                let rect = Rect::from_two_pos(lens.at(point(*from)), lens.at(point(*to)));
                let fill = t.accent_text.gamma_multiply(0.2);
                lens.painter
                    .rect(rect, 0.0, fill, edge, egui::StrokeKind::Inside);
            }
            (Some(Drag::Area { from, to }), Tool::Fog(_)) => {
                let radius = point(*from).distance(point(*to)) * lens.camera.zoom;
                let fill = t.accent_text.gamma_multiply(0.2);
                lens.painter
                    .circle(lens.at(point(*from)), radius, fill, edge);
            }
            (Some(Drag::Stroke(points)), Tool::Draw) => {
                lens.drawn(&scene.grid, &Shape::Free(points.clone()), ink, false, false);
            }
            (Some(Drag::Stroke(points)), Tool::Fog(_)) => {
                let wide = self.brush_radius(scene) * 2.0 * lens.camera.zoom;
                let fill = t.accent_text.gamma_multiply(0.35);
                let points: Vec<_> = points.iter().map(|p| lens.at(point(*p))).collect();
                lens.painter.line(points, Stroke::new(wide, fill));
            }
            _ => {}
        }
        match self.tool {
            Tool::Ruler if !self.path.is_empty() => {
                let mut path = self.path.clone();
                if let Some(at) = pointer {
                    let end = self.on_cell(&scene.grid, at);
                    if path.last() != Some(&end) {
                        path.push(end);
                    }
                }
                let points: Vec<_> = path.iter().map(|p| lens.at(point(*p))).collect();
                line(points.clone());
                let totals = measure(&scene.grid, &path);
                let mut before = 0.0;
                for (i, total) in totals.iter().enumerate() {
                    let leg = scene.scale.show(total - before);
                    let text = if i == 0 {
                        leg
                    } else {
                        format!("{leg}, total {}", scene.scale.show(*total))
                    };
                    lens.label(points[i + 1], &text);
                    before = *total;
                }
                for p in points {
                    lens.painter.circle_filled(p, 4.0, t.accent_text);
                }
            }
            Tool::Fog(Brush::Polygon) if !self.path.is_empty() => {
                let mut points: Vec<_> = self.path.iter().map(|p| lens.at(point(*p))).collect();
                if let Some(at) = pointer {
                    points.push(lens.at(at));
                }
                let first = points[0];
                line(points);
                lens.painter.circle(first, 6.0, t.raised, edge);
            }
            Tool::Fog(Brush::Round) => {
                if let Some(at) = pointer {
                    let radius = self.brush_radius(scene) * lens.camera.zoom;
                    lens.painter.circle_stroke(lens.at(at), radius, edge);
                }
            }
            _ => {}
        }
    }
}

/// Áreas nascem no meio, na quina ou na borda de uma casa.
fn half_snap(grid: &Grid, at: Pt) -> Pt {
    let near = |v: i32, d: i32| {
        let half = grid.side() / 2.0;
        ((f64::from(v - d) / half).round() * half).round() as i32 + d
    };
    match grid.kind {
        GridKind::None => at,
        GridKind::Square => Pt::new(near(at.x, grid.dx), near(at.y, grid.dy)),
        _ => grid.center(grid.cell_of(at)),
    }
}

fn to_segment(at: Pos2, a: Pos2, b: Pos2) -> f32 {
    let way = b - a;
    let part = (at - a).dot(way) / way.length_sq().max(1e-6);
    at.distance(a + way * part.clamp(0.0, 1.0))
}
