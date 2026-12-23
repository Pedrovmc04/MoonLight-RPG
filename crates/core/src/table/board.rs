//! O tabuleiro: cenas, tokens, névoa, desenhos e combate.
//!
//! `view` é a única porta de saída: monta o que cada pessoa pode ver, e só as diferenças
//! disso vão à rede. O mapa sai por `next_tile`, em pedaços já sem o que a névoa cobre.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    sync::{Mutex, OnceLock, PoisonError},
};

use image::RgbImage;

use super::*;
use crate::{
    light::{Light, LightId, Sheet as LightSheet, Wall, WallId},
    scene::{
        BoardUpdate, Combat, CombatView, Condition, Encounter, EncounterId, Fighter, FighterView,
        Fog, FogShape, Life, LifeRule, LifeView, MAX_ENCOUNTERS, MAX_LIFE, MAX_MARKS,
        MAX_PLAYER_MARKS, MAX_SCENES, MAX_TOKENS, Mark, MarkId, MarkView, PresetId, PresetKind, Pt,
        Scene, SceneError, SceneId, SceneView, Seed, Shape, Size, Token, TokenId, TokenLibrary,
        TokenPreset, TokenStyle, TokenView, check_map, cut_tile, decode_map, portrait, tile_count,
        tile_mark, tile_rect,
    },
    sheet::{
        Computed, Value,
        formula::Lookup,
        template::{Combat as CombatRules, Kind},
    },
    store::BoardRow,
};

const MAX_UNDO: usize = 100;
/// Quanto cabe em uma mensagem só, com folga.
const TOKENS_AT_ONCE: usize = 100;
const MARKS_AT_ONCE: usize = 40;

mod sight;
mod simulation;
use sight::Sums;
pub use simulation::Simulation;

type Result<T, E = GmError> = std::result::Result<T, E>;

/// O ajuste de iniciativa de um token sem ficha, para a conta das criaturas.
struct Own(i64);

impl Lookup for Own {
    fn field(&self, _: &str) -> i64 {
        self.0
    }

    fn sum(&self, _: &str, _: &str) -> i64 {
        0
    }
}

/// Uma mudança que se desfaz: o que havia e o que ficou.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
enum Edit {
    Token(TokenId, Option<Token>, Option<Token>),
    Mark(MarkId, Option<Mark>, Option<Mark>),
    Scene(SceneId, Option<Box<Scene>>, Option<Box<Scene>>),
    Fog(SceneId, Option<Fog>, Option<Fog>),
    Explored(SceneId, Vec<(PlayerId, Fog)>, Vec<(PlayerId, Fog)>),
    Active(Option<SceneId>, Option<SceneId>),
    Combat(Option<Combat>, Option<Combat>),
    Field(SheetId, String, i64, i64),
    Wall(WallId, Option<Wall>, Option<Wall>),
    Light(LightId, Option<Light>, Option<Light>),
}

impl Edit {
    fn inverse(self) -> Self {
        match self {
            Self::Token(id, a, b) => Self::Token(id, b, a),
            Self::Mark(id, a, b) => Self::Mark(id, b, a),
            Self::Scene(id, a, b) => Self::Scene(id, b, a),
            Self::Explored(id, a, b) => Self::Explored(id, b, a),
            Self::Active(a, b) => Self::Active(b, a),
            Self::Fog(id, a, b) => Self::Fog(id, b, a),
            Self::Combat(a, b) => Self::Combat(b, a),
            Self::Field(sheet, field, a, b) => Self::Field(sheet, field, b, a),
            Self::Wall(id, a, b) => Self::Wall(id, b, a),
            Self::Light(id, a, b) => Self::Light(id, b, a),
        }
    }
}

/// O que uma pessoa já recebeu.
#[derive(Default)]
pub(super) struct Shown {
    view: View,
    /// Marca de cada pedaço do mapa que está com ela.
    tiles: HashMap<u32, u64>,
    /// O que do mapa pode ir a ela: névoa e áreas exploradas. `None`: tudo.
    open: Option<Fog>,
}

#[derive(Default, Clone, PartialEq)]
struct View {
    scene: Option<SceneView>,
    tokens: BTreeMap<TokenId, TokenView>,
    marks: BTreeMap<MarkId, MarkView>,
    walls: BTreeMap<WallId, Wall>,
    lights: BTreeMap<LightId, Light>,
    combat: Option<CombatView>,
}

/// O que uma pessoa alcança em uma cena.
#[derive(Default)]
pub(super) struct Eyes {
    /// Do mapa, o que já pode ver. `None`: tudo.
    pub open: Option<Fog>,
    /// O que vê agora, com quanta luz. `None`: não depende disso.
    pub now: Option<LightSheet>,
}

/// O que saiu e o que entrou ou mudou de um mapa para outro.
fn changes<K: Ord + Copy, V: PartialEq + Clone>(
    old: &BTreeMap<K, V>,
    new: &BTreeMap<K, V>,
) -> (Vec<K>, Vec<V>) {
    let gone = old.keys().filter(|k| !new.contains_key(k)).copied();
    let fresh = new.iter().filter(|(k, v)| old.get(k) != Some(v));
    (gone.collect(), fresh.map(|(_, v)| v.clone()).collect())
}

impl Shown {
    /// Guarda a nova vista e devolve só o que mudou.
    fn update(&mut self, view: View) -> Vec<BoardUpdate> {
        let old = &self.view;
        let mut first = BoardUpdate::default();
        let id = |v: &View| v.scene.as_ref().map(|s| s.id);
        let map = |v: &View| v.scene.as_ref().and_then(|s| s.map);
        let fresh = id(old) != id(&view);
        if map(old) != map(&view) {
            self.tiles.clear();
        }
        if old.scene != view.scene {
            first.scene = Some(view.scene.clone());
        }
        if old.combat != view.combat {
            first.combat = Some(view.combat.clone());
        }
        let empty = View::default();
        // Em uma cena nova, quem recebe começa do zero.
        let base = if fresh { &empty } else { old };
        let (gone, tokens) = changes(&base.tokens, &view.tokens);
        first.tokens_gone = gone;
        let (gone, marks) = changes(&base.marks, &view.marks);
        first.marks_gone = gone;
        (first.walls_gone, first.walls) = changes(&base.walls, &view.walls);
        (first.lights_gone, first.lights) = changes(&base.lights, &view.lights);
        let mut updates = vec![first];
        updates.extend(tokens.chunks(TOKENS_AT_ONCE).map(|t| BoardUpdate {
            tokens: t.to_vec(),
            ..Default::default()
        }));
        updates.extend(marks.chunks(MARKS_AT_ONCE).map(|m| BoardUpdate {
            marks: m.to_vec(),
            ..Default::default()
        }));
        updates.retain(|u| !u.is_empty());
        self.view = view;
        updates
    }
}

/// Mapa aberto uma vez para todos, com os pedaços já prontos.
#[derive(Default)]
struct OpenMap {
    pixels: OnceLock<Option<RgbImage>>,
    #[allow(clippy::type_complexity)]
    ready: Mutex<HashMap<(u32, u64), Arc<Vec<u8>>>>,
}

/// Um pedaço a preparar fora da trava da mesa.
pub struct TileJob {
    pub map: ImageId,
    pub index: u32,
    mark: u64,
    rect: [u32; 4],
    fog: Option<Fog>,
    source: Option<Vec<u8>>,
    open: Arc<OpenMap>,
}

impl TileJob {
    /// Pesado: abre a imagem na primeira vez e comprime o pedaço.
    pub fn cut(&mut self) -> Arc<Vec<u8>> {
        let key = (self.index, self.mark);
        let ready = || {
            let lock = self.open.ready.lock();
            lock.unwrap_or_else(PoisonError::into_inner)
        };
        if let Some(done) = ready().get(&key) {
            return done.clone();
        }
        let source = self.source.as_deref();
        let pixels = self
            .open
            .pixels
            .get_or_init(|| source.and_then(|s| decode_map(s).ok()));
        let bytes = pixels
            .as_ref()
            .map_or_else(Vec::new, |map| cut_tile(map, self.fog.as_ref(), self.rect));
        let bytes = Arc::new(bytes);
        let mut ready = ready();
        if ready.len() > 600 {
            ready.clear();
        }
        ready.insert(key, bytes.clone());
        bytes
    }
}

pub(super) struct Boards {
    pub scenes: BTreeMap<SceneId, Scene>,
    fogs: HashMap<SceneId, Fog>,
    tokens: BTreeMap<TokenId, Token>,
    marks: BTreeMap<MarkId, Mark>,
    encounters: BTreeMap<EncounterId, Encounter>,
    pub(super) library: Arc<TokenLibrary>,
    /// A cena que os jogadores veem.
    active: Option<SceneId>,
    /// A cena que o mestre tem aberta.
    looking: Option<SceneId>,
    combat: Option<Combat>,
    life_rule: LifeRule,
    walls: BTreeMap<WallId, Wall>,
    lights: BTreeMap<LightId, Light>,
    /// O que cada jogador já viu de cada cena.
    explored: HashMap<(SceneId, PlayerId), Fog>,
    /// Token por cujos olhos o mestre está olhando.
    peek: Option<TokenId>,
    sums: RefCell<Sums>,
    shown: Shown,
    undo: Vec<Vec<Edit>>,
    redo: Vec<Vec<Edit>>,
    open: Option<(ImageId, Arc<OpenMap>)>,
}

impl Boards {
    pub fn load(store: &Store) -> Result<Self, StoreError> {
        let saved = store.board()?;
        let mut fogs = HashMap::new();
        for scene in &saved.scenes {
            let runs = saved.fogs.get(&scene.id);
            let fog = runs.and_then(|r| Fog::from_runs(scene.width, scene.height, r));
            let fog = fog.unwrap_or_else(|| Fog::new(scene.width, scene.height));
            fogs.insert(scene.id, fog);
        }
        let scenes: BTreeMap<_, _> = saved.scenes.into_iter().map(|s| (s.id, s)).collect();
        let known = |id: &SceneId| scenes.contains_key(id);
        let tokens: BTreeMap<_, _> = saved
            .tokens
            .into_iter()
            .filter(|t| known(&t.scene))
            .map(|t| (t.id, t))
            .collect();
        let combat = saved.combat.filter(|c| known(&c.scene)).map(|mut c| {
            c.fighters.retain(|f| tokens.contains_key(&f.token));
            c
        });
        let marks = saved.marks.into_iter().filter(|m| known(&m.scene));
        let active = saved.active.filter(known);
        Ok(Self {
            fogs,
            marks: marks.map(|m| (m.id, m)).collect(),
            tokens,
            encounters: saved.encounters.into_iter().map(|e| (e.id, e)).collect(),
            library: Arc::new(saved.library),
            active,
            // Sem cena aberta, o mestre volta para a primeira que preparou.
            looking: active.or_else(|| scenes.values().min_by_key(|s| s.order).map(|s| s.id)),
            combat,
            life_rule: saved.life_rule,
            walls: (saved.walls.into_iter())
                .filter(|w| known(&w.scene))
                .map(|w| (w.id, w))
                .collect(),
            lights: (saved.lights.into_iter())
                .filter(|l| known(&l.scene))
                .map(|l| (l.id, l))
                .collect(),
            explored: (saved.explored.iter())
                .filter_map(|(id, player, runs)| {
                    let scene = scenes.get(id)?;
                    let mask = Fog::from_runs(scene.width, scene.height, runs)?;
                    Some(((*id, *player), mask))
                })
                .collect(),
            peek: None,
            sums: RefCell::default(),
            shown: Shown::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            open: None,
            scenes,
        })
    }

    /// Imagens que não podem ser apagadas.
    pub fn images(&self) -> impl Iterator<Item = ImageId> {
        let maps = self.scenes.values().filter_map(|s| s.map);
        let tokens = self.tokens.values().filter_map(|t| t.look.image);
        let seeds = self.encounters.values().flat_map(|e| &e.seeds);
        maps.chain(tokens)
            .chain(seeds.filter_map(|s| s.look.image))
            .chain(
                self.library
                    .presets
                    .values()
                    .filter_map(|p| p.seed.look.image),
            )
            .chain(self.library.sheets.values().filter_map(|s| s.look.image))
    }
}

impl From<SceneError> for GmError {
    fn from(e: SceneError) -> Self {
        Self::Scene(e)
    }
}

