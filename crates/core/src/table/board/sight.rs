//! Luz e visão na mesa: junta paredes, luzes e tokens no que cada jogador alcança.

use super::*;
use crate::light::{
    Ambient, Barriers, DARK, Eye, Glow, Lamp, MAX_LIGHTS, MAX_WALLS, Sight, WallKind, lit, seen,
};

/// Até onde um jogador abre uma porta, em casas.
const ARM: f64 = 1.6;
/// Paradas conferidas no caminho de um token, para ele explorar por onde passa.
const MAX_STOPS: usize = 24;

/// Contas já feitas, enquanto nada que elas usam muda.
#[derive(Default)]
pub(super) struct Sums {
    walls: Option<(u64, Arc<Barriers>)>,
    lit: Option<(u64, Arc<LightSheet>)>,
    seen: HashMap<u64, LightSheet>,
}

fn key(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

impl Table {
    fn walls_in(&self, scene: SceneId) -> impl Iterator<Item = &Wall> {
        let walls = self.boards.walls.values();
        walls.filter(move |w| w.scene == scene)
    }

    /// O que estes tokens veem agora, sem contar a névoa. `path` troca o lugar de um deles.
    fn look(&self, scene: &Scene, tokens: &[&Token], moved: Option<(TokenId, Pt)>) -> LightSheet {
        let place = |t: &Token| match moved {
            Some((id, at)) if id == t.id => at,
            _ => t.at,
        };
        let size = (scene.width, scene.height);
        let side = scene.grid.side();
        let long = |tenths: u16| f64::from(tenths) / 10.0 * side;
        let mut sums = self.boards.sums.borrow_mut();

        let blocking: Vec<&Wall> = self
            .walls_in(scene.id)
            .filter(|w| w.stops_sight())
            .collect();
        let walls_key = key(&blocking);
        let walls = match &sums.walls {
            Some((k, walls)) if *k == walls_key => walls.clone(),
            _ => {
                let walls = Arc::new(Barriers::new(blocking.into_iter()));
                sums.walls = Some((walls_key, walls.clone()));
                walls
            }
        };

        // Só as fontes que fazem diferença. A tocha de um token oculto o denunciaria.
        let mut glows: Vec<(Pt, Glow)> = Vec::new();
        if scene.ambient != Ambient::Bright {
            let fixed = self.boards.lights.values();
            glows.extend(
                fixed
                    .filter(|l| l.scene == scene.id && l.on)
                    .map(|l| (l.at, l.glow)),
            );
            let carried = self.tokens_in(scene.id).filter(|t| !t.hidden);
            glows.extend(carried.filter_map(|t| Some((place(t), t.glow?))));
        }
        let lit_key = key(&(walls_key, size, scene.grid.cell, scene.ambient, &glows));
        let light = match &sums.lit {
            Some((k, light)) if *k == lit_key => light.clone(),
            _ => {
                let lamps: Vec<Lamp> = glows
                    .iter()
                    .map(|(at, glow)| Lamp {
                        at: *at,
                        bright: long(glow.bright),
                        dim: long(glow.dim),
                    })
                    .collect();
                let light = Arc::new(lit(size, scene.ambient, &walls, &lamps));
                sums.lit = Some((lit_key, light.clone()));
                light
            }
        };

        let looking: Vec<(Pt, Sight, Size)> = tokens
            .iter()
            .filter(|t| !t.sight.blind)
            .map(|t| (place(t), t.sight, t.size))
            .collect();
        let seen_key = key(&(lit_key, &looking));
        if let Some(sheet) = sums.seen.get(&seen_key) {
            return sheet.clone();
        }
        let eyes: Vec<Eye> = looking
            .iter()
            .map(|(at, sight, size)| Eye {
                at: *at,
                range: (sight.range > 0).then(|| long(sight.range)),
                dark: long(sight.dark),
                touch: side * f64::from(size.cells()).max(1.0) * 0.75,
            })
            .collect();
        let sheet = seen(size, &light, &walls, &eyes);
        if sums.seen.len() >= 40 {
            sums.seen.clear();
        }
        sums.seen.insert(seen_key, sheet.clone());
        sheet
    }

    /// Tokens por cujos olhos um jogador vê esta cena.
    fn eyes_of(&self, scene: &Scene, player: PlayerId) -> Vec<&Token> {
        self.tokens_in(scene.id)
            .filter(|t| {
                let owner = self.owner_of(t);
                !t.hidden && (owner == Some(player) || (scene.shared && owner.is_some()))
            })
            .collect()
    }

    pub(super) fn eyes(&self, viewer: PersonId) -> Eyes {
        let PersonId::Player(player) = viewer else {
            let looking = self.boards.looking.and_then(|s| self.boards.scenes.get(&s));
            let Some(scene) = looking else {
                return Eyes::default();
            };
            let peek = self.boards.peek.and_then(|t| self.boards.tokens.get(&t));
            let peek = peek.filter(|t| t.scene == scene.id && scene.vision);
            return Eyes {
                open: self.fog_of(scene).cloned(),
                now: peek.map(|t| self.look(scene, &[t], None)),
            };
        };
        let active = self.boards.active.and_then(|s| self.boards.scenes.get(&s));
        let Some(scene) = active else {
            return Eyes::default();
        };
        let fog = self.fog_of(scene);
        if !scene.vision {
            return Eyes {
                open: fog.cloned(),
                now: None,
            };
        }
        let mut now = self.look(scene, &self.eyes_of(scene, player), None);
        if let Some(fog) = fog {
            now.cover(fog);
        }
        let known = self.boards.explored.get(&(scene.id, player)).cloned();
        let mut open = known.unwrap_or_else(|| Fog::new(scene.width, scene.height));
        open.reveal(|x, y| now.level(x, y) > DARK);
        if let Some(fog) = fog {
            open.keep(fog);
        }
        Eyes {
            open: Some(open),
            now: Some(now),
        }
    }

    /// Se algum pedaço do token está à vista.
    pub(super) fn reaches(&self, eyes: &Eyes, token: &Token) -> bool {
        let Some(now) = &eyes.now else {
            return eyes.open.as_ref().is_none_or(|f| f.shows(token.at));
        };
        let side = self
            .boards
            .scenes
            .get(&token.scene)
            .map_or(0.0, |s| s.grid.side());
        let r = (f64::from(token.size.cells()) * side * 0.35) as i32;
        let at = token.at;
        [(0, 0), (r, 0), (-r, 0), (0, r), (0, -r)]
            .iter()
            .any(|(dx, dy)| now.at(Pt::new(at.x + dx, at.y + dy)) > DARK)
    }

    /// O mestre vê todas. O jogador, só as portas à vista, sem saber o que o mestre anotou.
    pub(super) fn walls_for(
        &self,
        viewer: PersonId,
        scene: &Scene,
        eyes: &Eyes,
    ) -> BTreeMap<WallId, Wall> {
        let walls = self.walls_in(scene.id);
        if viewer == PersonId::Gm {
            return walls.map(|w| (w.id, w.clone())).collect();
        }
        walls
            .filter(|w| scene.vision && self.sees_door(scene, w, eyes))
            .map(|w| {
                let shown = Wall {
                    locked: false,
                    secret: false,
                    ..w.clone()
                };
                (w.id, shown)
            })
            .collect()
    }

    fn sees_door(&self, scene: &Scene, wall: &Wall, eyes: &Eyes) -> bool {
        if wall.kind != WallKind::Door || (wall.secret && !wall.open) {
            return false;
        }
        let Some(now) = &eyes.now else { return false };
        let (_, _, step) = now.size();
        // Um pouco para cada lado: a linha da porta em si pode cair no escuro.
        let (dx, dy) = (
            f64::from(wall.b.x - wall.a.x),
            f64::from(wall.b.y - wall.a.y),
        );
        let length = dx.hypot(dy);
        let gap = f64::from(step) * 1.5;
        [0.25, 0.5, 0.75].iter().any(|part| {
            let x = f64::from(wall.a.x) + dx * part;
            let y = f64::from(wall.a.y) + dy * part;
            [gap, -gap].iter().any(|g| {
                let at = Pt::new(
                    (x - dy / length * g).round() as i32,
                    (y + dx / length * g).round() as i32,
                );
                scene.holds(at) && now.at(at) > DARK
            })
        })
    }

    pub(super) fn walled(&self, scene: &Scene, from: Pt, to: Pt) -> bool {
        scene.vision
            && self
                .walls_in(scene.id)
                .any(|w| w.stops_steps() && w.crosses(from, to))
    }

    /// Guarda no que o jogador conhece o que os tokens dele veem agora.
    pub(in crate::table) fn explore(&mut self, player: PlayerId) {
        let Some(scene) = self
            .boards
            .active
            .and_then(|s| self.boards.scenes.get(&s))
            .filter(|s| s.vision)
        else {
            return;
        };
        let now = self.look(scene, &self.eyes_of(scene, player), None);
        self.remember(scene.id, player, now);
    }

    fn remember(&mut self, scene: SceneId, player: PlayerId, mut now: LightSheet) {
        let place = &self.boards.scenes[&scene];
        if let Some(fog) = self.fog_of(place) {
            now.cover(fog);
        }
        let old = self.boards.explored.get(&(scene, player));
        let mut known = match old {
            Some(known) => known.clone(),
            None => Fog::new(place.width, place.height),
        };
        known.reveal(|x, y| now.level(x, y) > DARK);
        if old == Some(&known) {
            return;
        }
        // Sem gravar, o jogador ainda vê agora; só não vai lembrar depois.
        let row = BoardRow::Explored(scene, player, &known);
        if self.store.save_board(&[row]).is_ok() {
            self.boards.explored.insert((scene, player), known);
        }
    }

    /// Quem anda explora o caminho, não só a chegada. Atravessar uma parede não conta:
    /// foi o mestre que mudou o token de lugar.
    pub(super) fn walk(&mut self, token: &Token, to: Pt, who: PersonId) {
        let Some(scene) = self
            .boards
            .scenes
            .get(&token.scene)
            .filter(|s| s.vision && self.boards.active == Some(s.id))
        else {
            return;
        };
        if token.hidden || self.owner_of(token).is_none() || self.walled(scene, token.at, to) {
            return;
        }
        let stops = (token.at.distance(to) / scene.grid.side()) as usize;
        let stops = stops.min(MAX_STOPS);
        let id = scene.id;
        let between = |a: i32, b: i32, i: usize| {
            a + (f64::from(b - a) * i as f64 / (stops + 1) as f64).round() as i32
        };
        let mut players = self.seats.keys().copied().collect::<Vec<_>>();
        // Na simulação o jogador é local, sem conexão na mesa.
        if let PersonId::Player(player) = who
            && !self.seats.contains_key(&player)
        {
            players.push(player);
        }
        for player in players {
            for i in 1..=stops {
                let at = Pt::new(between(token.at.x, to.x, i), between(token.at.y, to.y, i));
                let scene = &self.boards.scenes[&id];
                let eyes = self.eyes_of(scene, player);
                if !eyes.iter().any(|t| t.id == token.id) {
                    break;
                }
                let now = self.look(scene, &[token], Some((token.id, at)));
                self.remember(id, player, now);
            }
        }
    }

    pub(in crate::table) fn use_door(&mut self, who: PersonId, id: WallId) -> Result<(), Reject> {
        let unknown = SceneError::UnknownWall;
        let wall = self.boards.walls.get(&id).cloned().ok_or(unknown.clone())?;
        if wall.kind != WallKind::Door {
            return Err(unknown.into());
        }
        if let PersonId::Player(player) = who {
            let scene = self.scene_for(who)?;
            // Porta que ele não vê dá a mesma resposta de uma que não existe.
            if wall.scene != scene.id || !self.sees_door(scene, &wall, &self.eyes(who)) {
                return Err(unknown.into());
            }
            let arm = scene.grid.side() * ARM;
            let near = |t: &Token| {
                let body = scene.grid.side() * f64::from(t.size.cells()) / 2.0;
                self.owner_of(t) == Some(player)
                    && !t.hidden
                    && wall.distance(t.at) <= arm.max(arm + body - scene.grid.side() / 2.0)
            };
            if !self.tokens_in(scene.id).any(near) {
                return Err(SceneError::TooFar.into());
            }
            if wall.locked {
                return Err(SceneError::Locked.into());
            }
        }
        let mut turned = wall.clone();
        turned.open = !wall.open;
        self.commit(vec![Edit::Wall(id, Some(wall), Some(turned))], true)
            .map_err(|_| Reject::Storage)
    }
}

/// O que só o mestre muda.
impl Table {
    /// Cada trecho do caminho substitui o que já ocupava a mesma linha.
    pub fn add_walls(
        &mut self,
        scene: SceneId,
        path: &[Pt],
        kind: WallKind,
        secret: bool,
    ) -> Result<Vec<WallId>> {
        self.scene(scene)?;
        let new = path.windows(2).filter(|p| p[0] != p[1]);
        let new: Vec<Wall> = new
            .map(|p| Wall::new(scene, p[0], p[1], kind, secret))
            .collect();
        let mut ids: Vec<_> = new.iter().map(|w| w.id).collect();
        self.place_walls(new)?;
        ids.retain(|id| self.boards.walls.contains_key(id));
        Ok(ids)
    }

    pub fn edit_walls(&mut self, mut walls: Vec<Wall>) -> Result<()> {
        for wall in &mut walls {
            let old = self
                .boards
                .walls
                .get(&wall.id)
                .ok_or(SceneError::UnknownWall)?;
            wall.scene = old.scene;
            if wall.kind != WallKind::Door {
                (wall.open, wall.locked, wall.secret) = (false, false, false);
            }
        }
        self.place_walls(walls)
    }

    /// Calcula o resultado antes de gravar. Mesmo ao recortar várias paredes,
    /// cada ID entra no histórico uma só vez e o gesto inteiro se desfaz junto.
    fn place_walls(&mut self, walls: Vec<Wall>) -> Result<()> {
        let mut scenes = BTreeMap::<SceneId, Vec<Wall>>::new();
        for wall in walls {
            if !wall.fits() {
                return Err(SceneError::BadValue.into());
            }
            scenes.entry(wall.scene).or_default().push(wall);
        }
        let mut edits = Vec::new();
        for (scene, strokes) in scenes {
            let mut result: BTreeMap<_, _> =
                self.walls_in(scene).map(|w| (w.id, w.clone())).collect();
            for stroke in strokes {
                result.remove(&stroke.id);
                let mut extra = Vec::new();
                result.retain(|_, old| {
                    let Some((start, end)) = old.overlap(stroke.a, stroke.b) else {
                        return true;
                    };
                    if start == old.a {
                        old.a = end;
                        return old.a != old.b;
                    }
                    if end != old.b {
                        extra.push(Wall {
                            id: WallId::random(),
                            a: end,
                            ..old.clone()
                        });
                    }
                    old.b = start;
                    true
                });
                result.extend(extra.into_iter().map(|w| (w.id, w)));
                result.insert(stroke.id, stroke);
            }
            if result.len() > MAX_WALLS {
                return Err(SceneError::TooMany.into());
            }
            for old in self.walls_in(scene) {
                let new = result.remove(&old.id);
                if new.as_ref() != Some(old) {
                    edits.push(Edit::Wall(old.id, Some(old.clone()), new));
                }
            }
            edits.extend(
                result
                    .into_iter()
                    .map(|(id, wall)| Edit::Wall(id, None, Some(wall))),
            );
        }
        self.commit(edits, true)
    }

    pub fn delete_walls(&mut self, ids: &[WallId]) -> Result<()> {
        let known = ids.iter().filter_map(|id| self.boards.walls.get(id));
        let edits = known.map(|w| Edit::Wall(w.id, Some(w.clone()), None));
        let edits = edits.collect();
        self.commit(edits, true)
    }

    pub fn clear_walls(&mut self, scene: SceneId) -> Result<()> {
        let ids: Vec<_> = self.walls_in(scene).map(|w| w.id).collect();
        self.delete_walls(&ids)
    }

    /// Cria ou troca uma luz.
    pub fn put_light(&mut self, light: Light) -> Result<()> {
        let scene = self.scene(light.scene)?;
        if !light.glow.fits() || !scene.holds(light.at) {
            return Err(SceneError::BadValue.into());
        }
        let old = self.boards.lights.get(&light.id).cloned();
        let here = self
            .boards
            .lights
            .values()
            .filter(|l| l.scene == light.scene);
        if old.is_none() && here.count() >= MAX_LIGHTS {
            return Err(SceneError::TooMany.into());
        }
        self.commit(vec![Edit::Light(light.id, old, Some(light))], true)
    }

    pub fn delete_light(&mut self, id: LightId) -> Result<()> {
        let old = self.boards.lights.get(&id).cloned();
        let old = old.ok_or(SceneError::UnknownWall)?;
        self.commit(vec![Edit::Light(id, Some(old), None)], true)
    }

    /// Todos esquecem o que exploraram nesta cena. O que veem agora continua à vista.
    pub fn forget_explored(&mut self, scene: SceneId) -> Result<()> {
        self.scene(scene)?;
        self.store.save_board(&[BoardRow::NoExplored(scene)])?;
        self.boards.explored.retain(|(s, _), _| *s != scene);
        self.sync_boards();
        Ok(())
    }

    /// Mostra ao mestre a cena pelos olhos de um token. Nada muda para os jogadores.
    pub fn peek(&mut self, token: Option<TokenId>) {
        self.boards.peek = token;
        self.sync_boards();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            super::tests::{ANA, BIA, drain, join, table},
            tests::{Copy, map, own, seed},
        },
        *,
    };

    fn pt(x: i32, y: i32) -> Pt {
        Pt::new(x, y)
    }

    #[test]
    fn replacing_wall_sections_changes_passage_and_undo_restores_each_gesture() {
        let (mut t, _rx, _dir) = table();
        let scene = t.new_scene("Muralha").unwrap();
        let mut place = t.scene(scene).unwrap().clone();
        place.vision = true;
        t.edit_scene(place.clone()).unwrap();
        let at = |y| pt(600, y);
        t.add_walls(scene, &[at(0), at(600)], WallKind::Wall, false)
            .unwrap();
        let solid = t.boards.walls.clone();
        let door = t
            .add_walls(scene, &[at(360), at(240)], WallKind::Door, true)
            .unwrap()[0];
        assert_eq!(t.walls_in(scene).count(), 3);
        assert!(t.boards.walls[&door].secret);
        t.use_door(PersonId::Gm, door).unwrap();
        let blocked = |t: &Table, y| t.walled(&place, pt(510, y), pt(690, y));
        assert!(!blocked(&t, 300));
        assert!(blocked(&t, 100) && blocked(&t, 500));
        let opened = t.boards.walls.clone();

        t.add_walls(scene, &[at(240), at(360)], WallKind::Window, false)
            .unwrap();
        assert!(blocked(&t, 300));
        assert!(
            !t.walls_in(scene)
                .any(|w| w.stops_sight() && w.crosses(pt(510, 300), pt(690, 300)))
        );
        assert!(!t.boards.walls.contains_key(&door));
        let window = t.boards.walls.clone();
        t.add_walls(scene, &[at(150), at(480)], WallKind::Wall, false)
            .unwrap();
        assert_eq!(t.walls_in(scene).count(), 3);
        assert!(t.walls_in(scene).all(|w| w.kind == WallKind::Wall));
        let closed = t.boards.walls.clone();
        assert_eq!(Boards::load(&t.store).unwrap().walls, closed);
        t.undo().unwrap();
        assert_eq!(t.boards.walls, window);
        t.redo().unwrap();
        assert_eq!(t.boards.walls, closed);
        t.undo().unwrap();
        t.undo().unwrap();
        assert_eq!(t.boards.walls, opened);
        t.undo().unwrap();
        t.undo().unwrap();
        assert_eq!(t.boards.walls, solid);
    }

    #[test]
    fn diagonal_replacement_keeps_door_settings_crossings_and_other_scenes() {
        let (mut t, _rx, _dir) = table();
        let a = pt(100, 500);
        let b = pt(500, 100);
        let other = t.new_scene("Outra").unwrap();
        let untouched = t.add_walls(other, &[a, b], WallKind::Wall, false).unwrap()[0];
        let scene = t.new_scene("Ponte").unwrap();
        let crossing = t
            .add_walls(scene, &[pt(100, 100), pt(500, 500)], WallKind::Wall, false)
            .unwrap()[0];
        let id = t.add_walls(scene, &[a, b], WallKind::Door, true).unwrap()[0];
        let mut door = t.boards.walls[&id].clone();
        door.locked = true;
        t.edit_walls(vec![door]).unwrap();
        let left = pt(200, 400);
        let right = pt(400, 200);
        t.add_walls(scene, &[right, left], WallKind::Wall, false)
            .unwrap();
        let doors: Vec<_> = t
            .walls_in(scene)
            .filter(|w| w.kind == WallKind::Door)
            .collect();
        assert_eq!(doors.len(), 2);
        assert!(doors.iter().all(|w| w.secret && w.locked && !w.open));
        assert!(doors.iter().any(|w| (w.a, w.b) == (a, left)));
        assert!(doors.iter().any(|w| (w.a, w.b) == (right, b)));
        assert_eq!(t.boards.walls[&crossing].a, pt(100, 100));
        assert_eq!(t.boards.walls[&crossing].b, pt(500, 500));
        assert_eq!(t.boards.walls[&untouched].b, b);
        t.add_walls(scene, &[a, b], WallKind::Window, false)
            .unwrap();
        assert_eq!(t.walls_in(scene).count(), 2);
        assert!(t.boards.walls.contains_key(&crossing));
    }

    #[test]
    fn a_single_stroke_can_replace_several_walls_without_covering_the_corners() {
        let (mut t, _rx, _dir) = table();
        let id = t.new_scene("Corredor").unwrap();
        let x = |v| pt(v, 200);
        t.add_walls(
            id,
            &[x(0), x(100), x(200), x(300), pt(300, 400)],
            WallKind::Wall,
            false,
        )
        .unwrap();
        let before = t.boards.walls.clone();
        t.add_walls(id, &[x(350), x(50)], WallKind::Door, false)
            .unwrap();
        assert_eq!(t.walls_in(id).count(), 3);
        assert!(t.walls_in(id).any(|w| w.a == x(0) && w.b == x(50)));
        assert!(t.walls_in(id).any(|w| w.a == x(300) && w.b == pt(300, 400)));
        t.undo().unwrap();
        assert_eq!(t.boards.walls, before);
    }

    /// Mapa de 1200 por 600: vermelho à esquerda, azul à direita, com uma parede entre
    /// eles e uma porta no meio dela. Ana está à esquerda.
    fn dungeon(t: &mut Table, secret: bool) -> (SceneId, TokenId, WallId) {
        let scene = t.new_scene("Covil").unwrap();
        t.set_map(scene, Some(&map())).unwrap();
        let mut s = t.boards.scenes[&scene].clone();
        s.vision = true;
        t.edit_scene(s).unwrap();
        let (top, a, b, end) = (pt(600, 0), pt(600, 240), pt(600, 340), pt(600, 600));
        let wall = WallKind::Wall;
        t.add_walls(scene, &[top, a], wall, false).unwrap();
        t.add_walls(scene, &[b, end], wall, false).unwrap();
        t.add_walls(scene, &[a, b], WallKind::Door, secret).unwrap();
        let door = t.boards.walls.values().find(|w| w.kind == WallKind::Door);
        let door = door.unwrap().id;
        let hero = own(t, scene, ANA, "Lia", pt(540, 290));
        t.activate(Some(scene)).unwrap();
        (scene, hero, door)
    }

    /// Todos os pedaços do mapa que faltam, montados em uma imagem.
    fn picture(t: &mut Table, who: PlayerId, conn: u64) -> RgbImage {
        let mut all = RgbImage::new(1200, 600);
        while let Some(mut job) = t.next_tile(who, conn) {
            let bytes = job.cut();
            assert!(t.take_tile(who, conn, &job));
            let tile = image::load_from_memory(&bytes).unwrap().into_rgb8();
            image::imageops::replace(&mut all, &tile, job.rect[0].into(), job.rect[1].into());
        }
        all
    }

    fn blue(image: &RgbImage) -> usize {
        image.pixels().filter(|p| p[2] > 120).count()
    }

    #[test]
    fn simulation_uses_player_sight_and_doors_without_changing_the_table() {
        let (mut t, _rx, _dir) = table();
        let mut ana = join(&mut t, ANA, "Ana");
        let (scene, actor, door) = dungeon(&mut t, false);
        let foe = t
            .add_tokens(scene, &[seed("Ogro", 1)], pt(900, 290), false)
            .unwrap()[0];
        let secret = t
            .add_tokens(scene, &[seed("Fantasma", 1)], pt(320, 290), true)
            .unwrap()[0];
        let before = t.view(PersonId::Player(ANA));
        let explored = t.boards.explored.clone();
        let history = t.boards.undo.len();
        let _ = drain(&mut ana);
        let mut sim = t.simulate(actor).unwrap();
        let mut screen = Copy::default();
        screen.take(sim.updates().into_iter().map(HostMsg::Board).collect());
        assert_eq!(screen.scene, before.scene);
        assert!(screen.tokens[&actor].mine);
        assert!(!screen.tokens.contains_key(&foe));
        assert!(!screen.tokens.contains_key(&secret));
        assert_eq!(
            sim.move_to(pt(660, 290)),
            Err(Reject::Scene(SceneError::Covered))
        );
        sim.use_door(door).unwrap();
        screen.take(sim.updates().into_iter().map(HostMsg::Board).collect());
        assert!(!screen.tokens[&foe].mine);
        assert!(!screen.tokens.contains_key(&secret));
        sim.move_to(pt(660, 290)).unwrap();
        screen.take(sim.updates().into_iter().map(HostMsg::Board).collect());
        assert!(screen.tokens[&actor].at.x > 600);
        sim.use_door(door).unwrap();
        assert_eq!(
            sim.move_to(pt(540, 290)),
            Err(Reject::Scene(SceneError::Blocked))
        );
        drop(sim);
        assert!(t.view(PersonId::Player(ANA)) == before);
        assert_eq!(t.boards.explored, explored);
        assert_eq!(t.boards.undo.len(), history);
        assert!(drain(&mut ana).is_empty());
        assert!(!t.boards.walls[&door].open);
        assert!(t.find_token(actor).unwrap().at.x < 600);
    }

    #[test]
    fn simulation_respects_secret_and_locked_doors_in_unpublished_scenes() {
        let (mut t, _rx, _dir) = table();
        let (_, actor, door) = dungeon(&mut t, true);
        t.activate(None).unwrap();
        let mut trial = t.simulate(actor).unwrap();
        let mut screen = Copy::default();
        screen.take(trial.updates().into_iter().map(HostMsg::Board).collect());
        assert!(screen.tokens[&actor].mine);
        assert!(screen.walls.is_empty());
        assert_eq!(
            trial.use_door(door),
            Err(Reject::Scene(SceneError::UnknownWall))
        );
        let mut wall = t.boards.walls[&door].clone();
        wall.secret = false;
        wall.locked = true;
        t.edit_walls(vec![wall]).unwrap();
        let mut next = t.simulate(actor).unwrap();
        assert_eq!(next.use_door(door), Err(Reject::Scene(SceneError::Locked)));
        assert_eq!(
            trial.use_door(door),
            Err(Reject::Scene(SceneError::UnknownWall))
        );
        assert!(t.boards.active.is_none());
    }

    #[test]
    fn what_the_token_cannot_see_never_leaves() {
        for secret in [false, true] {
            let (mut t, _rx, _dir) = table();
            let mut ana = join(&mut t, ANA, "Ana");
            let bia = join(&mut t, BIA, "Bia");
            let (scene, hero, door) = dungeon(&mut t, secret);
            t.add_tokens(scene, &[seed("Ogro", 1)], pt(900, 290), false)
                .unwrap();
            let mut sees = Copy::default();
            sees.take(drain(&mut ana));
            assert_eq!(sees.names(), [Some("Lia")], "o ogro está atrás da porta");
            // Da parede nada se diz; da porta secreta também não.
            assert_eq!(sees.walls.len(), usize::from(!secret));
            assert_eq!(blue(&picture(&mut t, ANA, ana.conn)), 0);
            assert!(t.next_tile(BIA, bia.conn).is_none(), "Bia não tem token");

            let open = Action::UseDoor(door);
            let unknown = Err(Reject::Scene(SceneError::UnknownWall));
            assert_eq!(t.act_from(BIA, bia.conn, open.clone()), unknown);
            if secret {
                assert_eq!(t.act_from(ANA, ana.conn, open), unknown);
                t.act(PersonId::Gm, Action::UseDoor(door)).unwrap();
            } else {
                let mut w = t.boards.walls[&door].clone();
                w.locked = true;
                t.edit_walls(vec![w.clone()]).unwrap();
                sees.take(drain(&mut ana));
                assert!(!sees.walls[&door].locked, "ela não sabe que está trancada");
                let locked = Err(Reject::Scene(SceneError::Locked));
                assert_eq!(t.act_from(ANA, ana.conn, open.clone()), locked);
                w.locked = false;
                t.edit_walls(vec![w]).unwrap();
                let go = |to| Action::MoveToken { token: hero, to };
                let blocked = Err(Reject::Scene(SceneError::Covered));
                assert_eq!(t.act_from(ANA, ana.conn, go(pt(660, 290))), blocked);
                t.act_from(ANA, ana.conn, go(pt(200, 290))).unwrap();
                let far = Err(Reject::Scene(SceneError::TooFar));
                assert_eq!(t.act_from(ANA, ana.conn, open.clone()), far);
                t.act_from(ANA, ana.conn, go(pt(540, 290))).unwrap();
                t.act_from(ANA, ana.conn, open).unwrap();
            }
            sees.take(drain(&mut ana));
            assert_eq!(sees.names(), [None, Some("Lia")], "agora vê o ogro");
            assert!(sees.walls[&door].open);
            assert!(blue(&picture(&mut t, ANA, ana.conn)) > 1000);

            // Fechou: o lugar fica na memória, quem está lá não.
            t.act(PersonId::Gm, Action::UseDoor(door)).unwrap();
            sees.take(drain(&mut ana));
            assert_eq!(sees.names(), [Some("Lia")]);
            assert!(t.next_tile(ANA, ana.conn).is_none(), "o mapa ela já tem");
            t.forget_explored(scene).unwrap();
            assert_eq!(blue(&picture(&mut t, ANA, ana.conn)), 0);
        }
    }

    #[test]
    fn darkness_torches_and_shared_sight() {
        let (mut t, _rx, _dir) = table();
        let mut ana = join(&mut t, ANA, "Ana");
        let mut bia = join(&mut t, BIA, "Bia");
        let (scene, hero, door) = dungeon(&mut t, false);
        t.act(PersonId::Gm, Action::UseDoor(door)).unwrap();
        let mut s = t.boards.scenes[&scene].clone();
        s.ambient = Ambient::Dark;
        t.edit_scene(s).unwrap();
        let ogre = t.add_tokens(scene, &[seed("Ogro", 1)], pt(900, 290), false);
        let ogre = ogre.unwrap()[0];
        let sees = |t: &Table, who| t.view(PersonId::Player(who)).tokens.len();
        assert_eq!(sees(&t, ANA), 1, "no escuro");
        let change = |t: &mut Table, id, f: &dyn Fn(&mut Token)| {
            let mut token = t.find_token(id).unwrap().clone();
            f(&mut token);
            t.edit_token(token).unwrap();
        };
        change(&mut t, hero, &|h| h.sight.dark = 60);
        assert_eq!(sees(&t, ANA), 2, "enxerga no escuro até 6 casas");
        change(&mut t, hero, &|h| h.sight.dark = 0);
        let glow = Glow { bright: 5, dim: 10 };
        change(&mut t, ogre, &|o| o.glow = Some(glow));
        assert_eq!(sees(&t, ANA), 2, "a tocha denuncia o ogro");
        change(&mut t, hero, &|h| h.sight.blind = true);
        assert_eq!(sees(&t, ANA), 1);
        change(&mut t, hero, &|h| h.sight.blind = false);

        assert_eq!(sees(&t, BIA), 0);
        let mut s = t.boards.scenes[&scene].clone();
        s.shared = true;
        t.edit_scene(s).unwrap();
        assert_eq!(sees(&t, BIA), 2, "o grupo divide a visão");
        // Oculto, o ogro some com a luz dele: nada no lugar vazio.
        t.hide_tokens(&[ogre], true).unwrap();
        let eyes = t.eyes(PersonId::Player(ANA));
        assert_eq!(eyes.now.unwrap().at(pt(910, 290)), DARK);

        // Sinais só chegam a quem conhece o lugar.
        drain(&mut ana);
        drain(&mut bia);
        t.forget_explored(scene).unwrap();
        t.act(PersonId::Gm, Action::Ping(pt(1100, 550))).unwrap();
        let ping = |m: &HostMsg| matches!(m, HostMsg::Ping { .. });
        assert!(!drain(&mut ana).iter().any(ping));
        t.act(PersonId::Gm, Action::Ping(pt(540, 290))).unwrap();
        assert!(drain(&mut ana).iter().any(ping));
    }
}