/// O que o mestre vê sobre as cenas da sala.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SceneList {
    /// Em ordem.
    pub scenes: Vec<Scene>,
    pub active: Option<SceneId>,
    pub looking: Option<SceneId>,
    pub encounters: Vec<Encounter>,
    pub library: Arc<TokenLibrary>,
    pub life_rule: LifeRule,
    pub can_undo: bool,
    pub can_redo: bool,
    /// Modelo que dita o combate, e o que ele diz.
    pub system: String,
    pub rules: CombatRules,
}

/// Vistas e envio.
impl Table {
    fn owner_of(&self, token: &Token) -> Option<PlayerId> {
        match token.sheet {
            Some(sheet) => self.sheets.get(&sheet)?.owner,
            None => token.owner,
        }
    }

    /// Campo de vida da ficha, como o modelo dela diz.
    fn life_field(&self, sheet: SheetId) -> Option<(String, Life)> {
        let room = self.sheets.get(&sheet)?;
        let template = self.templates.get(&room.sheet.template)?;
        let field = template.field(template.combat.life.as_ref()?)?;
        let Kind::Number {
            maximum: Some(maximum),
            ..
        } = &field.kind
        else {
            return None;
        };
        let computed = Computed::new(template, &room.sheet);
        let number = |id: &str| computed.get(id).clamp(0, i64::from(MAX_LIFE)) as i32;
        let life = Life {
            now: number(&field.id),
            max: number(maximum).max(1),
            temp: template.combat.temp.as_deref().map_or(0, number),
        };
        Some((field.id.clone(), life))
    }

    pub fn life_of(&self, token: &Token) -> Option<Life> {
        match token.sheet {
            Some(sheet) => self.life_field(sheet).map(|(_, life)| life),
            None => token.life,
        }
    }

    fn fog_of(&self, scene: &Scene) -> Option<&Fog> {
        self.boards.fogs.get(&scene.id).filter(|_| scene.fogged)
    }

    /// Se esta pessoa pode saber que o token existe.
    fn sees_token(&self, viewer: PersonId, token: &Token, eyes: &Eyes) -> bool {
        let PersonId::Player(player) = viewer else {
            return true;
        };
        self.boards.active == Some(token.scene)
            && !token.hidden
            && (self.owner_of(token) == Some(player) || self.reaches(eyes, token))
    }

    fn view_token(&self, viewer: PersonId, token: &Token) -> TokenView {
        let owner = self.owner_of(token);
        let gm = viewer == PersonId::Gm;
        let mine = gm || owner.is_some_and(|o| viewer == PersonId::Player(o));
        let life = self.life_of(token);
        let life = match (life, self.boards.life_rule) {
            (None, _) => LifeView::Unknown,
            (Some(life), _) if mine => LifeView::Number(life),
            // Entre jogadores, a barra basta: o número é da ficha de cada um.
            (Some(life), _) if owner.is_some() => LifeView::bar(life),
            (Some(life), LifeRule::Number) => LifeView::Number(life),
            (Some(life), LifeRule::Bar) => LifeView::bar(life),
            (Some(_), LifeRule::Hidden) => LifeView::Unknown,
        };
        TokenView {
            id: token.id,
            name: (mine || token.named).then(|| token.name.clone()),
            at: token.at,
            size: token.size,
            look: token.look,
            life,
            conditions: token.conditions.clone(),
            mine,
            sheet: token.sheet.filter(|_| mine),
            player: owner.is_some(),
            enemy: gm
                && owner.is_none()
                && PresetKind::resolve(token.kind, token.monster.as_deref()) == PresetKind::Monster,
            hidden: token.hidden,
        }
    }

    fn view(&self, viewer: PersonId) -> View {
        self.view_with(viewer, &self.eyes(viewer))
    }

    fn view_with(&self, viewer: PersonId, eyes: &Eyes) -> View {
        let gm = viewer == PersonId::Gm;
        let shown = if gm {
            self.boards.looking
        } else {
            self.boards.active
        };
        let Some(scene) = shown.and_then(|s| self.boards.scenes.get(&s)) else {
            return View::default();
        };
        let fog = eyes.open.as_ref();
        let tokens = self.boards.tokens.values();
        let tokens: BTreeMap<_, _> = tokens
            .filter(|t| t.scene == scene.id && self.sees_token(viewer, t, eyes))
            .map(|t| (t.id, self.view_token(viewer, t)))
            .collect();
        let marks = self.boards.marks.values().filter(|m| {
            let open = || {
                let mut points = m.shape.anchors().iter();
                fog.is_none_or(|f| points.all(|p| f.shows(*p)))
            };
            m.scene == scene.id && (gm || m.author == viewer || (!m.hidden && open()))
        });
        let marks = marks.map(|m| {
            let view = MarkView {
                id: m.id,
                shape: m.shape.clone(),
                color: m.color,
                mine: gm || m.author == viewer,
                hidden: m.hidden,
            };
            (m.id, view)
        });
        let combat = self.boards.combat.as_ref();
        let combat = combat.filter(|c| c.scene == scene.id).map(|c| CombatView {
            round: c.round,
            turn: c.turn.filter(|t| tokens.contains_key(t)),
            label: self.rules().label,
            waiting: c.is_waiting(),
            fighters: c
                .fighters
                .iter()
                .filter_map(|f| {
                    let token = tokens.get(&f.token)?;
                    Some(FighterView {
                        token: f.token,
                        name: token.name.clone(),
                        // A iniciativa dos monstros denunciaria o modificador deles.
                        initiative: f.initiative.filter(|_| gm || token.player),
                        mine: token.mine,
                    })
                })
                .collect(),
        });
        View {
            scene: Some(SceneView {
                id: scene.id,
                map: scene.map,
                width: scene.width,
                height: scene.height,
                grid: scene.grid,
                scale: scene.scale,
                fog: fog.map(Fog::runs),
                light: eyes.now.as_ref().map(LightSheet::runs),
            }),
            walls: self.walls_for(viewer, scene, eyes),
            lights: (self.boards.lights.values())
                .filter(|l| gm && l.scene == scene.id)
                .map(|l| (l.id, l.clone()))
                .collect(),
            marks: marks.collect(),
            tokens,
            combat,
        }
    }

    /// Tabuleiro para quem está entrando.
    pub(super) fn first_board(&self, id: PlayerId) -> (Shown, Vec<HostMsg>) {
        let mut shown = Shown::default();
        let viewer = PersonId::Player(id);
        let eyes = self.eyes(viewer);
        let updates = shown.update(self.view_with(viewer, &eyes));
        shown.open = eyes.open;
        // Sempre vai algo, para quem volta esquecer a cena que tinha.
        let reset = BoardUpdate {
            scene: Some(None),
            combat: Some(None),
            ..Default::default()
        };
        let messages = std::iter::once(reset).chain(updates);
        (shown, messages.map(HostMsg::Board).collect())
    }

    /// Leva a cada um o que mudou para ele.
    pub(super) fn sync_boards(&mut self) {
        let view = self.view(PersonId::Gm);
        for update in self.boards.shown.update(view) {
            self.events.send(Event::Board(update));
        }
        let mut messages = Vec::new();
        for id in self.seats.keys().copied().collect::<Vec<_>>() {
            self.explore(id);
            let viewer = PersonId::Player(id);
            let eyes = self.eyes(viewer);
            let view = self.view_with(viewer, &eyes);
            let Some(seat) = self.seats.get_mut(&id) else {
                continue;
            };
            let updates = seat.board.update(view);
            seat.board.open = eyes.open;
            if updates.iter().any(|u| u.scene.is_some()) {
                seat.tiles.notify_one();
            }
            messages.extend(updates.into_iter().map(|u| (id, HostMsg::Board(u))));
        }
        self.deliver(messages);
    }

    pub fn scene_list(&self) -> SceneList {
        let mut scenes: Vec<_> = self.boards.scenes.values().cloned().collect();
        scenes.sort_by_key(|s| (s.order, s.id));
        let mut encounters: Vec<_> = self.boards.encounters.values().cloned().collect();
        encounters.sort_by_key(|e| docs::fold(&e.name));
        SceneList {
            scenes,
            active: self.boards.active,
            looking: self.boards.looking,
            encounters,
            library: self.boards.library.clone(),
            life_rule: self.boards.life_rule,
            can_undo: !self.boards.undo.is_empty(),
            can_redo: !self.boards.redo.is_empty(),
            system: self.system.clone(),
            rules: self.rules(),
        }
    }

    pub(super) fn announce_scenes(&self) {
        self.events.send(Event::Scenes(self.scene_list()));
    }

    /// O pedaço do mapa que mais importa entre os que faltam a este jogador.
    pub fn next_tile(&mut self, id: PlayerId, conn: u64) -> Option<TileJob> {
        if !self.is_seated(id, conn) {
            return None;
        }
        let scene = self.boards.scenes.get(&self.boards.active?)?;
        let map = scene.map?;
        // Toda mudança refaz esta máscara antes de soltar a trava da mesa.
        let fog = self.seats[&id].board.open.as_ref();
        let own = self
            .boards
            .tokens
            .values()
            .find(|t| t.scene == scene.id && !t.hidden && self.owner_of(t) == Some(id));
        let middle = Pt::new(scene.width as i32 / 2, scene.height as i32 / 2);
        let near = own.map_or(middle, |t| t.at);
        let have = &self.seats[&id].board.tiles;
        let (index, rect, mark) = (0..tile_count(scene.width, scene.height))
            .filter_map(|i| {
                let rect = tile_rect(scene.width, scene.height, i)?;
                let mark = tile_mark(fog, rect)?;
                (have.get(&i) != Some(&mark)).then_some((i, rect, mark))
            })
            .min_by_key(|(_, [x0, y0, x1, y1], _)| {
                let center = Pt::new((x0 + x1) as i32 / 2, (y0 + y1) as i32 / 2);
                center.distance(near) as i64
            })?;
        let fog = fog.cloned();
        let open = match &self.boards.open {
            Some((image, open)) if *image == map => open.clone(),
            _ => {
                let open = Arc::new(OpenMap::default());
                self.boards.open = Some((map, open.clone()));
                open
            }
        };
        let source = match open.pixels.get() {
            Some(_) => None,
            None => self.store.image(map).ok().flatten(),
        };
        Some(TileJob {
            map,
            index,
            mark,
            rect,
            fog,
            source,
            open,
        })
    }

    /// Confirma, logo antes de enviar, que o pedaço ainda é o que o jogador pode ver.
    pub fn take_tile(&mut self, id: PlayerId, conn: u64, job: &TileJob) -> bool {
        if !self.is_seated(id, conn) {
            return false;
        }
        let active = self.boards.active.and_then(|s| self.boards.scenes.get(&s));
        if active.is_none_or(|s| s.map != Some(job.map)) {
            return false;
        }
        let Some(seat) = self.seats.get_mut(&id) else {
            return false;
        };
        let same = tile_mark(seat.board.open.as_ref(), job.rect) == Some(job.mark);
        if same {
            seat.board.tiles.insert(job.index, job.mark);
        }
        same
    }

    pub(super) fn sees_token_image(&self, id: PlayerId, image: ImageId) -> bool {
        self.seats.get(&id).is_some_and(|s| {
            let mut tokens = s.board.view.tokens.values();
            tokens.any(|t| t.look.image == Some(image))
        })
    }
}

/// Mudanças: tudo passa por `commit`, que grava, aplica e lembra para desfazer.
impl Table {
    fn commit(&mut self, edits: Vec<Edit>, remember: bool) -> Result<()> {
        self.commit_with_library(edits, remember, None)
    }

    // Aparência da ficha e tokens já colocados mudam na mesma transação.
    fn commit_with_library(
        &mut self,
        edits: Vec<Edit>,
        remember: bool,
        library: Option<TokenLibrary>,
    ) -> Result<()> {
        let edits: Vec<_> = edits
            .into_iter()
            .filter(|e| match e {
                Edit::Token(_, a, b) => a != b,
                Edit::Mark(_, a, b) => a != b,
                Edit::Scene(_, a, b) => a != b,
                Edit::Explored(_, a, b) => a != b,
                Edit::Active(a, b) => a != b,
                Edit::Fog(_, a, b) => a != b,
                Edit::Combat(a, b) => a != b,
                Edit::Field(_, _, a, b) => a != b,
                Edit::Wall(_, a, b) => a != b,
                Edit::Light(_, a, b) => a != b,
            })
            .collect();
        if edits.is_empty() && library.is_none() {
            return Ok(());
        }
        let mut rows = Vec::new();
        if let Some(library) = &library {
            rows.push(BoardRow::TokenLibrary(library));
        }
        // A cena vem antes do que mora nela.
        for edit in &edits {
            match edit {
                Edit::Scene(id, _, None) => rows.push(BoardRow::NoScene(*id)),
                Edit::Scene(_, _, Some(s)) => rows.push(BoardRow::Scene(s)),
                _ => {}
            }
        }
        for edit in &edits {
            rows.push(match edit {
                Edit::Token(id, _, None) => BoardRow::NoToken(*id),
                Edit::Token(_, _, Some(t)) => BoardRow::Token(t),
                Edit::Mark(id, _, None) => BoardRow::NoMark(*id),
                Edit::Mark(_, _, Some(m)) => BoardRow::Mark(m),
                Edit::Wall(id, _, None) => BoardRow::NoWall(*id),
                Edit::Wall(_, _, Some(w)) => BoardRow::Wall(w),
                Edit::Light(id, _, None) => BoardRow::NoLight(*id),
                Edit::Light(_, _, Some(l)) => BoardRow::Light(l),
                Edit::Fog(id, _, Some(fog)) => BoardRow::Fog(*id, fog),
                Edit::Active(_, id) => BoardRow::Active(*id),
                Edit::Combat(_, c) => BoardRow::Combat(c.as_ref()),
                Edit::Explored(id, _, all) => {
                    rows.push(BoardRow::NoExplored(*id));
                    rows.extend(
                        all.iter()
                            .map(|(p, mask)| BoardRow::Explored(*id, *p, mask)),
                    );
                    continue;
                }
                Edit::Fog(_, _, None) | Edit::Scene(..) | Edit::Field(..) => continue,
            });
        }
        self.store.save_board(&rows)?;
        if let Some(library) = library {
            self.boards.library = Arc::new(library);
        }
        for edit in &edits {
            match edit.clone() {
                Edit::Token(id, _, t) => put(&mut self.boards.tokens, id, t),
                Edit::Mark(id, _, m) => put(&mut self.boards.marks, id, m),
                Edit::Scene(id, _, None) => {
                    self.boards.scenes.remove(&id);
                }
                Edit::Scene(id, old, Some(s)) => {
                    self.boards.scenes.insert(id, *s);
                    if old.is_none() {
                        // Voltou por um desfazer: é o que o mestre quer ver.
                        self.boards.looking = Some(id);
                    }
                }
                Edit::Fog(id, _, Some(fog)) => {
                    self.boards.fogs.insert(id, fog);
                }
                Edit::Fog(id, _, None) => {
                    self.boards.fogs.remove(&id);
                }
                Edit::Explored(id, _, all) => {
                    self.boards.explored.retain(|(s, _), _| *s != id);
                    let all = all.into_iter().map(|(p, mask)| ((id, p), mask));
                    self.boards.explored.extend(all);
                }
                Edit::Active(_, id) => self.boards.active = id,
                Edit::Combat(_, c) => self.boards.combat = c,
                Edit::Field(sheet, field, _, n) => self.set_field(sheet, field, n)?,
                Edit::Wall(id, _, w) => put(&mut self.boards.walls, id, w),
                Edit::Light(id, _, l) => put(&mut self.boards.lights, id, l),
            }
        }
        self.settle();
        if remember {
            self.boards.redo.clear();
            self.boards.undo.push(edits);
            if self.boards.undo.len() > MAX_UNDO {
                self.boards.undo.remove(0);
            }
        }
        self.sync_boards();
        self.announce_scenes();
        Ok(())
    }

    /// Depois de cenas que mudam de tamanho, somem ou voltam, acerta o que depende delas.
    fn settle(&mut self) {
        let Boards {
            scenes,
            fogs,
            explored,
            looking,
            active,
            ..
        } = &mut self.boards;
        for scene in scenes.values() {
            let blank = Fog::new(scene.width, scene.height);
            let size = blank.size();
            let fog = fogs.entry(scene.id).or_insert_with(|| blank.clone());
            if fog.size() != size {
                *fog = blank;
            }
            explored.retain(|(id, _), mask| *id != scene.id || mask.size() == size);
        }
        *active = active.filter(|id| scenes.contains_key(id));
        if looking.is_none_or(|id| !scenes.contains_key(&id)) {
            let first = scenes.values().min_by_key(|s| s.order).map(|s| s.id);
            *looking = active.or(first);
        }
    }

    fn set_field(&mut self, sheet: SheetId, field: String, n: i64) -> Result<()> {
        let mut room = self
            .sheets
            .get(&sheet)
            .ok_or(GmError::UnknownSheet)?
            .clone();
        let template = self.templates[&room.sheet.template].clone();
        let value = Value::Number(n);
        room.sheet
            .apply(&template, Change::Field { field, value })
            .map_err(|_| SceneError::BadValue)?;
        self.save_sheet(room).map_err(|_| SceneError::BadValue)?;
        Ok(())
    }

    /// Ainda está como a mudança deixou? Se não, desfazer apagaria outra coisa.
    fn stands(&self, edit: &Edit) -> bool {
        match edit {
            Edit::Token(id, _, after) => self.boards.tokens.get(id) == after.as_ref(),
            Edit::Mark(id, _, after) => self.boards.marks.get(id) == after.as_ref(),
            Edit::Scene(id, _, after) => self.boards.scenes.get(id) == after.as_deref(),
            Edit::Fog(id, _, after) => self.boards.fogs.get(id) == after.as_ref(),
            // O que os jogadores exploram depois não impede de voltar.
            Edit::Explored(..) => true,
            Edit::Active(_, after) => self.boards.active == *after,
            Edit::Combat(_, after) => self.boards.combat == *after,
            Edit::Wall(id, _, after) => self.boards.walls.get(id) == after.as_ref(),
            Edit::Light(id, _, after) => self.boards.lights.get(id) == after.as_ref(),
            Edit::Field(sheet, field, _, after) => self.sheets.get(sheet).is_some_and(|room| {
                let template = &self.templates[&room.sheet.template];
                let value = template.field(field).and_then(|f| room.sheet.value(f));
                value == Some(Value::Number(*after))
            }),
        }
    }

    fn step(&mut self, back: bool) -> Result<()> {
        let from = if back {
            &mut self.boards.undo
        } else {
            &mut self.boards.redo
        };
        let Some(edits) = from.pop() else {
            return Ok(());
        };
        // Na pilha de refazer ficam as mudanças como foram; na de desfazer também.
        let turned: Vec<_> = if back {
            edits.into_iter().rev().collect()
        } else {
            edits.into_iter().rev().map(Edit::inverse).collect()
        };
        let turned: Vec<_> = turned.into_iter().filter(|e| self.stands(e)).collect();
        let apply: Vec<_> = turned.iter().cloned().map(Edit::inverse).collect();
        self.commit(apply, false)?;
        let to = if back {
            &mut self.boards.redo
        } else {
            &mut self.boards.undo
        };
        let mut kept: Vec<_> = if back {
            turned
        } else {
            turned.into_iter().map(Edit::inverse).collect()
        };
        kept.reverse();
        if !kept.is_empty() {
            to.push(kept);
        }
        self.announce_scenes();
        Ok(())
    }

    pub fn undo(&mut self) -> Result<()> {
        self.step(true)
    }

    pub fn redo(&mut self) -> Result<()> {
        self.step(false)
    }

    fn scene(&self, id: SceneId) -> Result<&Scene> {
        Ok(self
            .boards
            .scenes
            .get(&id)
            .ok_or(SceneError::UnknownScene)?)
    }

    pub fn find_token(&self, id: TokenId) -> Option<&Token> {
        self.boards.tokens.get(&id)
    }

    fn known_token(&self, id: TokenId) -> Result<&Token, SceneError> {
        self.find_token(id).ok_or(SceneError::UnknownToken)
    }

    fn tokens_in(&self, scene: SceneId) -> impl Iterator<Item = &Token> {
        self.boards
            .tokens
            .values()
            .filter(move |t| t.scene == scene)
    }
}

fn put<K: Ord, V>(map: &mut BTreeMap<K, V>, key: K, value: Option<V>) {
    match value {
        Some(value) => map.insert(key, value),
        None => map.remove(&key),
    };
}

/// Cenas e névoa. Só o mestre chega aqui.
impl Table {
    pub fn new_scene(&mut self, name: &str) -> Result<SceneId> {
        if self.boards.scenes.len() >= MAX_SCENES {
            return Err(SceneError::TooMany.into());
        }
        let last = self.boards.scenes.values().map(|s| s.order).max();
        let scene = Scene::new(name, last.map_or(0, |n| n.saturating_add(1)))?;
        let id = scene.id;
        let fog = Fog::new(scene.width, scene.height);
        self.store
            .save_board(&[BoardRow::Scene(&scene), BoardRow::Fog(id, &fog)])?;
        self.boards.fogs.insert(id, fog);
        self.boards.scenes.insert(id, scene);
        self.look_at(Some(id))?;
        Ok(id)
    }

    /// Troca a cena aberta na tela do mestre. Os jogadores não percebem.
    pub fn look_at(&mut self, id: Option<SceneId>) -> Result<()> {
        if let Some(id) = id {
            self.scene(id)?;
        }
        self.boards.looking = id;
        self.sync_boards();
        self.announce_scenes();
        Ok(())
    }

    /// Mostra uma cena aos jogadores, ou nenhuma.
    pub fn activate(&mut self, id: Option<SceneId>) -> Result<()> {
        if let Some(id) = id {
            self.scene(id)?;
        }
        self.store.save_board(&[BoardRow::Active(id)])?;
        self.boards.active = id;
        self.sync_boards();
        self.announce_scenes();
        Ok(())
    }

    /// Nome, grade, escala e névoa. O tamanho só muda com o mapa.
    pub fn edit_scene(&mut self, mut scene: Scene) -> Result<()> {
        let old = self.scene(scene.id)?.clone();
        scene.name = clean_name(&scene.name, crate::scene::MAX_NAME).ok_or(SceneError::BadName)?;
        (scene.map, scene.width, scene.height) = (old.map, old.width, old.height);
        if !scene.fits() {
            return Err(SceneError::BadValue.into());
        }
        let mut edits = Vec::new();
        if scene.grid != old.grid {
            edits = self.refit(&scene);
        }
        edits.push(Edit::Scene(scene.id, Some(old.into()), Some(scene.into())));
        self.commit(edits, true)
    }

    /// Encaixa todos os tokens em uma grade nova, sem empilhar os que estavam separados.
    fn refit(&self, scene: &Scene) -> Vec<Edit> {
        let mut placed: Vec<Token> = Vec::new();
        for token in self.tokens_in(scene.id) {
            let mut token = token.clone();
            let stacked = |t: &&Token| t.id != token.id && t.at == token.at;
            let snapped = scene.grid.snap(token.at, token.size);
            token.at = if self.tokens_in(scene.id).any(|t| stacked(&t)) && scene.holds(snapped) {
                snapped
            } else {
                spot_near(scene, token.at, token.size, |p| {
                    crowded(scene, placed.iter(), p, token.size)
                })
            };
            placed.push(token);
        }
        let edits = placed.into_iter().map(|t| {
            let old = self.boards.tokens.get(&t.id).cloned();
            Edit::Token(t.id, old, Some(t))
        });
        edits.collect()
    }

    /// Põe ou tira a imagem de fundo. A névoa volta a cobrir tudo.
    pub fn set_map(&mut self, id: SceneId, bytes: Option<&[u8]>) -> Result<()> {
        let old = self.scene(id)?.clone();
        let mut scene = old.clone();
        (scene.map, scene.width, scene.height) = match bytes {
            Some(bytes) => {
                let (width, height) = check_map(bytes)?;
                let image = ImageId(rand::random());
                self.store.put_image(image, bytes)?;
                (Some(image), width, height)
            }
            None => (None, crate::scene::BLANK.0, crate::scene::BLANK.1),
        };
        let clamp = |v: i32, max: u32| v.clamp(0, max as i32);
        let mut edits: Vec<Edit> = Vec::new();
        for token in self.tokens_in(id).filter(|t| !scene.holds(t.at)) {
            let mut moved = token.clone();
            moved.at = Pt::new(
                clamp(token.at.x, scene.width),
                clamp(token.at.y, scene.height),
            );
            edits.push(Edit::Token(token.id, Some(token.clone()), Some(moved)));
        }
        let fog = Fog::new(scene.width, scene.height);
        let known = self.boards.fogs.get(&id).cloned();
        edits.push(Edit::Fog(id, known, Some(fog)));
        edits.push(Edit::Explored(id, self.explored_in(id), Vec::new()));
        edits.push(Edit::Scene(id, Some(old.into()), Some(scene.into())));
        self.commit(edits, true)
    }

    fn explored_in(&self, scene: SceneId) -> Vec<(PlayerId, Fog)> {
        let all = self
            .boards
            .explored
            .iter()
            .filter(|((s, _), _)| *s == scene);
        all.map(|((_, p), mask)| (*p, mask.clone())).collect()
    }

    /// Troca de lugar com a vizinha na barra.
    pub fn shift_scene(&mut self, id: SceneId, later: bool) -> Result<()> {
        self.scene(id)?;
        let mut order: Vec<_> = self.boards.scenes.values().collect();
        order.sort_by_key(|s| (s.order, s.id));
        let mut order: Vec<Scene> = order.into_iter().cloned().collect();
        let at = order.iter().position(|s| s.id == id).unwrap_or(0);
        let other = if later { at + 1 } else { at.wrapping_sub(1) };
        if other >= order.len() {
            return Ok(());
        }
        order.swap(at, other);
        let edits = order.into_iter().enumerate().map(|(n, mut scene)| {
            let old = scene.clone();
            scene.order = n as u32;
            Edit::Scene(old.id, Some(old.into()), Some(scene.into()))
        });
        self.commit(edits.collect(), true)
    }

    /// Leva junto tudo que está nela. Dá para desfazer enquanto a sala estiver aberta.
    pub fn delete_scene(&mut self, id: SceneId) -> Result<()> {
        let old = self.scene(id)?.clone();
        let b = &self.boards;
        let mut edits = vec![
            Edit::Scene(id, Some(old.into()), None),
            Edit::Fog(id, b.fogs.get(&id).cloned(), None),
            Edit::Explored(id, self.explored_in(id), Vec::new()),
        ];
        let tokens = self.tokens_in(id);
        edits.extend(tokens.map(|t| Edit::Token(t.id, Some(t.clone()), None)));
        let marks = b.marks.values().filter(|m| m.scene == id);
        edits.extend(marks.map(|m| Edit::Mark(m.id, Some(m.clone()), None)));
        let walls = b.walls.values().filter(|w| w.scene == id);
        edits.extend(walls.map(|w| Edit::Wall(w.id, Some(w.clone()), None)));
        let lights = b.lights.values().filter(|l| l.scene == id);
        edits.extend(lights.map(|l| Edit::Light(l.id, Some(l.clone()), None)));
        if b.combat.as_ref().is_some_and(|c| c.scene == id) {
            edits.push(Edit::Combat(b.combat.clone(), None));
        }
        if b.active == Some(id) {
            edits.push(Edit::Active(b.active, None));
        }
        self.commit(edits, true)
    }

    pub fn paint_fog(&mut self, id: SceneId, shape: &FogShape, open: bool) -> Result<()> {
        self.change_fog(id, |fog| fog.paint(shape, open))
    }

    pub fn fill_fog(&mut self, id: SceneId, open: bool) -> Result<()> {
        self.change_fog(id, |fog| fog.fill(open))
    }

    fn change_fog(&mut self, id: SceneId, change: impl FnOnce(&mut Fog)) -> Result<()> {
        self.scene(id)?;
        let before = self.boards.fogs[&id].clone();
        let mut after = before.clone();
        change(&mut after);
        self.commit(vec![Edit::Fog(id, Some(before), Some(after))], true)
    }

    pub fn set_life_rule(&mut self, rule: LifeRule) -> Result<()> {
        self.store.save_board(&[BoardRow::LifeRule(rule)])?;
        self.boards.life_rule = rule;
        self.sync_boards();
        self.announce_scenes();
        Ok(())
    }

    /// Guarda um retrato pequeno, refeito a partir da imagem.
    pub fn add_portrait(&mut self, bytes: &[u8]) -> Result<ImageId> {
        let id = ImageId(rand::random());
        self.store.put_image(id, &portrait(bytes)?)?;
        Ok(id)
    }
}

fn crowded<'a>(
    scene: &Scene,
    mut tokens: impl Iterator<Item = &'a Token>,
    p: Pt,
    size: Size,
) -> bool {
    tokens.any(|t| {
        let gap = f64::from(t.size.cells() + size.cells()) / 2.0 * scene.grid.side() * 0.95;
        f64::from((t.at.x - p.x).abs()) < gap && f64::from((t.at.y - p.y).abs()) < gap
    })
}

/// Encaixe livre mais perto do ponto, em anéis cada vez maiores.
fn spot_near(scene: &Scene, at: Pt, size: Size, busy: impl Fn(Pt) -> bool) -> Pt {
    let inside = |p: Pt| {
        Pt::new(
            p.x.clamp(0, scene.width as i32),
            p.y.clamp(0, scene.height as i32),
        )
    };
    let start = scene.grid.snap(inside(at), size);
    let step = scene.grid.side() * f64::from(size.cells().max(1.0));
    for ring in 0..16i32 {
        for dy in -ring..=ring {
            for dx in -ring..=ring {
                if dx.abs().max(dy.abs()) != ring {
                    continue;
                }
                let near = Pt::new(
                    start.x + (f64::from(dx) * step) as i32,
                    start.y + (f64::from(dy) * step) as i32,
                );
                let spot = scene.grid.snap(near, size);
                if scene.holds(spot) && !busy(spot) {
                    return spot;
                }
            }
        }
    }
    inside(start)
}

/// Tokens e encontros.
impl Table {
    /// Põe os tokens em volta do ponto, sem empilhar. Repetidos ganham número.
    pub fn add_tokens(
        &mut self,
        id: SceneId,
        seeds: &[Seed],
        at: Pt,
        hidden: bool,
    ) -> Result<Vec<TokenId>> {
        let scene = self.scene(id)?.clone();
        let count: usize = seeds.iter().map(|s| usize::from(s.count)).sum();
        if self.tokens_in(id).count() + count > MAX_TOKENS {
            return Err(SceneError::TooMany.into());
        }
        if !seeds.iter().all(Seed::fits) {
            return Err(SceneError::BadValue.into());
        }
        let mut new: Vec<Token> = Vec::new();
        for seed in seeds {
            for _ in 0..seed.count {
                let name = self.free_token_name(id, &seed.name, &new, seed.count > 1);
                let spot = self.free_spot(&scene, at, seed.size, &new);
                new.push(seed.token(id, name, spot, hidden));
            }
        }
        let ids = new.iter().map(|t| t.id).collect();
        let edits = new.into_iter().map(|t| Edit::Token(t.id, None, Some(t)));
        self.commit(edits.collect(), true)?;
        Ok(ids)
    }

    pub fn save_preset(&mut self, id: Option<PresetId>, preset: TokenPreset) -> Result<PresetId> {
        if preset.seed.count != 1 || !preset.seed.fits() {
            return Err(SceneError::BadValue.into());
        }
        let mut library = (*self.boards.library).clone();
        let id = id.unwrap_or_else(PresetId::random);
        library.presets.insert(id, preset);
        self.commit_with_library(vec![], false, Some(library))?;
        Ok(id)
    }

    pub fn delete_preset(&mut self, id: PresetId) -> Result<()> {
        let mut library = (*self.boards.library).clone();
        library.presets.remove(&id);
        self.commit_with_library(vec![], false, Some(library))
    }

    pub fn set_sheet_token(&mut self, sheet: SheetId, style: TokenStyle) -> Result<()> {
        if !self.sheets.contains_key(&sheet) {
            return Err(GmError::UnknownSheet);
        }
        let mut library = (*self.boards.library).clone();
        library.sheets.insert(sheet, style);
        let mut edits = Vec::new();
        for old in self
            .boards
            .tokens
            .values()
            .filter(|t| t.sheet == Some(sheet))
        {
            let mut new = old.clone();
            new.look = style.look;
            if old.size != style.size {
                new.size = style.size;
                new.at = self.scene(old.scene)?.grid.snap(old.at, style.size);
            }
            edits.push(Edit::Token(old.id, Some(old.clone()), Some(new)));
        }
        self.commit_with_library(edits, false, Some(library))
    }

    /// Fichas antigas podem ter só a aparência de um token em outra cena.
    pub fn sheet_token_style(&self, sheet: SheetId) -> Option<TokenStyle> {
        let room = self.sheets.get(&sheet)?;
        if let Some(style) = self.boards.library.sheets.get(&sheet) {
            return Some(*style);
        }
        if let Some(t) = self.boards.tokens.values().find(|t| t.sheet == Some(sheet)) {
            return Some(TokenStyle {
                size: t.size,
                look: t.look,
            });
        }
        let mut style = TokenStyle::default();
        if room.owner.is_some() {
            style.look.color = [0x2F, 0x6F, 0xC4];
        }
        Some(style)
    }

    /// Token de uma ficha da sala: nome, dono, vida e iniciativa vêm dela.
    pub fn add_sheet_token(&mut self, id: SceneId, sheet: SheetId, at: Pt) -> Result<TokenId> {
        let scene = self.scene(id)?.clone();
        if self.tokens_in(id).any(|t| t.sheet == Some(sheet)) {
            return Err(SceneError::BadValue.into());
        }
        if self.tokens_in(id).count() >= MAX_TOKENS {
            return Err(SceneError::TooMany.into());
        }
        let room = self.sheets.get(&sheet).ok_or(GmError::UnknownSheet)?;
        // Quem já está em outra cena leva a imagem junto.
        let known = self.boards.tokens.values().find(|t| t.sheet == Some(sheet));
        let style = self.sheet_token_style(sheet).ok_or(GmError::UnknownSheet)?;
        let token = Token {
            id: TokenId::random(),
            scene: id,
            name: room.sheet.name.clone(),
            named: true,
            at: self.free_spot(&scene, at, style.size, &[]),
            size: style.size,
            look: style.look,
            hidden: false,
            sheet: Some(sheet),
            owner: None,
            life: None,
            armor: None,
            initiative: 0,
            conditions: Vec::new(),
            monster: None,
            kind: None,
            sight: known.map(|t| t.sight).unwrap_or_default(),
            glow: known.and_then(|t| t.glow),
        };
        let token_id = token.id;
        self.commit(vec![Edit::Token(token_id, None, Some(token))], true)?;
        Ok(token_id)
    }

    fn free_token_name(&self, scene: SceneId, base: &str, new: &[Token], numbered: bool) -> String {
        let taken = |name: &str| self.tokens_in(scene).chain(new).any(|t| t.name == name);
        if !numbered && !taken(base) {
            return base.to_owned();
        }
        // O primeiro entrou sem número: o próximo é o 2.
        let first = if numbered { 1 } else { 2 };
        (first..)
            .map(|n| format!("{base} {n}"))
            .find(|n| !taken(n))
            .expect("sempre sobra um número")
    }

    fn free_spot(&self, scene: &Scene, at: Pt, size: Size, new: &[Token]) -> Pt {
        let others = || self.tokens_in(scene.id).chain(new);
        spot_near(scene, at, size, |p| crowded(scene, others(), p, size))
    }

    /// Troca dados de um token. Cena e lugar mudam por outros caminhos.
    pub fn edit_token(&mut self, mut token: Token) -> Result<()> {
        let old = self.known_token(token.id)?.clone();
        (token.scene, token.at) = (old.scene, old.at);
        token.name = clean_name(&token.name, crate::scene::MAX_NAME).ok_or(SceneError::BadName)?;
        if token.sheet.is_some_and(|s| !self.sheets.contains_key(&s)) {
            return Err(GmError::UnknownSheet);
        }
        if !token.fits() {
            return Err(SceneError::BadValue.into());
        }
        if token.size != old.size {
            token.at = self.scene(old.scene)?.grid.snap(old.at, token.size);
        }
        self.commit(vec![Edit::Token(token.id, Some(old), Some(token))], true)
    }

    /// Move vários de uma vez, mantendo a formação.
    pub fn move_tokens(&mut self, moves: &[(TokenId, Pt)]) -> Result<()> {
        let mut edits = Vec::new();
        for (id, to) in moves {
            let old = self.known_token(*id)?.clone();
            let mut token = old.clone();
            token.at = self.landing(&old, *to)?;
            self.walk(&old, token.at, PersonId::Gm);
            edits.push(Edit::Token(*id, Some(old), Some(token)));
        }
        self.commit(edits, true)
    }

    fn landing(&self, token: &Token, to: Pt) -> Result<Pt, SceneError> {
        let scene = self
            .boards
            .scenes
            .get(&token.scene)
            .ok_or(SceneError::UnknownScene)?;
        if !scene.holds(to) {
            return Err(SceneError::Outside);
        }
        let spot = scene.grid.snap(to, token.size);
        // Na beira do mapa, o encaixe pode cair um pouco para fora.
        Ok(Pt::new(
            spot.x.clamp(0, scene.width as i32),
            spot.y.clamp(0, scene.height as i32),
        ))
    }

    pub fn delete_tokens(&mut self, ids: &[TokenId]) -> Result<()> {
        let mut edits = Vec::new();
        let mut combat = self.boards.combat.clone();
        for id in ids {
            let old = self.known_token(*id)?.clone();
            if let Some(combat) = &mut combat {
                combat.remove(*id);
            }
            edits.push(Edit::Token(*id, Some(old), None));
        }
        edits.push(Edit::Combat(self.boards.combat.clone(), combat));
        self.commit(edits, true)
    }

    pub fn hide_tokens(&mut self, ids: &[TokenId], hidden: bool) -> Result<()> {
        self.change_tokens(ids, |t| t.hidden = hidden)
    }

    /// Liga ou desliga uma condição em todos.
    pub fn set_condition(
        &mut self,
        ids: &[TokenId],
        condition: &Condition,
        on: bool,
    ) -> Result<()> {
        self.change_tokens(ids, |t| {
            t.conditions.retain(|c| c.name != condition.name);
            if on {
                t.conditions.push(condition.clone());
            }
        })
    }

    fn change_tokens(&mut self, ids: &[TokenId], change: impl Fn(&mut Token)) -> Result<()> {
        let mut edits = Vec::new();
        for id in ids {
            let old = self.known_token(*id)?.clone();
            let mut token = old.clone();
            change(&mut token);
            if !token.fits() {
                return Err(SceneError::BadValue.into());
            }
            edits.push(Edit::Token(*id, Some(old), Some(token)));
        }
        self.commit(edits, true)
    }

    /// Dano (positivo) ou cura (negativa). Com ficha, muda a ficha.
    pub fn hurt(&mut self, hits: &[(TokenId, i32)]) -> Result<()> {
        let mut edits = Vec::new();
        for (id, amount) in hits {
            let old = self.known_token(*id)?.clone();
            let amount = (*amount).clamp(-MAX_LIFE, MAX_LIFE);
            if let Some(sheet) = old.sheet {
                let Some((field, life)) = self.life_field(sheet) else {
                    continue;
                };
                let after = life.hurt(amount);
                let room = &self.sheets[&sheet];
                let temp = self.templates[&room.sheet.template].combat.temp.clone();
                if let Some(temp) = temp.filter(|_| after.temp != life.temp) {
                    edits.push(Edit::Field(
                        sheet,
                        temp,
                        life.temp.into(),
                        after.temp.into(),
                    ));
                }
                edits.push(Edit::Field(sheet, field, life.now.into(), after.now.into()));
            } else if let Some(life) = old.life {
                let mut token = old.clone();
                token.life = Some(life.hurt(amount));
                edits.push(Edit::Token(*id, Some(old), Some(token)));
            }
        }
        self.commit(edits, true)
    }

    pub fn save_encounter(
        &mut self,
        id: Option<EncounterId>,
        name: &str,
        seeds: Vec<Seed>,
    ) -> Result<EncounterId> {
        if id.is_none() && self.boards.encounters.len() >= MAX_ENCOUNTERS {
            return Err(SceneError::TooMany.into());
        }
        let encounter = Encounter {
            id: id.unwrap_or_else(EncounterId::random),
            name: clean_name(name, crate::scene::MAX_NAME).ok_or(SceneError::BadName)?,
            seeds,
        };
        if !encounter.fits() {
            return Err(SceneError::BadValue.into());
        }
        self.store.save_board(&[BoardRow::Encounter(&encounter)])?;
        let id = encounter.id;
        self.boards.encounters.insert(id, encounter);
        self.announce_scenes();
        Ok(id)
    }

    pub fn delete_encounter(&mut self, id: EncounterId) -> Result<()> {
        self.store.save_board(&[BoardRow::NoEncounter(id)])?;
        self.boards.encounters.remove(&id);
        self.announce_scenes();
        Ok(())
    }

    /// Solta o grupo inteiro na cena, na camada do mestre.
    pub fn place_encounter(
        &mut self,
        id: EncounterId,
        scene: SceneId,
        at: Pt,
    ) -> Result<Vec<TokenId>> {
        let encounter = self.boards.encounters.get(&id);
        let seeds = encounter.ok_or(SceneError::UnknownEncounter)?.seeds.clone();
        self.add_tokens(scene, &seeds, at, true)
    }

    /// Grupo com os tokens escolhidos, para repetir depois.
    pub fn seeds_of(&self, ids: &[TokenId]) -> Vec<Seed> {
        let mut seeds: Vec<Seed> = Vec::new();
        for token in ids.iter().filter_map(|id| self.find_token(*id)) {
            let base = token.name.trim_end_matches(|c: char| c.is_ascii_digit());
            let base = if base.len() < token.name.len() && base.ends_with(' ') {
                base.trim_end()
            } else {
                &token.name
            };
            let seed = Seed {
                name: base.chars().take(crate::scene::MAX_NAME - 4).collect(),
                count: 1,
                size: token.size,
                look: token.look,
                life: self.life_of(token).map(|l| Life::full(l.max)),
                armor: token.armor,
                initiative: token.initiative,
                monster: token.monster.clone(),
                kind: token.kind,
            };
            let same = |s: &&mut Seed| {
                let one = Seed {
                    count: 1,
                    ..(**s).clone()
                };
                one == seed && s.count < crate::scene::MAX_COUNT
            };
            match seeds.iter_mut().find(same) {
                Some(known) => known.count += 1,
                None => seeds.push(seed),
            }
        }
        seeds
    }
}

/// Combate, do lado do mestre.
impl Table {
    fn combat(&self) -> Result<Combat, SceneError> {
        self.boards.combat.clone().ok_or(SceneError::NoCombat)
    }

    fn save_combat(&mut self, combat: Option<Combat>, mut with: Vec<Edit>) -> Result<()> {
        with.push(Edit::Combat(self.boards.combat.clone(), combat));
        self.commit(with, true)
    }

    fn modifier(&self, token: &Token) -> i32 {
        let sheet = token.sheet.and_then(|s| self.sheets.get(&s));
        sheet.map_or(token.initiative, |room| {
            let template = &self.templates[&room.sheet.template];
            let tie = template.combat.tie.as_deref().unwrap_or_default();
            let computed = Computed::new(template, &room.sheet);
            computed.get(tie).clamp(-99, 99) as i32
        })
    }

    /// Regras de combate do sistema da mesa, na versão mais nova que houver aqui.
    pub fn rules(&self) -> CombatRules {
        let id = &self.system;
        let own = self.templates.values().filter(|t| t.id == *id);
        let known = self.catalog.latest(id);
        let newest = own.chain(known).max_by_key(|t| t.version);
        newest.map(|t| t.combat.clone()).unwrap_or_default()
    }

    pub fn system(&self) -> &str {
        &self.system
    }

    /// Troca o sistema da mesa: iniciativa, criaturas sem ficha e condições. O modelo vai
    /// junto para o arquivo da sala.
    pub fn set_system(&mut self, id: &str) -> Result<()> {
        let template = self.catalog.latest(id).cloned();
        let template = template.ok_or(GmError::UnknownTemplate)?;
        self.keep_template(&template)
            .map_err(|_| GmError::UnknownTemplate)?;
        self.store.set_system(id)?;
        self.system = id.to_owned();
        self.announce_scenes();
        Ok(())
    }

    /// Abre o combate, se preciso, e põe estes tokens nele.
    pub fn join_combat(&mut self, scene: SceneId, ids: &[TokenId]) -> Result<()> {
        self.scene(scene)?;
        let combat = self.boards.combat.clone().filter(|c| c.scene == scene);
        let mut combat = combat.unwrap_or_else(|| {
            let rules = self.rules();
            Combat {
                low_first: rules.low_first,
                each_round: rules.each_round,
                ..Combat::new(scene)
            }
        });
        for id in ids {
            let token = self.known_token(*id)?;
            if token.scene == scene && combat.fighters.iter().all(|f| f.token != *id) {
                combat.fighters.push(Fighter {
                    token: *id,
                    initiative: None,
                    modifier: self.modifier(token),
                });
            }
        }
        combat.sort();
        self.save_combat(Some(combat), Vec::new())
    }

    pub fn leave_combat(&mut self, id: TokenId) -> Result<()> {
        let mut combat = self.combat()?;
        combat.remove(id);
        self.save_combat(Some(combat), Vec::new())
    }

    pub fn set_initiative(&mut self, id: TokenId, value: Option<i32>) -> Result<()> {
        let mut combat = self.combat()?;
        let fighter = combat.fighters.iter_mut().find(|f| f.token == id);
        fighter.ok_or(SceneError::UnknownToken)?.initiative = value.map(|v| v.clamp(-999, 999));
        combat.sort();
        self.save_combat(Some(combat), Vec::new())
    }

    /// Rola para quem ainda não tem. Em grupo, criaturas iguais dividem o mesmo dado.
    pub fn roll_initiative(&mut self, grouped: bool, include_players: bool) -> Result<()> {
        let mut combat = self.combat()?;
        self.roll_waiting(&mut combat, grouped, include_players)?;
        self.save_combat(Some(combat), Vec::new())
    }

    fn roll_waiting(
        &mut self,
        combat: &mut Combat,
        grouped: bool,
        include_players: bool,
    ) -> Result<()> {
        let mut groups: HashMap<(String, i32), i32> = HashMap::new();
        for i in 0..combat.fighters.len() {
            let fighter = combat.fighters[i].clone();
            let token = self.known_token(fighter.token)?.clone();
            let player = self.owner_of(&token).is_some();
            if fighter.initiative.is_some() || (player && !include_players) {
                continue;
            }
            let kind = token.monster.clone().filter(|_| grouped && !player);
            let key = kind.map(|k| (k, fighter.modifier));
            let value = match key.as_ref().and_then(|k| groups.get(k)) {
                Some(value) => *value,
                None => self
                    .roll_for(PersonId::Gm, &token, !player)
                    .map_err(|_| SceneError::BadValue)?,
            };
            if let Some(key) = key {
                groups.insert(key, value);
            }
            combat.fighters[i].initiative = Some(value);
        }
        combat.sort();
        Ok(())
    }

    /// Rola e mostra na conversa. As dos monstros ficam com o mestre.
    fn roll_for(&mut self, who: PersonId, token: &Token, secret: bool) -> Result<i32, Reject> {
        let from_sheet = token.sheet.and_then(|s| {
            let room = self.sheets.get(&s)?;
            let template = &self.templates[&room.sheet.template];
            let field = RollRef::Field(template.combat.initiative.clone()?);
            room.sheet.roll(template, &field).ok()
        });
        let (label, expr) = match from_sheet {
            Some(roll) => roll,
            None => {
                let rules = self.rules();
                let own = i64::from(token.initiative);
                let expr = rules
                    .creature
                    .render(|f| f.eval(&Own(own)), |_| String::new());
                // Sem dados e sem ajuste não há o que rolar.
                let Some(expr) = expr else { return Ok(0) };
                (format!("{}: {}", token.name, rules.label), expr)
            }
        };
        let mut roll = Expr::parse(&expr)?.roll(&mut rand::rng());
        roll.label = Some(label);
        let total = roll.total.clamp(-999, 999) as i32;
        let audience = if secret {
            Audience::GmOnly
        } else {
            Audience::Everyone
        };
        self.post(who, audience, Body::Roll(roll))?;
        Ok(total)
    }

    /// Passa a vez; a primeira vez começa o combate. Condições de quem acabou de jogar
    /// perdem um turno.
    pub fn next_turn(&mut self) -> Result<()> {
        let mut combat = self.combat()?;
        if combat.fighters.is_empty() {
            return Err(SceneError::EmptyCombat.into());
        }
        let mut edits = Vec::new();
        let mut over = Vec::new();
        if let Some(old) = combat.turn.and_then(|t| self.find_token(t)).cloned() {
            let mut token = old.clone();
            token.conditions.retain_mut(|c| match &mut c.turns {
                Some(1) => {
                    over.push(format!(
                        "{} não está mais {}.",
                        old.name,
                        c.name.to_lowercase()
                    ));
                    false
                }
                Some(n) => {
                    *n -= 1;
                    true
                }
                None => true,
            });
            edits.push(Edit::Token(token.id, Some(old), Some(token)));
        }
        combat.advance();
        if combat.is_waiting() {
            // Rodada nova: as criaturas já rolam, cada jogador rola a sua.
            self.roll_waiting(&mut combat, true, false)?;
        }
        self.save_combat(Some(combat), edits)?;
        for text in over {
            self.notice(text);
        }
        Ok(())
    }

    pub fn previous_turn(&mut self) -> Result<()> {
        let mut combat = self.combat()?;
        combat.go_back();
        self.save_combat(Some(combat), Vec::new())
    }

    pub fn end_combat(&mut self) -> Result<()> {
        self.combat()?;
        self.save_combat(None, Vec::new())
    }
}

/// O que qualquer pessoa pode pedir. Os jogadores só alcançam a cena ativa.
impl Table {
    fn scene_for(&self, who: PersonId) -> Result<&Scene, Reject> {
        let scene = match who {
            PersonId::Gm => self.boards.looking,
            PersonId::Player(_) => self.boards.active,
        };
        let scene = scene.and_then(|s| self.boards.scenes.get(&s));
        scene.ok_or(SceneError::UnknownScene.into())
    }

    /// Token que esta pessoa controla. Alheio, oculto e inexistente dão a mesma resposta.
    fn own_token(&self, who: PersonId, id: TokenId) -> Result<&Token, Reject> {
        let token = self.find_token(id).filter(|t| match who {
            PersonId::Gm => true,
            PersonId::Player(p) => {
                self.owner_of(t) == Some(p) && !t.hidden && self.boards.active == Some(t.scene)
            }
        });
        token.ok_or(SceneError::UnknownToken.into())
    }

    pub(super) fn move_token(&mut self, who: PersonId, id: TokenId, to: Pt) -> Result<(), Reject> {
        let old = self.own_token(who, id)?.clone();
        let mut token = old.clone();
        token.at = self.landing(&old, to)?;
        if who != PersonId::Gm {
            let scene = self.scene_for(who)?;
            if self.eyes(who).open.is_some_and(|f| !f.shows(token.at)) {
                return Err(SceneError::Covered.into());
            }
            if self.walled(scene, old.at, token.at) {
                return Err(SceneError::Blocked.into());
            }
        }
        self.walk(&old, token.at, who);
        self.commit(vec![Edit::Token(id, Some(old), Some(token))], true)
            .map_err(|_| Reject::Storage)
    }

    pub(super) fn add_mark(
        &mut self,
        who: PersonId,
        shape: Shape,
        color: [u8; 3],
        hidden: bool,
    ) -> Result<(), Reject> {
        let scene = self.scene_for(who)?;
        let id = scene.id;
        let shape = shape.cleaned().ok_or(SceneError::BadValue)?;
        if who != PersonId::Gm
            && let Some(fog) = self.eyes(who).open
            && !shape.anchors().iter().all(|p| fog.shows(*p))
        {
            return Err(SceneError::Covered.into());
        }
        let here = || self.boards.marks.values().filter(|m| m.scene == id);
        let own = here().filter(|m| m.author == who).count();
        if here().count() >= MAX_MARKS || (who != PersonId::Gm && own >= MAX_PLAYER_MARKS) {
            return Err(SceneError::TooMany.into());
        }
        let mark = Mark {
            id: MarkId::random(),
            scene: id,
            author: who,
            shape,
            color,
            hidden: hidden && who == PersonId::Gm,
        };
        self.commit(vec![Edit::Mark(mark.id, None, Some(mark))], true)
            .map_err(|_| Reject::Storage)
    }

    pub(super) fn remove_mark(&mut self, who: PersonId, id: MarkId) -> Result<(), Reject> {
        let mark = self.boards.marks.get(&id);
        let mark = mark
            .filter(|m| who == PersonId::Gm || m.author == who)
            .cloned()
            .ok_or(SceneError::UnknownMark)?;
        self.commit(vec![Edit::Mark(id, Some(mark), None)], true)
            .map_err(|_| Reject::Storage)
    }

    /// Apaga os desenhos da cena, menos os que o mestre escondeu.
    pub fn clear_marks(&mut self, scene: SceneId) -> Result<()> {
        let marks = self.boards.marks.values();
        let marks = marks.filter(|m| m.scene == scene && !m.hidden).cloned();
        let edits = marks.map(|m| Edit::Mark(m.id, Some(m), None)).collect();
        self.commit(edits, true)
    }

    /// Sinal passageiro: não fica guardado.
    pub(super) fn ping(&mut self, who: PersonId, at: Pt) -> Result<(), Reject> {
        let scene = self.scene_for(who)?;
        if !scene.holds(at) {
            return Err(SceneError::Outside.into());
        }
        let id = scene.id;
        let name = self.name_of(who)?;
        if self.boards.looking == Some(id) {
            self.events.send(Event::Ping {
                at,
                name: name.clone(),
            });
        }
        if self.boards.active == Some(id) {
            let ping = HostMsg::Ping { at, name };
            // Quem não conhece o lugar não fica sabendo dele pelo aviso.
            let knows = |s: &Seat| s.board.open.as_ref().is_none_or(|o| o.shows(at));
            let seats = self.seats.iter().filter(|(_, s)| knows(s));
            let seats = seats.map(|(p, _)| (*p, ping.clone())).collect();
            self.deliver(seats);
        }
        Ok(())
    }

    pub(super) fn own_initiative(&mut self, who: PersonId, id: TokenId) -> Result<(), Reject> {
        let token = self.own_token(who, id)?.clone();
        let combat = self.combat()?;
        let waiting = |f: &Fighter| f.token == id && f.initiative.is_none();
        if !combat.fighters.iter().any(waiting) {
            return Err(SceneError::UnknownToken.into());
        }
        let secret = self.owner_of(&token).is_none();
        let value = self.roll_for(who, &token, secret)?;
        self.set_initiative(id, Some(value))
            .map_err(|_| Reject::Storage)
    }

    pub(super) fn end_turn(&mut self, who: PersonId) -> Result<(), Reject> {
        let turn = self.combat()?.turn.ok_or(SceneError::NotYourTurn)?;
        if self.own_token(who, turn).is_err() {
            return Err(SceneError::NotYourTurn.into());
        }
        self.next_turn().map_err(|_| Reject::Storage)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::tests::{ANA, BIA, drain, join, table},
        *,
    };
    use crate::scene::{LifeView, Look};

    const RED: [u8; 3] = [200, 0, 0];

    pub(super) fn seed(name: &str, count: u8) -> Seed {
        Seed {
            name: name.into(),
            count,
            size: Size::Medium,
            look: Look::default(),
            life: Some(Life::full(20)),
            armor: Some(13),
            initiative: 2,
            monster: Some("goblin".into()),
            kind: None,
        }
    }

    /// O tabuleiro que uma pessoa monta com o que chega.
    #[derive(Default)]
    pub(super) struct Copy {
        pub(super) scene: Option<SceneView>,
        pub(super) walls: BTreeMap<WallId, Wall>,
        pub(super) tokens: BTreeMap<TokenId, TokenView>,
        marks: BTreeMap<MarkId, MarkView>,
        combat: Option<CombatView>,
    }

    impl Copy {
        pub(super) fn take(&mut self, messages: Vec<HostMsg>) {
            for message in messages {
                let HostMsg::Board(u) = message else { continue };
                if let Some(scene) = u.scene {
                    if scene.as_ref().map(|s| s.id) != self.scene.as_ref().map(|s| s.id) {
                        self.tokens.clear();
                        self.marks.clear();
                        self.walls.clear();
                    }
                    self.scene = scene;
                }
                self.tokens.extend(u.tokens.into_iter().map(|t| (t.id, t)));
                self.marks.extend(u.marks.into_iter().map(|m| (m.id, m)));
                self.walls.extend(u.walls.into_iter().map(|w| (w.id, w)));
                self.walls.retain(|w, _| !u.walls_gone.contains(w));
                assert!(u.lights.is_empty(), "luz é do mestre");
                self.tokens.retain(|t, _| !u.tokens_gone.contains(t));
                self.marks.retain(|m, _| !u.marks_gone.contains(m));
                if let Some(combat) = u.combat {
                    self.combat = combat;
                }
            }
        }

        pub(super) fn names(&self) -> Vec<Option<&str>> {
            let mut names: Vec<_> = self.tokens.values().map(|t| t.name.as_deref()).collect();
            names.sort();
            names
        }
    }

    pub(super) fn own(
        t: &mut Table,
        scene: SceneId,
        player: PlayerId,
        name: &str,
        at: Pt,
    ) -> TokenId {
        let id = t.add_tokens(scene, &[seed(name, 1)], at, false).unwrap()[0];
        let mut token = t.find_token(id).unwrap().clone();
        (token.owner, token.monster) = (Some(player), None);
        t.edit_token(token).unwrap();
        id
    }

    pub(super) fn map() -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        RgbImage::from_fn(1200, 600, |x, _| {
            image::Rgb(if x < 600 { [255, 0, 0] } else { [0, 0, 255] })
        })
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
        out.into_inner()
    }

    #[test]
    fn token_roles_follow_ownership_and_custom_kinds_privately() {
        let (mut t, _rx, _dir) = table();
        let scene = t.new_scene("Muralha").unwrap();
        let mut custom = seed("Sentinela", 1);
        custom.monster = None;
        custom.kind = Some(PresetKind::Monster);
        let mut npc = seed("Guia", 1);
        npc.kind = Some(PresetKind::Npc);
        let ids = t
            .add_tokens(
                scene,
                &[custom, npc, seed("Ogro", 1)],
                Pt::new(200, 200),
                true,
            )
            .unwrap();
        let mut token = t.find_token(ids[0]).unwrap().clone();
        let view = t.view_token(PersonId::Gm, &token);
        assert!(view.enemy && view.hidden && !view.player);
        assert!(!t.view_token(PersonId::Player(ANA), &token).enemy);
        assert!(
            !t.view_token(PersonId::Gm, t.find_token(ids[1]).unwrap())
                .enemy
        );
        assert!(
            t.view_token(PersonId::Gm, t.find_token(ids[2]).unwrap())
                .enemy
        );
        assert_eq!(t.seeds_of(&ids[..1])[0].kind, Some(PresetKind::Monster));
        token.owner = Some(ANA);
        let view = t.view_token(PersonId::Gm, &token);
        assert!(view.player && !view.enemy);
        token.owner = None;
        token.kind = Some(PresetKind::Npc);
        t.edit_token(token.clone()).unwrap();
        assert!(!t.view_token(PersonId::Gm, &token).enemy);

        // Uma cena salva antes das categorias continua abrindo.
        let mut old = serde_json::to_value(&token).unwrap();
        old.as_object_mut().unwrap().remove("kind");
        let recovered: Token = serde_json::from_value(old).unwrap();
        assert_eq!(recovered.kind, None);
        assert!(!t.view_token(PersonId::Gm, &recovered).enemy);
    }

    #[test]
    fn players_only_receive_what_they_may_see() {
        let (mut t, _rx, _dir) = table();
        let mut ana = join(&mut t, ANA, "Ana");
        let mut sees = Copy::default();
        sees.take(std::mem::take(&mut ana.shelf));
        let scene = t.new_scene("Covil").unwrap();
        let hero = own(&mut t, scene, ANA, "Lia", Pt::new(100, 100));
        let goblins = t
            .add_tokens(scene, &[seed("Goblin", 2)], Pt::new(1000, 1000), false)
            .unwrap();
        let spy = t
            .add_tokens(scene, &[seed("Espião", 1)], Pt::new(300, 100), true)
            .unwrap()[0];
        let early = drain(&mut ana);
        let board = |m: &HostMsg| matches!(m, HostMsg::Board(_));
        assert!(!early.iter().any(board), "nada antes de ativar a cena");

        t.activate(Some(scene)).unwrap();
        sees.take(drain(&mut ana));
        // O nome dos monstros não vai, e o oculto nem existe.
        assert_eq!(sees.names(), [None, None, Some("Lia")]);
        assert!(sees.tokens[&hero].mine && !sees.tokens[&goblins[0]].mine);
        assert_eq!(sees.tokens[&goblins[0]].life, LifeView::Bar(10));
        t.hurt(&[(goblins[0], 7)]).unwrap();
        t.set_life_rule(LifeRule::Hidden).unwrap();
        sees.take(drain(&mut ana));
        assert_eq!(sees.tokens[&goblins[0]].life, LifeView::Unknown);
        assert!(matches!(sees.tokens[&hero].life, LifeView::Number(_)));
        t.set_life_rule(LifeRule::Number).unwrap();
        sees.take(drain(&mut ana));
        let hurt = Life::full(20).hurt(7);
        assert_eq!(sees.tokens[&goblins[0]].life, LifeView::Number(hurt));

        // Névoa: o próprio token continua visível; os outros só no que foi revelado.
        let mut s = t.boards.scenes[&scene].clone();
        s.fogged = true;
        t.edit_scene(s).unwrap();
        sees.take(drain(&mut ana));
        assert_eq!(sees.names(), [Some("Lia")]);
        let open = FogShape::Rect(Pt::new(0, 0), Pt::new(500, 500));
        t.paint_fog(scene, &open, true).unwrap();
        t.hide_tokens(&[spy], false).unwrap();
        sees.take(drain(&mut ana));
        assert_eq!(sees.names(), [None, Some("Lia")]);
        t.activate(None).unwrap();
        sees.take(drain(&mut ana));
        assert!(sees.scene.is_none() && sees.tokens.is_empty());
    }

    #[test]
    fn players_move_only_their_own_tokens_and_only_in_the_open() {
        let (mut t, _rx, _dir) = table();
        let ana = join(&mut t, ANA, "Ana");
        let bia = join(&mut t, BIA, "Bia");
        let scene = t.new_scene("Covil").unwrap();
        let hero = own(&mut t, scene, ANA, "Lia", Pt::new(100, 100));
        let goblin = t
            .add_tokens(scene, &[seed("Goblin", 1)], Pt::new(400, 100), false)
            .unwrap()[0];
        let go = |t: &mut Table, a: &Admission, who, token, x, y| {
            let to = Pt::new(x, y);
            t.act_from(who, a.conn, Action::MoveToken { token, to })
        };
        let unknown = Err(Reject::Scene(SceneError::UnknownToken));
        assert_eq!(go(&mut t, &ana, ANA, hero, 200, 200), unknown, "não ativa");
        t.activate(Some(scene)).unwrap();
        assert_eq!(go(&mut t, &ana, ANA, hero, 200, 200), Ok(()));
        assert_eq!(t.find_token(hero).unwrap().at, Pt::new(175, 175));
        assert_eq!(go(&mut t, &ana, ANA, goblin, 200, 200), unknown);
        assert_eq!(go(&mut t, &bia, BIA, hero, 200, 200), unknown);
        assert_eq!(go(&mut t, &bia, BIA, TokenId(9), 200, 200), unknown);
        assert_eq!(
            go(&mut t, &ana, ANA, hero, -5, 200),
            Err(Reject::Scene(SceneError::Outside))
        );
        let mut s = t.boards.scenes[&scene].clone();
        s.fogged = true;
        t.edit_scene(s).unwrap();
        assert_eq!(
            go(&mut t, &ana, ANA, hero, 700, 700),
            Err(Reject::Scene(SceneError::Covered))
        );
        let shape = |x| Shape::Area {
            kind: crate::scene::AreaKind::Circle,
            from: Pt::new(x, 100),
            to: Pt::new(x + 100, 100),
        };
        let draw = |t: &mut Table, who, conn, hidden| {
            let (shape, color) = (shape(100), RED);
            let mark = Action::AddMark {
                shape,
                color,
                hidden,
            };
            t.act_from(who, conn, mark)
        };
        assert_eq!(
            draw(&mut t, ANA, ana.conn, false),
            Err(Reject::Scene(SceneError::Covered))
        );
        t.fill_fog(scene, true).unwrap();
        assert_eq!(draw(&mut t, ANA, ana.conn, false), Ok(()));
        assert_eq!(draw(&mut t, ANA, ana.conn, true), Err(Reject::GmOnly));
        let mark = *t.boards.marks.keys().next().unwrap();
        assert_eq!(
            t.act_from(BIA, bia.conn, Action::RemoveMark(mark)),
            Err(Reject::Scene(SceneError::UnknownMark))
        );
        // O oculto do mestre também não pode ser denunciado pela resposta.
        t.hide_tokens(&[hero], true).unwrap();
        assert_eq!(go(&mut t, &ana, ANA, hero, 200, 200), unknown);
    }

    #[test]
    fn the_map_leaves_only_in_revealed_pieces() {
        let (mut t, _rx, _dir) = table();
        let ana = join(&mut t, ANA, "Ana");
        let scene = t.new_scene("Covil").unwrap();
        t.set_map(scene, Some(&map())).unwrap();
        let mut s = t.boards.scenes[&scene].clone();
        s.fogged = true;
        t.edit_scene(s).unwrap();
        assert!(t.next_tile(ANA, ana.conn).is_none(), "cena não ativada");
        t.activate(Some(scene)).unwrap();
        assert!(t.next_tile(ANA, ana.conn).is_none(), "tudo coberto");
        let image = t.boards.scenes[&scene].map.unwrap();
        assert!(!t.may_see_image(ANA, ana.conn, image), "o original não sai");
        let body = format!("![m]({})", image.address());
        let doc = t.new_doc("Mapa", "").unwrap();
        t.save_body(doc, &body).unwrap();
        t.set_access(doc, Access::Everyone).unwrap();
        assert!(!t.may_see_image(ANA, ana.conn, image), "nem por documento");

        let open = FogShape::Rect(Pt::new(0, 0), Pt::new(100, 100));
        t.paint_fog(scene, &open, true).unwrap();
        let mut job = t.next_tile(ANA, ana.conn).unwrap();
        let tile = image::load_from_memory(&job.cut()).unwrap().into_rgb8();
        assert!(tile.get_pixel(50, 50)[0] > 200 && tile.get_pixel(200, 200)[0] < 20);
        // A névoa mudou no meio do caminho: o pedaço velho não pode sair.
        t.fill_fog(scene, false).unwrap();
        assert!(!t.take_tile(ANA, ana.conn, &job));
        t.undo().unwrap();
        let job = t.next_tile(ANA, ana.conn).unwrap();
        assert!(t.take_tile(ANA, ana.conn, &job));
        assert!(t.next_tile(ANA, ana.conn).is_none(), "não repete");
    }

    #[test]
    fn a_whole_combat_with_conditions_and_reconnection() {
        let (mut t, _rx, _dir) = table();
        let ana = join(&mut t, ANA, "Ana");
        let scene = t.new_scene("Covil").unwrap();
        t.activate(Some(scene)).unwrap();
        let hero = own(&mut t, scene, ANA, "Lia", Pt::new(100, 100));
        let goblins = t
            .add_tokens(scene, &[seed("Goblin", 3)], Pt::new(900, 900), false)
            .unwrap();
        let mut all = goblins.clone();
        all.push(hero);
        t.join_combat(scene, &all).unwrap();
        t.roll_initiative(true, false).unwrap();
        let initiative = |t: &Table, id| {
            let c = t.boards.combat.as_ref().unwrap();
            c.fighters
                .iter()
                .find(|f| f.token == id)
                .unwrap()
                .initiative
        };
        let first = initiative(&t, goblins[0]);
        assert!(first.is_some_and(|i| (3..=22).contains(&i)));
        assert!(goblins.iter().all(|g| initiative(&t, *g) == first), "grupo");
        assert_eq!(initiative(&t, hero), None, "a jogadora rola a dela");
        let roll = |id| Action::RollInitiative(id);
        assert!(t.act_from(ANA, ana.conn, roll(goblins[0])).is_err());
        t.act_from(ANA, ana.conn, roll(hero)).unwrap();
        assert!(t.act_from(ANA, ana.conn, roll(hero)).is_err(), "uma vez só");
        t.set_initiative(hero, Some(30)).unwrap();

        let poisoned = Condition {
            name: "Envenenado".into(),
            turns: Some(2),
        };
        t.set_condition(&[hero], &poisoned, true).unwrap();
        t.next_turn().unwrap();
        let turn = |t: &Table| {
            let c = t.boards.combat.as_ref().unwrap();
            (c.round, c.turn)
        };
        assert_eq!(turn(&t), (1, Some(hero)));

        // Cai e volta no meio da luta: recebe tudo de novo, na mesma vez.
        t.leave(ANA, ana.conn);
        let mut ana = join(&mut t, ANA, "Ana");
        let mut sees = Copy::default();
        sees.take(std::mem::take(&mut ana.shelf));
        let combat = sees.combat.as_ref().unwrap();
        assert_eq!((combat.round, combat.turn), (1, Some(hero)));
        assert_eq!((combat.fighters.len(), sees.tokens.len()), (4, 4));
        assert_eq!(
            combat.fighters[1].initiative, None,
            "a dos monstros não vai"
        );

        t.act_from(ANA, ana.conn, Action::EndTurn).unwrap();
        assert_eq!(t.find_token(hero).unwrap().conditions[0].turns, Some(1));
        assert_eq!(
            t.act_from(ANA, ana.conn, Action::EndTurn),
            Err(Reject::Scene(SceneError::NotYourTurn))
        );
        // Com o monstro da vez oculto, a jogadora só sabe que não é ela.
        t.hide_tokens(&goblins, true).unwrap();
        sees.take(drain(&mut ana));
        let combat = sees.combat.as_ref().unwrap();
        assert_eq!((combat.turn, combat.fighters.len()), (None, 1));
        for _ in 0..3 {
            t.next_turn().unwrap();
        }
        assert_eq!(turn(&t), (2, Some(hero)));
        t.next_turn().unwrap();
        assert!(t.find_token(hero).unwrap().conditions.is_empty());
        t.undo().unwrap();
        assert_eq!(turn(&t), (2, Some(hero)));
        assert_eq!(t.find_token(hero).unwrap().conditions.len(), 1);
        t.end_combat().unwrap();
        assert!(t.next_turn().is_err());
    }

    #[test]
    fn undo_and_redo_restore_the_board_and_the_sheet() {
        let (mut t, _rx, _dir) = table();
        let scene = t.new_scene("Covil").unwrap();
        let template = t
            .catalog
            .latest(crate::sheet::catalog::FIRST_SYSTEM)
            .unwrap()
            .reference();
        let new = Action::NewSheet {
            template,
            name: "Lia".into(),
            owner: Some(ANA),
        };
        t.store.save_player(ANA, "Ana").unwrap();
        let _ana = join(&mut t, ANA, "Ana");
        t.act(PersonId::Gm, new).unwrap();
        let sheet = *t.sheets.keys().next().unwrap();
        let hero = t.add_sheet_token(scene, sheet, Pt::new(100, 100)).unwrap();
        let life = |t: &Table| t.life_of(t.find_token(hero).unwrap()).unwrap().now;
        assert_eq!(life(&t), 10);
        t.hurt(&[(hero, 4)]).unwrap();
        assert_eq!(life(&t), 6, "o dano vai para a ficha");
        t.move_tokens(&[(hero, Pt::new(400, 400))]).unwrap();
        t.undo().unwrap();
        assert_eq!(t.find_token(hero).unwrap().at, Pt::new(105, 105));
        t.undo().unwrap();
        assert_eq!(life(&t), 10);
        t.redo().unwrap();
        t.redo().unwrap();
        assert_eq!((life(&t), t.find_token(hero).unwrap().at.x), (6, 385));
        t.undo().unwrap();
        t.undo().unwrap();
        t.undo().unwrap();
        assert!(t.find_token(hero).is_none());
        t.undo().unwrap();
        t.redo().unwrap();
        assert!(t.find_token(hero).is_some());
    }

    #[test]
    fn portraits_and_sheet_defaults_survive_without_placed_tokens() {
        let (mut t, _rx, _dir) = table();
        let scene = t.new_scene("Bosque").unwrap();
        let template = t
            .catalog
            .latest(crate::sheet::catalog::FIRST_SYSTEM)
            .unwrap()
            .reference();
        t.act(
            PersonId::Gm,
            Action::NewSheet {
                template,
                name: "Lia".into(),
                owner: None,
            },
        )
        .unwrap();
        let sheet = *t.sheets.keys().next().unwrap();
        let id = t.add_sheet_token(scene, sheet, Pt::new(100, 100)).unwrap();
        assert!(t.add_sheet_token(scene, sheet, Pt::new(500, 500)).is_err());
        let style = TokenStyle {
            size: Size::Large,
            look: crate::scene::Look {
                image: Some(t.add_portrait(&map()).unwrap()),
                color: [8, 50, 60],
            },
        };
        t.set_sheet_token(sheet, style).unwrap();
        assert_eq!(t.find_token(id).unwrap().look, style.look);
        t.delete_tokens(&[id]).unwrap();
        let mut npc = seed("Guarda", 1);
        npc.look.image = Some(t.add_portrait(&map()).unwrap());
        let preset = TokenPreset {
            kind: crate::scene::PresetKind::Npc,
            seed: npc,
        };
        let key = t.save_preset(None, preset.clone()).unwrap();
        let copy_dir = tempfile::tempdir().unwrap();
        let file = copy_dir.path().join("sala.moonlight");
        t.store.export(&file).unwrap();
        let imported = crate::store::import_room(&copy_dir.path().join("salas"), &file).unwrap();
        let copy = Store::open(&imported.path).unwrap();
        assert_eq!(copy.board().unwrap().library, *t.scene_list().library);
        assert!(
            copy.image(preset.seed.look.image.unwrap())
                .unwrap()
                .is_some()
        );
        let path = t.path().to_owned();
        drop(t);
        let (events, _rx) = Events::new(Arc::new(|| {}));
        let mut t = Table::new(
            Store::open(&path).unwrap(),
            events,
            Arc::new(Catalog::built_in()),
        )
        .unwrap();
        assert_eq!(t.scene_list().library.presets[&key], preset);
        for image in [preset.seed.look.image, style.look.image] {
            assert!(t.image(image.unwrap()).unwrap().is_some());
        }
        let id = t.add_sheet_token(scene, sheet, Pt::new(500, 500)).unwrap();
        let token = t.find_token(id).unwrap();
        assert_eq!((token.look, token.size), (style.look, style.size));
        t.delete_preset(key).unwrap();
        assert!(t.scene_list().library.presets.is_empty());
        t.delete_sheet(sheet).unwrap();
        assert!(t.scene_list().library.sheets.is_empty());
    }

    #[test]
    fn encounters_land_hidden_and_survive_reopening() {
        let (mut t, _rx, dir) = table();
        let scene = t.new_scene("Covil").unwrap();
        t.set_map(scene, Some(&map())).unwrap();
        let mut look = seed("Ogro", 1);
        look.size = Size::Large;
        look.look.image = Some(t.add_portrait(&map()).unwrap());
        let seeds = vec![seed("Goblin", 12), look];
        let group = t.save_encounter(None, "Emboscada", seeds.clone()).unwrap();
        assert!(t.save_encounter(None, "Vazio", vec![]).is_err());
        let placed = t.place_encounter(group, scene, Pt::new(600, 300)).unwrap();
        assert_eq!(placed.len(), 13);
        let tokens: Vec<_> = placed.iter().map(|id| t.find_token(*id).unwrap()).collect();
        assert!(tokens.iter().all(|t| t.hidden));
        assert_eq!(
            (&*tokens[0].name, &*tokens[11].name),
            ("Goblin 1", "Goblin 12")
        );
        for (i, a) in tokens.iter().enumerate() {
            for b in &tokens[i + 1..] {
                assert_ne!(a.at, b.at, "sem empilhar");
            }
        }
        assert_eq!(t.seeds_of(&placed), seeds);
        t.fill_fog(scene, true).unwrap();
        t.join_combat(scene, &placed).unwrap();
        t.activate(Some(scene)).unwrap();
        let before = t.view(PersonId::Gm);
        let path = t.path().to_owned();
        drop(t);

        let store = Store::open(&path).unwrap();
        let (events, _rx) = Events::new(Arc::new(|| {}));
        let t = Table::new(store, events, Arc::new(Catalog::built_in())).unwrap();
        assert!(before == t.view(PersonId::Gm), "volta igual");
        let images: Vec<_> = t.boards.images().collect();
        assert!(images.iter().all(|i| t.image(*i).unwrap().is_some()));
        drop(dir);
    }

    #[test]
    fn a_lost_map_and_a_deleted_scene_come_back() {
        let (mut t, _rx, _dir) = table();
        let mut ana = join(&mut t, ANA, "Ana");
        let scene = t.new_scene("Covil").unwrap();
        t.set_map(scene, Some(&map())).unwrap();
        let hero = own(&mut t, scene, ANA, "Lia", Pt::new(1100, 500));
        let mut s = t.boards.scenes[&scene].clone();
        (s.fogged, s.vision) = (true, true);
        t.edit_scene(s).unwrap();
        t.fill_fog(scene, true).unwrap();
        t.join_combat(scene, &[hero]).unwrap();
        t.activate(Some(scene)).unwrap();
        let wall = [Pt::new(600, 0), Pt::new(600, 600)];
        let kind = crate::light::WallKind::Wall;
        t.add_walls(scene, &wall, kind, false).unwrap();
        let before = t.view(PersonId::Gm);
        let seen = t.view(PersonId::Player(ANA));

        t.set_map(scene, None).unwrap();
        assert!(before != t.view(PersonId::Gm));
        t.undo().unwrap();
        assert!(before == t.view(PersonId::Gm), "o mapa voltou como era");
        t.redo().unwrap();
        assert_eq!(t.boards.scenes[&scene].map, None);
        t.undo().unwrap();

        t.delete_scene(scene).unwrap();
        assert!(t.view(PersonId::Gm) == View::default());
        let mut sees = Copy::default();
        sees.take(drain(&mut ana));
        assert!(sees.scene.is_none());
        t.undo().unwrap();
        assert!(before == t.view(PersonId::Gm), "a cena voltou inteira");
        assert!(seen == t.view(PersonId::Player(ANA)));
        // E está mesmo no arquivo.
        let path = t.path().to_owned();
        drop(t);
        let (events, _rx) = Events::new(Arc::new(|| {}));
        let store = Store::open(&path).unwrap();
        let t = Table::new(store, events, Arc::new(Catalog::built_in())).unwrap();
        assert!(before == t.view(PersonId::Gm));
        assert!(
            seen == t.view(PersonId::Player(ANA)),
            "e o que ela explorou"
        );
    }

    #[test]
    fn a_new_grid_fits_the_tokens_again_in_one_step() {
        let (mut t, _rx, _dir) = table();
        let scene = t.new_scene("Covil").unwrap();
        let ids = t
            .add_tokens(scene, &[seed("Goblin", 9)], Pt::new(1000, 1000), false)
            .unwrap();
        let places =
            |t: &Table| -> Vec<Pt> { ids.iter().map(|i| t.find_token(*i).unwrap().at).collect() };
        let before = places(&t);
        let mut s = t.boards.scenes[&scene].clone();
        s.grid.cell = 11000;
        let grid = s.grid;
        t.edit_scene(s).unwrap();
        let after = places(&t);
        for (i, at) in after.iter().enumerate() {
            assert_eq!(grid.snap(*at, Size::Medium), *at, "no meio da casa");
            assert!(!after[i + 1..].contains(at), "sem empilhar");
        }
        t.undo().unwrap();
        assert_eq!(places(&t), before);
        assert_eq!(t.boards.scenes[&scene].grid.cell, 7000);
    }

    #[test]
    fn a_whole_fight_with_custom_initiative() {
        let (mut t, _rx, _dir) = table();
        let template = Template::parse(
            r#"{
                "formato": 2,
                "id": "combate-teste",
                "versao": 1,
                "nome": "Combate de teste",
                "combate": {
                    "iniciativa": "iniciativa",
                    "ordem": "menor",
                    "cada_rodada": true,
                    "desempate": "agilidade",
                    "criatura": "1d10 - {iniciativa}",
                    "vida": "pv",
                    "vida_temp": "pv_temp"
                },
                "secoes": [{
                    "nome": "Combate",
                    "campos": [
                        {"id": "agilidade", "nome": "Agilidade", "tipo": "numero"},
                        {"id": "vigor", "nome": "Vigor", "tipo": "numero"},
                        {"id": "pv_max", "nome": "PV máximo", "tipo": "calculo", "formula": "8 + 3 * vigor"},
                        {"id": "pv", "nome": "PV", "tipo": "numero", "maximo": "pv_max"},
                        {"id": "pv_temp", "nome": "PV temporários", "tipo": "numero"},
                        {"id": "iniciativa", "nome": "Iniciativa", "tipo": "calculo", "formula": "agilidade", "rolagem": "1d10 - {iniciativa}"}
                    ]
                }]
            }"#,
        )
        .unwrap();
        let reference = template.reference();
        Arc::make_mut(&mut t.catalog).add(template);
        let ana = join(&mut t, ANA, "Ana");
        let scene = t.new_scene("Covil").unwrap();
        t.set_system(&reference.id).unwrap();
        assert!(t.set_system("nada").is_err());
        let rules = t.rules();
        assert!(rules.low_first && rules.each_round);
        assert!(!rules.conditions.iter().any(|c| c == "Enfeitiçado"));
        let new = Action::NewSheet {
            template: reference,
            name: "Íris".into(),
            owner: Some(ANA),
        };
        t.act(PersonId::Gm, new).unwrap();
        let sheet = *t.sheets.keys().next().unwrap();
        for (field, value) in [("agilidade", 4), ("vigor", 3), ("pv", 17)] {
            let change = Change::Field {
                field: field.into(),
                value: Value::Number(value),
            };
            let edit = Action::EditSheet { sheet, change };
            t.act_from(ANA, ana.conn, edit).unwrap();
        }
        let hero = t.add_sheet_token(scene, sheet, Pt::new(100, 100)).unwrap();
        let wolves = t
            .add_tokens(scene, &[seed("Lobo", 2)], Pt::new(900, 900), false)
            .unwrap();
        t.activate(Some(scene)).unwrap();
        let life = |t: &Table| t.life_of(t.find_token(hero).unwrap()).unwrap();
        assert_eq!(
            (life(&t).now, life(&t).max),
            (17, 17),
            "8 + 3 por ponto de Vigor"
        );
        t.join_combat(scene, &[wolves[0], hero, wolves[1]]).unwrap();
        assert_eq!(t.modifier(t.find_token(hero).unwrap()), 4);
        t.roll_initiative(true, false).unwrap();
        t.act_from(ANA, ana.conn, Action::RollInitiative(hero))
            .unwrap();
        let rolls = t.store.visible(PersonId::Gm, 0, 99).unwrap();
        let exprs = rolls.iter().filter_map(|e| match &e.body {
            Body::Roll(roll) => Some((roll.expr.clone(), roll.label.clone().unwrap())),
            _ => None,
        });
        let exprs: Vec<_> = exprs.collect();
        assert!(
            exprs.contains(&("1d10-4".into(), "Íris: Iniciativa".into())),
            "{exprs:?}"
        );
        assert!(
            exprs.iter().all(|(e, _)| e.starts_with("1d10")),
            "nada de d20"
        );

        t.set_initiative(hero, Some(-2)).unwrap();
        t.set_initiative(wolves[0], Some(5)).unwrap();
        t.set_initiative(wolves[1], Some(3)).unwrap();
        let order = |t: &Table| -> Vec<TokenId> {
            let c = t.boards.combat.as_ref().unwrap();
            c.fighters.iter().map(|f| f.token).collect()
        };
        assert_eq!(
            order(&t),
            [hero, wolves[1], wolves[0]],
            "o menor age primeiro"
        );
        for _ in 0..3 {
            t.next_turn().unwrap();
        }
        let combat = |t: &Table| t.view(PersonId::Player(ANA)).combat.unwrap();
        assert_eq!(
            (combat(&t).turn, combat(&t).waiting),
            (Some(wolves[0]), false)
        );
        t.next_turn().unwrap();
        // Rodada nova: os lobos já rolaram; falta ela.
        let now = combat(&t);
        assert_eq!((now.round, now.turn, now.waiting), (2, None, true));
        assert_eq!(now.label, "Iniciativa");
        let c = t.boards.combat.clone().unwrap();
        for f in &c.fighters {
            assert_eq!(f.initiative.is_none(), f.token == hero);
        }
        t.act_from(ANA, ana.conn, Action::RollInitiative(hero))
            .unwrap();
        t.next_turn().unwrap();
        assert!(combat(&t).turn.is_some());
        t.undo().unwrap();
        assert!(combat(&t).waiting);
        // O dano passa antes pelos PV temporários.
        let change = Change::Field {
            field: "pv_temp".into(),
            value: Value::Number(3),
        };
        t.act(PersonId::Gm, Action::EditSheet { sheet, change })
            .unwrap();
        t.hurt(&[(hero, 5)]).unwrap();
        assert_eq!((life(&t).now, life(&t).temp), (15, 0));
    }
}
