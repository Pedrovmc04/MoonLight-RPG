//! Cenas: grade, medidas, névoa, tokens e desenhos. Só contas e regras; quem guarda e
//! distribui é a mesa.
//!
//! Posições são pontos inteiros da imagem do mapa, então mudar a grade não move nada.

use std::hash::{DefaultHasher, Hash, Hasher};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    docs::ImageId,
    light::{Ambient, Glow, Light, LightId, Sight, Wall, WallId},
    model::{PersonId, PlayerId, clean_name},
    sheet::SheetId,
};

pub const MAX_SCENES: usize = 200;
pub const MAX_TOKENS: usize = 500;
pub const MAX_MARKS: usize = 500;
/// Desenhos que cada jogador mantém em uma cena.
pub const MAX_PLAYER_MARKS: usize = 60;
pub const MAX_ENCOUNTERS: usize = 300;
pub const MAX_NAME: usize = 60;
pub const MAX_POINTS: usize = 600;
pub const MAX_CONDITIONS: usize = 20;
pub const MAX_LIFE: i32 = 99_999;
pub const MAX_MARK_TEXT: usize = 200;
/// Quantos iguais entram de uma vez.
pub const MAX_COUNT: u8 = 50;
/// Cena sem imagem, em pontos.
pub const BLANK: (u32, u32) = (2800, 2100);
pub const MAX_SIDE: u32 = 8192;
/// Pontos de um mapa: além disso, a memória de cada computador sofre.
pub const MAX_MAP_PIXELS: u64 = 36_000_000;
pub const MAX_MAP_BYTES: usize = 30 * 1024 * 1024;
/// Lado dos pedaços em que o mapa viaja.
pub const TILE: u32 = 512;
/// Divisões da névoa no lado maior do mapa.
const FOG_SIDE: u32 = 512;

macro_rules! ids {
    ($($name:ident),*) => {$(
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord,
            serde::Serialize, serde::Deserialize,
        )]
        pub struct $name(pub u64);

        impl $name {
            pub fn random() -> Self {
                Self(rand::random())
            }
        }
    )*};
}
pub(crate) use ids;
ids!(SceneId, TokenId, MarkId, EncounterId, PresetId);

#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
pub enum SceneError {
    #[error("Há uma parede no caminho. Contorne em trechos menores.")]
    Blocked,
    #[error("A porta está trancada.")]
    Locked,
    #[error("Chegue mais perto da porta.")]
    TooFar,
    #[error("Esta parede ou luz não existe mais.")]
    UnknownWall,
    #[error("Escolha um nome de 1 a {MAX_NAME} caracteres.")]
    BadName,
    #[error("Esta cena não existe mais.")]
    UnknownScene,
    #[error("Este token não existe mais.")]
    UnknownToken,
    #[error("Este desenho não existe mais.")]
    UnknownMark,
    #[error("Este encontro não existe mais.")]
    UnknownEncounter,
    #[error("Este lugar fica fora do mapa.")]
    Outside,
    #[error("Esta parte do mapa ainda não foi revelada.")]
    Covered,
    #[error("Você chegou ao limite desta cena. Apague algo antes.")]
    TooMany,
    #[error("Um dos valores está fora do que o programa aceita.")]
    BadValue,
    #[error("Não é a sua vez.")]
    NotYourTurn,
    #[error("O combate não está aberto.")]
    NoCombat,
    #[error("Ponha alguém no combate antes.")]
    EmptyCombat,
    #[error("O mapa precisa ser PNG ou JPEG de até {} MB, {MAX_SIDE} pontos de lado e {} milhões de pontos no total.", MAX_MAP_BYTES / 1024 / 1024, MAX_MAP_PIXELS / 1_000_000)]
    BadMap,
    #[error("A imagem não pôde ser lida.")]
    BadImage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Pt {
    pub x: i32,
    pub y: i32,
}

impl Pt {
    pub fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    fn round(x: f64, y: f64) -> Self {
        Self::new(x.round() as i32, y.round() as i32)
    }

    pub fn distance(self, other: Self) -> f64 {
        let (dx, dy) = self.to(other);
        dx.hypot(dy)
    }

    fn to(self, other: Self) -> (f64, f64) {
        (
            f64::from(other.x) - f64::from(self.x),
            f64::from(other.y) - f64::from(self.y),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum GridKind {
    None,
    #[default]
    Square,
    /// Hexágonos com a ponta para cima, alinhados em linhas.
    HexRows,
    /// Hexágonos com o lado reto para cima, alinhados em colunas.
    HexColumns,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Grid {
    pub kind: GridKind,
    /// Largura de uma casa em centésimos de ponto. Nos hexágonos, entre lados opostos.
    pub cell: u32,
    pub dx: i32,
    pub dy: i32,
}

impl Default for Grid {
    fn default() -> Self {
        Self {
            kind: GridKind::Square,
            cell: 7000,
            dx: 0,
            dy: 0,
        }
    }
}

impl Grid {
    pub const MIN_CELL: u32 = 800;
    pub const MAX_CELL: u32 = 100_000;

    pub fn fits(&self) -> bool {
        (Self::MIN_CELL..=Self::MAX_CELL).contains(&self.cell)
            && self.dx.unsigned_abs() <= MAX_SIDE
            && self.dy.unsigned_abs() <= MAX_SIDE
    }

    /// Lado de uma casa, em pontos do mapa.
    pub fn side(&self) -> f64 {
        f64::from(self.cell) / 100.0
    }

    /// Casa em que um ponto está. Nos hexágonos, coordenadas axiais.
    pub fn cell_of(&self, at: Pt) -> (i32, i32) {
        let c = self.side();
        let (x, y) = (f64::from(at.x - self.dx), f64::from(at.y - self.dy));
        let radius = c / 3f64.sqrt();
        let (q, r) = match self.kind {
            GridKind::None | GridKind::Square => {
                return ((x / c).floor() as i32, (y / c).floor() as i32);
            }
            GridKind::HexRows => {
                let r = y / (1.5 * radius);
                (x / c - r / 2.0, r)
            }
            GridKind::HexColumns => {
                let q = x / (1.5 * radius);
                (q, y / c - q / 2.0)
            }
        };
        // Arredonda no hexágono mais próximo, corrigindo o eixo que mais errou.
        let s = -q - r;
        let (mut rq, mut rr, rs) = (q.round(), r.round(), s.round());
        let (dq, dr, ds) = ((rq - q).abs(), (rr - r).abs(), (rs - s).abs());
        if dq > dr && dq > ds {
            rq = -rr - rs;
        } else if dr > ds {
            rr = -rq - rs;
        }
        (rq as i32, rr as i32)
    }

    pub fn center(&self, (q, r): (i32, i32)) -> Pt {
        let c = self.side();
        let radius = c / 3f64.sqrt();
        let (q, r) = (f64::from(q), f64::from(r));
        let (x, y) = match self.kind {
            GridKind::None | GridKind::Square => ((q + 0.5) * c, (r + 0.5) * c),
            GridKind::HexRows => ((q + r / 2.0) * c, 1.5 * radius * r),
            GridKind::HexColumns => (1.5 * radius * q, (r + q / 2.0) * c),
        };
        Pt::round(x + f64::from(self.dx), y + f64::from(self.dy))
    }

    /// Lugar mais próximo em que um token deste tamanho se encaixa.
    pub fn snap(&self, at: Pt, size: Size) -> Pt {
        match self.kind {
            GridKind::None => at,
            GridKind::HexRows | GridKind::HexColumns => self.center(self.cell_of(at)),
            GridKind::Square => {
                // Lado ímpar centra na casa; lado par, no cruzamento das linhas.
                let (step, half) = match size {
                    Size::Tiny => (self.side() / 2.0, 0.5),
                    Size::Large | Size::Gargantuan => (self.side(), 0.0),
                    _ => (self.side(), 0.5),
                };
                let fit = |v: i32, d: i32| {
                    let v = f64::from(v - d) / step;
                    ((v - half).round() + half) * step + f64::from(d)
                };
                Pt::round(fit(at.x, self.dx), fit(at.y, self.dy))
            }
        }
    }

    /// Casas entre dois pontos. Na grade quadrada, a diagonal conta como uma casa.
    pub fn steps(&self, a: Pt, b: Pt) -> f64 {
        let ((aq, ar), (bq, br)) = (self.cell_of(a), self.cell_of(b));
        let (dq, dr) = (bq - aq, br - ar);
        match self.kind {
            GridKind::None => a.distance(b) / self.side(),
            GridKind::Square => f64::from(dq.abs().max(dr.abs())),
            _ => f64::from((dq.abs() + dr.abs() + (dq + dr).abs()) / 2),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Unit {
    #[default]
    Meters,
    Feet,
}

/// Quanto mede uma casa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Scale {
    /// Em décimos da unidade: 15 é 1,5 m.
    pub tenths: u32,
    pub unit: Unit,
}

impl Default for Scale {
    fn default() -> Self {
        Self {
            tenths: 15,
            unit: Unit::Meters,
        }
    }
}

impl Scale {
    pub fn fits(&self) -> bool {
        (1..=1_000_000).contains(&self.tenths)
    }

    /// Casas em texto, como `4,5 m`.
    pub fn show(&self, cells: f64) -> String {
        let tenths = (cells * f64::from(self.tenths)).round() as i64;
        let unit = match self.unit {
            Unit::Meters => "m",
            Unit::Feet => "pés",
        };
        if tenths % 10 == 0 {
            format!("{} {unit}", tenths / 10)
        } else {
            format!("{},{} {unit}", tenths / 10, tenths % 10)
        }
    }
}

/// Distância acumulada, em casas, ao fim de cada trecho.
pub fn measure(grid: &Grid, path: &[Pt]) -> Vec<f64> {
    path.windows(2)
        .scan(0.0, |total, pair| {
            *total += grid.steps(pair[0], pair[1]);
            Some(*total)
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Size {
    Tiny,
    Small,
    #[default]
    Medium,
    Large,
    Huge,
    Gargantuan,
}

impl Size {
    pub const ALL: [Self; 6] = [
        Self::Tiny,
        Self::Small,
        Self::Medium,
        Self::Large,
        Self::Huge,
        Self::Gargantuan,
    ];

    /// Lado do espaço que ocupa, em casas.
    pub fn cells(self) -> f32 {
        match self {
            Self::Tiny => 0.5,
            Self::Small | Self::Medium => 1.0,
            Self::Large => 2.0,
            Self::Huge => 3.0,
            Self::Gargantuan => 4.0,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Tiny => "Miúdo",
            Self::Small => "Pequeno",
            Self::Medium => "Médio",
            Self::Large => "Grande",
            Self::Huge => "Enorme",
            Self::Gargantuan => "Imenso",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scene {
    pub id: SceneId,
    /// Só o mestre vê: o nome poderia contar o que vem pela frente.
    pub name: String,
    pub order: u32,
    pub map: Option<ImageId>,
    pub width: u32,
    pub height: u32,
    pub grid: Grid,
    pub scale: Scale,
    pub fogged: bool,
    /// Cada jogador só vê o que os tokens dele alcançam.
    #[serde(default)]
    pub vision: bool,
    #[serde(default)]
    pub ambient: Ambient,
    /// Os jogadores veem o que qualquer token de jogador vê.
    #[serde(default)]
    pub shared: bool,
}

impl Scene {
    pub fn new(name: &str, order: u32) -> Result<Self, SceneError> {
        Ok(Self {
            id: SceneId::random(),
            name: clean_name(name, MAX_NAME).ok_or(SceneError::BadName)?,
            order,
            map: None,
            width: BLANK.0,
            height: BLANK.1,
            grid: Grid::default(),
            scale: Scale::default(),
            fogged: false,
            vision: false,
            ambient: Ambient::default(),
            shared: false,
        })
    }

    pub fn holds(&self, at: Pt) -> bool {
        (0..=self.width as i32).contains(&at.x) && (0..=self.height as i32).contains(&at.y)
    }

    pub fn fits(&self) -> bool {
        clean_name(&self.name, MAX_NAME).as_deref() == Some(&self.name)
            && (1..=MAX_SIDE).contains(&self.width)
            && (1..=MAX_SIDE).contains(&self.height)
            && self.grid.fits()
            && self.scale.fits()
    }
}

/// Aparência de um token: imagem, ou a inicial sobre uma cor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Look {
    pub image: Option<ImageId>,
    pub color: [u8; 3],
}

impl Default for Look {
    fn default() -> Self {
        Self {
            image: None,
            color: [0xB0, 0x3A, 0x3A],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Life {
    pub now: i32,
    pub max: i32,
    pub temp: i32,
}

impl Life {
    pub fn full(max: i32) -> Self {
        Self {
            now: max,
            max,
            temp: 0,
        }
    }

    pub fn fits(&self) -> bool {
        (0..=MAX_LIFE).contains(&self.now)
            && (1..=MAX_LIFE).contains(&self.max)
            && (0..=MAX_LIFE).contains(&self.temp)
    }

    /// Dano, se positivo, tira antes a vida temporária; cura, se negativo, não passa do
    /// máximo.
    pub fn hurt(mut self, amount: i32) -> Self {
        if amount > 0 {
            let soaked = amount.min(self.temp);
            self.temp -= soaked;
            self.now = (self.now - (amount - soaked)).max(0);
        } else {
            self.now = self.now.saturating_sub(amount).min(self.max.max(self.now));
        }
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Condition {
    pub name: String,
    /// Turnos que ainda dura; `None` até alguém tirar.
    pub turns: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Token {
    pub id: TokenId,
    pub scene: SceneId,
    pub name: String,
    /// Os jogadores leem o nome.
    pub named: bool,
    pub at: Pt,
    pub size: Size,
    pub look: Look,
    /// Camada do mestre.
    pub hidden: bool,
    /// Com ficha, dono, vida e iniciativa vêm dela.
    pub sheet: Option<SheetId>,
    pub owner: Option<PlayerId>,
    pub life: Option<Life>,
    pub armor: Option<i32>,
    pub initiative: i32,
    pub conditions: Vec<Condition>,
    /// Entrada da biblioteca de onde veio. Nunca vai aos jogadores.
    pub monster: Option<String>,
    /// Categoria escolhida pelo mestre, independente da ficha do bestiário.
    #[serde(default)]
    pub kind: Option<PresetKind>,
    #[serde(default)]
    pub sight: Sight,
    /// Tocha ou outra luz que ele leva.
    #[serde(default)]
    pub glow: Option<Glow>,
}

impl Token {
    pub fn fits(&self) -> bool {
        let condition = |c: &Condition| {
            clean_name(&c.name, MAX_NAME).as_deref() == Some(&c.name)
                && c.turns.is_none_or(|t| (1..=1000).contains(&t))
        };
        clean_name(&self.name, MAX_NAME).as_deref() == Some(&self.name)
            && self.life.is_none_or(|l| l.fits())
            && self.armor.is_none_or(|a| (0..=99).contains(&a))
            && (-99..=99).contains(&self.initiative)
            && self.conditions.len() <= MAX_CONDITIONS
            && self.conditions.iter().all(condition)
            && self.monster.as_ref().is_none_or(|m| m.len() <= 80)
            && self.sight.fits()
            && self.glow.is_none_or(|g| g.fits())
    }
}

/// Modelos do mestre guardados na sala. Só o token colocado em cena vai à rede.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenLibrary {
    pub presets: std::collections::BTreeMap<PresetId, TokenPreset>,
    pub sheets: std::collections::BTreeMap<SheetId, TokenStyle>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PresetKind {
    Npc,
    Monster,
}

impl PresetKind {
    /// As salas antigas só registravam o vínculo com o bestiário.
    pub fn resolve(kind: Option<Self>, monster: Option<&str>) -> Self {
        kind.unwrap_or(if monster.is_some() {
            Self::Monster
        } else {
            Self::Npc
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenPreset {
    pub kind: PresetKind,
    pub seed: Seed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenStyle {
    pub size: Size,
    pub look: Look,
}

/// Um tipo de token pronto para entrar em cena, com a quantidade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seed {
    pub name: String,
    pub count: u8,
    pub size: Size,
    pub look: Look,
    pub life: Option<Life>,
    pub armor: Option<i32>,
    pub initiative: i32,
    pub monster: Option<String>,
    #[serde(default)]
    pub kind: Option<PresetKind>,
}

impl Seed {
    pub fn token(&self, scene: SceneId, name: String, at: Pt, hidden: bool) -> Token {
        Token {
            id: TokenId::random(),
            scene,
            name,
            named: false,
            at,
            size: self.size,
            look: self.look,
            hidden,
            sheet: None,
            owner: None,
            life: self.life,
            armor: self.armor,
            initiative: self.initiative,
            conditions: Vec::new(),
            monster: self.monster.clone(),
            kind: self.kind,
            sight: Sight::default(),
            glow: None,
        }
    }

    pub fn fits(&self) -> bool {
        // Sobra lugar para o número no fim do nome.
        (1..=MAX_COUNT).contains(&self.count)
            && self.name.chars().count() <= MAX_NAME - 4
            && self
                .token(SceneId(0), self.name.clone(), Pt::default(), true)
                .fits()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Encounter {
    pub id: EncounterId,
    pub name: String,
    pub seeds: Vec<Seed>,
}

impl Encounter {
    pub fn fits(&self) -> bool {
        let total: usize = self.seeds.iter().map(|s| usize::from(s.count)).sum();
        clean_name(&self.name, MAX_NAME).as_deref() == Some(&self.name)
            && !self.seeds.is_empty()
            && total <= 100
            && self.seeds.iter().all(Seed::fits)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AreaKind {
    Circle,
    /// Tão largo quanto a distância até a origem.
    Cone,
    /// Uma casa de largura.
    Line,
    Square,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Shape {
    Free(Vec<Pt>),
    Area { kind: AreaKind, from: Pt, to: Pt },
    Text { at: Pt, text: String },
}

impl Shape {
    /// Pontos que dizem onde o desenho está. A névoa é conferida em todos.
    pub fn anchors(&self) -> &[Pt] {
        match self {
            Self::Free(points) => points,
            Self::Area { from, .. } | Self::Text { at: from, .. } => std::slice::from_ref(from),
        }
    }

    pub fn cleaned(self) -> Option<Self> {
        let near =
            |p: &Pt| p.x.unsigned_abs() <= 2 * MAX_SIDE && p.y.unsigned_abs() <= 2 * MAX_SIDE;
        Some(match self {
            Self::Free(points) => {
                if !(2..=MAX_POINTS).contains(&points.len()) || !points.iter().all(near) {
                    return None;
                }
                Self::Free(points)
            }
            Self::Area { from, to, .. } if from == to || !near(&from) || !near(&to) => return None,
            Self::Area { .. } => self,
            Self::Text { at, text } => Self::Text {
                at: near(&at).then_some(at)?,
                text: clean_name(&text, MAX_MARK_TEXT)?,
            },
        })
    }

    /// Se a área pega este ponto. Só faz sentido em áreas.
    pub fn covers(&self, grid: &Grid, at: Pt) -> bool {
        let Self::Area { kind, from, to } = self else {
            return false;
        };
        let (ax, ay) = from.to(*to);
        let (px, py) = from.to(at);
        let length = ax.hypot(ay);
        let along = (px * ax + py * ay) / length;
        let aside = ((px * ay - py * ax) / length).abs();
        match kind {
            AreaKind::Circle => px.hypot(py) <= length,
            AreaKind::Cone => (0.0..=length).contains(&along) && aside <= along / 2.0,
            AreaKind::Line => (0.0..=length).contains(&along) && aside <= grid.side() / 2.0,
            AreaKind::Square => {
                let side = ax.abs().max(ay.abs());
                let inside = |p: f64, a: f64| (0.0..=side).contains(&(p * a.signum()));
                inside(px, ax) && inside(py, ay)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub id: MarkId,
    pub scene: SceneId,
    pub author: PersonId,
    pub shape: Shape,
    pub color: [u8; 3],
    pub hidden: bool,
}

/// O que o mestre pinta na névoa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FogShape {
    Brush { points: Vec<Pt>, radius: u32 },
    Rect(Pt, Pt),
    Circle { center: Pt, radius: u32 },
    Polygon(Vec<Pt>),
}

/// Máscara do que já foi revelado: um bit por quadradinho do mapa.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Fog {
    width: u32,
    height: u32,
    step: u32,
    bits: Vec<u64>,
}

impl std::fmt::Debug for Fog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Fog({}x{}, passo {})",
            self.width, self.height, self.step
        )
    }
}

impl Fog {
    /// Tudo coberto.
    pub fn new(scene_width: u32, scene_height: u32) -> Self {
        let step = scene_width.max(scene_height).div_ceil(FOG_SIDE).max(1);
        let (width, height) = (scene_width.div_ceil(step), scene_height.div_ceil(step));
        Self {
            width,
            height,
            step,
            bits: vec![0; (width as usize * height as usize).div_ceil(64)],
        }
    }

    /// Largura e altura em quadradinhos, e o lado de cada um em pontos do mapa.
    pub fn size(&self) -> (u32, u32, u32) {
        (self.width, self.height, self.step)
    }

    fn at(&self, x: u32, y: u32) -> usize {
        y as usize * self.width as usize + x as usize
    }

    pub fn is_open(&self, x: u32, y: u32) -> bool {
        x < self.width && y < self.height && {
            let i = self.at(x, y);
            self.bits[i / 64] >> (i % 64) & 1 == 1
        }
    }

    fn set(&mut self, x: u32, y: u32, open: bool) {
        let i = self.at(x, y);
        if open {
            self.bits[i / 64] |= 1 << (i % 64);
        } else {
            self.bits[i / 64] &= !(1 << (i % 64));
        }
    }

    pub fn shows(&self, at: Pt) -> bool {
        let cell = |v: i32, max: u32| {
            u32::try_from(v)
                .ok()
                .map(|v| (v / self.step).min(max.saturating_sub(1)))
        };
        cell(at.x, self.width)
            .zip(cell(at.y, self.height))
            .is_some_and(|(x, y)| self.is_open(x, y))
    }

    /// Continua aberto só o que também está aberto na outra.
    pub fn keep(&mut self, other: &Self) {
        for (bits, more) in self.bits.iter_mut().zip(&other.bits) {
            *bits &= more;
        }
    }

    /// Abre onde `open` disser.
    pub fn reveal(&mut self, open: impl Fn(u32, u32) -> bool) {
        for y in 0..self.height {
            for x in 0..self.width {
                if open(x, y) {
                    self.set(x, y, true);
                }
            }
        }
    }

    pub fn fill(&mut self, open: bool) {
        for y in 0..self.height {
            for x in 0..self.width {
                self.set(x, y, open);
            }
        }
    }

    pub fn paint(&mut self, shape: &FogShape, open: bool) {
        let reach = |points: &[Pt], radius: f64| {
            let xs = || points.iter().map(|p| f64::from(p.x));
            let ys = || points.iter().map(|p| f64::from(p.y));
            [
                xs().fold(f64::MAX, f64::min) - radius,
                ys().fold(f64::MAX, f64::min) - radius,
                xs().fold(f64::MIN, f64::max) + radius,
                ys().fold(f64::MIN, f64::max) + radius,
            ]
        };
        match shape {
            FogShape::Brush { points, radius } => {
                let radius = f64::from(*radius);
                let dot = [points.first().copied().unwrap_or_default(); 2];
                let pairs: Vec<&[Pt]> = if points.len() < 2 {
                    vec![&dot]
                } else {
                    points.windows(2).collect()
                };
                for pair in pairs {
                    let (dx, dy) = pair[0].to(pair[1]);
                    let length = (dx * dx + dy * dy).max(1e-9);
                    let (ox, oy) = (f64::from(pair[0].x), f64::from(pair[0].y));
                    self.paint_where(reach(pair, radius), open, |x, y| {
                        let t = (((x - ox) * dx + (y - oy) * dy) / length).clamp(0.0, 1.0);
                        (x - ox - t * dx).hypot(y - oy - t * dy) <= radius
                    });
                }
            }
            FogShape::Rect(a, b) => self.paint_where(reach(&[*a, *b], 0.0), open, |_, _| true),
            FogShape::Circle { center, radius } => {
                let radius = f64::from(*radius);
                let (cx, cy) = (f64::from(center.x), f64::from(center.y));
                self.paint_where(reach(&[*center], radius), open, |x, y| {
                    (x - cx).hypot(y - cy) <= radius
                });
            }
            FogShape::Polygon(points) if points.len() >= 3 => {
                self.paint_where(reach(points, 0.0), open, |x, y| {
                    let mut inside = false;
                    for (i, a) in points.iter().enumerate() {
                        let b = points[(i + 1) % points.len()];
                        let (ax, ay) = (f64::from(a.x), f64::from(a.y));
                        let (bx, by) = (f64::from(b.x), f64::from(b.y));
                        if (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax {
                            inside = !inside;
                        }
                    }
                    inside
                });
            }
            FogShape::Polygon(_) => {}
        }
    }

    /// Muda os quadradinhos cujo centro passa no teste, dentro dos limites dados.
    fn paint_where(
        &mut self,
        [x0, y0, x1, y1]: [f64; 4],
        open: bool,
        inside: impl Fn(f64, f64) -> bool,
    ) {
        let step = f64::from(self.step);
        let first = |v: f64| (v / step).floor().max(0.0) as u32;
        let last = |v: f64, max: u32| ((v / step).ceil().max(0.0) as u32).min(max);
        for y in first(y0)..last(y1, self.height) {
            for x in first(x0)..last(x1, self.width) {
                let (px, py) = ((f64::from(x) + 0.5) * step, (f64::from(y) + 0.5) * step);
                if px >= x0 && px <= x1 && py >= y0 && py <= y1 && inside(px, py) {
                    self.set(x, y, open);
                }
            }
        }
    }

    /// Comprimentos alternados de coberto e revelado, começando por coberto.
    pub fn runs(&self) -> Vec<u32> {
        let mut runs = vec![0];
        let mut open = false;
        for y in 0..self.height {
            for x in 0..self.width {
                if self.is_open(x, y) != open {
                    open = !open;
                    runs.push(0);
                }
                *runs.last_mut().expect("começa com um") += 1;
            }
        }
        runs
    }

    pub fn from_runs(scene_width: u32, scene_height: u32, runs: &[u32]) -> Option<Self> {
        if !(1..=MAX_SIDE).contains(&scene_width) || !(1..=MAX_SIDE).contains(&scene_height) {
            return None;
        }
        let mut fog = Self::new(scene_width, scene_height);
        let total = u64::from(fog.width) * u64::from(fog.height);
        if runs.iter().map(|r| u64::from(*r)).sum::<u64>() != total {
            return None;
        }
        let mut at = 0;
        for (i, run) in runs.iter().enumerate() {
            if i % 2 == 1 {
                for n in at..at + run {
                    fog.set(n % fog.width, n / fog.width, true);
                }
            }
            at += run;
        }
        Some(fog)
    }

    /// O que está revelado em um retângulo do mapa: nada, ou uma marca que muda com ele.
    fn mark_of(&self, [x0, y0, x1, y1]: [u32; 4]) -> Option<u64> {
        let mut hasher = DefaultHasher::new();
        let mut any = false;
        for y in y0 / self.step..y1.div_ceil(self.step).min(self.height) {
            for x in x0 / self.step..x1.div_ceil(self.step).min(self.width) {
                let open = self.is_open(x, y);
                any |= open;
                open.hash(&mut hasher);
            }
        }
        any.then(|| hasher.finish())
    }
}

/// Retângulo de um pedaço do mapa: início e fim, em pontos.
pub fn tile_rect(width: u32, height: u32, index: u32) -> Option<[u32; 4]> {
    let across = width.div_ceil(TILE);
    let (x, y) = (index % across * TILE, index / across * TILE);
    (y < height).then(|| [x, y, (x + TILE).min(width), (y + TILE).min(height)])
}

pub fn tile_count(width: u32, height: u32) -> u32 {
    width.div_ceil(TILE) * height.div_ceil(TILE)
}

/// Marca do conteúdo visível de um pedaço; `None` se a névoa cobre tudo.
pub fn tile_mark(fog: Option<&Fog>, rect: [u32; 4]) -> Option<u64> {
    fog.map_or(Some(0), |fog| fog.mark_of(rect))
}

/// Pedaço do mapa em JPEG, com tudo que a névoa cobre apagado antes de comprimir.
pub fn cut_tile(map: &image::RgbImage, fog: Option<&Fog>, rect: [u32; 4]) -> Vec<u8> {
    let [x0, y0, x1, y1] = rect;
    let tile = image::RgbImage::from_fn(x1 - x0, y1 - y0, |x, y| {
        let (x, y) = (x + x0, y + y0);
        let open = fog.is_none_or(|f| f.is_open(x / f.step, y / f.step));
        if open {
            *map.get_pixel(x, y)
        } else {
            image::Rgb([0; 3])
        }
    });
    // Mapas muito cheios de detalhe perdem um pouco de qualidade para caber na mensagem.
    for quality in [88, 70, 40, 10] {
        let mut bytes = Vec::new();
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality);
        if tile.write_with_encoder(encoder).is_ok() && bytes.len() <= 400 * 1024 {
            return bytes;
        }
    }
    Vec::new()
}

/// Tamanho de um mapa, se ele pode ser usado. Lê só o cabeçalho.
pub fn check_map(bytes: &[u8]) -> Result<(u32, u32), SceneError> {
    let (w, h) = crate::docs::image_size(bytes).ok_or(SceneError::BadMap)?;
    let fits = bytes.len() <= MAX_MAP_BYTES
        && (1..=MAX_SIDE).contains(&w)
        && (1..=MAX_SIDE).contains(&h)
        && u64::from(w) * u64::from(h) <= MAX_MAP_PIXELS;
    fits.then_some((w, h)).ok_or(SceneError::BadMap)
}

pub fn decode_map(bytes: &[u8]) -> Result<image::RgbImage, SceneError> {
    let size = check_map(bytes)?;
    let map = image::load_from_memory(bytes).map_err(|_| SceneError::BadImage)?;
    let map = map.into_rgb8();
    (map.dimensions() == size)
        .then_some(map)
        .ok_or(SceneError::BadImage)
}

/// Retrato de token: quadrado, pequeno e refeito do zero, sem os dados que câmeras e
/// programas escondem no arquivo.
pub fn portrait(bytes: &[u8]) -> Result<Vec<u8>, SceneError> {
    const SIDE: u32 = 256;
    crate::docs::check_image(bytes).map_err(|_| SceneError::BadImage)?;
    let image = image::load_from_memory(bytes).map_err(|_| SceneError::BadImage)?;
    let small = image.resize_to_fill(SIDE, SIDE, image::imageops::FilterType::Triangle);
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::from(small.into_rgba8())
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|_| SceneError::BadImage)?;
    Ok(out.into_inner())
}

/// Quanto os jogadores sabem da vida de quem não é deles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum LifeRule {
    Number,
    #[default]
    Bar,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LifeView {
    /// Não tem, ou não é da conta de quem olha.
    Unknown,
    /// De 0 a 10, arredondado para não dar a conta exata.
    Bar(u8),
    Number(Life),
}

impl LifeView {
    pub fn bar(life: Life) -> Self {
        // Só fica vazia quem está mesmo em zero.
        let tenth = (i64::from(life.now) * 10 + i64::from(life.max) - 1) / i64::from(life.max);
        Self::Bar(tenth.clamp(0, 10) as u8)
    }

    /// Fração cheia da barra.
    pub fn part(&self) -> Option<f32> {
        match self {
            Self::Unknown => None,
            Self::Bar(n) => Some(f32::from(*n) / 10.0),
            Self::Number(l) => Some((l.now as f32 / l.max.max(1) as f32).clamp(0.0, 1.0)),
        }
    }
}

/// Um token como uma pessoa pode vê-lo.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TokenView {
    pub id: TokenId,
    /// `None` quando o mestre não mostra o nome.
    pub name: Option<String>,
    pub at: Pt,
    pub size: Size,
    pub look: Look,
    pub life: LifeView,
    pub conditions: Vec<Condition>,
    /// Quem olha pode mover.
    pub mine: bool,
    /// Só para quem pode mover.
    pub sheet: Option<SheetId>,
    /// É de algum jogador.
    pub player: bool,
    /// Classificação local do mestre. Não revelar inimigos ao jogador.
    #[serde(skip)]
    pub enemy: bool,
    /// Só aparece para o mestre.
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MarkView {
    pub id: MarkId,
    pub shape: Shape,
    pub color: [u8; 3],
    pub mine: bool,
    pub hidden: bool,
}

/// A cena sem o nome e sem a imagem: ela chega em pedaços, só do que foi revelado.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SceneView {
    pub id: SceneId,
    pub map: Option<ImageId>,
    pub width: u32,
    pub height: u32,
    pub grid: Grid,
    pub scale: Scale,
    /// Ver [`Fog::runs`]; `None` sem névoa nem visão. Para o jogador, junta a névoa com o
    /// que ele já explorou.
    pub fog: Option<Vec<u32>>,
    /// Ver [`crate::light::Sheet::runs`]: o que se vê agora, e com quanta luz.
    pub light: Option<Vec<u32>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FighterView {
    pub token: TokenId,
    pub name: Option<String>,
    pub initiative: Option<i32>,
    pub mine: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CombatView {
    /// Zero antes de começar.
    pub round: u32,
    pub fighters: Vec<FighterView>,
    /// Quem está na vez; `None` se for alguém que esta pessoa não vê.
    pub turn: Option<TokenId>,
    /// Como o sistema chama a iniciativa.
    pub label: String,
    /// Rodada nova: falta alguém rolar de novo.
    pub waiting: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fighter {
    pub token: TokenId,
    pub initiative: Option<i32>,
    /// Desempata.
    pub modifier: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Combat {
    pub scene: SceneId,
    pub round: u32,
    pub turn: Option<TokenId>,
    pub fighters: Vec<Fighter>,
    /// O menor age primeiro. Vem do sistema da mesa, assim como a próxima.
    #[serde(default)]
    pub low_first: bool,
    /// Todos rolam de novo a cada rodada.
    #[serde(default)]
    pub each_round: bool,
}

impl Combat {
    pub fn new(scene: SceneId) -> Self {
        Self {
            scene,
            round: 0,
            turn: None,
            fighters: Vec::new(),
            low_first: false,
            each_round: false,
        }
    }

    /// Quem ainda não rolou fica no fim. No empate, o maior ajuste vem antes.
    pub fn sort(&mut self) {
        let low = self.low_first;
        self.fighters.sort_by_key(|f| {
            let place = f.initiative.map(|i| if low { i } else { -i });
            (place.is_none(), place, -f.modifier)
        });
    }

    /// Entre rodadas, esperando todos rolarem de novo.
    pub fn is_waiting(&self) -> bool {
        self.round > 0 && self.turn.is_none()
    }

    fn position(&self) -> Option<usize> {
        self.fighters
            .iter()
            .position(|f| Some(f.token) == self.turn)
    }

    pub fn advance(&mut self) {
        let next = match self.position() {
            Some(i) if i + 1 < self.fighters.len() => i + 1,
            Some(_) if self.each_round => {
                self.round += 1;
                self.turn = None;
                self.fighters.iter_mut().for_each(|f| f.initiative = None);
                return;
            }
            None if self.is_waiting() => 0,
            _ => {
                self.round += 1;
                0
            }
        };
        self.turn = self.fighters.get(next).map(|f| f.token);
    }

    pub fn go_back(&mut self) {
        // As rolagens da rodada anterior já se foram: só o desfazer volta.
        if self.is_waiting() || (self.each_round && self.position() == Some(0)) {
            return;
        }
        let last = match self.position() {
            Some(0) if self.round > 1 => {
                self.round -= 1;
                self.fighters.len() - 1
            }
            Some(i) => i.saturating_sub(1),
            None => 0,
        };
        self.turn = self.fighters.get(last).map(|f| f.token);
    }

    /// Tira alguém. Se era a vez dele, passa ao próximo.
    pub fn remove(&mut self, token: TokenId) {
        if self.turn == Some(token) && self.fighters.len() > 1 {
            self.advance();
        }
        self.fighters.retain(|f| f.token != token);
        if self.fighters.is_empty() {
            (self.turn, self.round) = (None, 0);
        }
    }
}

/// Mudanças no tabuleiro de uma pessoa. O que não mudou não vem.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardUpdate {
    /// `Some(None)`: não há cena. Uma cena de outro número começa vazia.
    pub scene: Option<Option<SceneView>>,
    pub tokens: Vec<TokenView>,
    pub tokens_gone: Vec<TokenId>,
    pub marks: Vec<MarkView>,
    pub marks_gone: Vec<MarkId>,
    /// Para os jogadores, só as portas à vista.
    pub walls: Vec<Wall>,
    pub walls_gone: Vec<WallId>,
    /// Só para o mestre.
    pub lights: Vec<Light>,
    pub lights_gone: Vec<LightId>,
    pub combat: Option<Option<CombatView>>,
}

impl BoardUpdate {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(kind: GridKind) -> Grid {
        Grid {
            kind,
            cell: 7000,
            dx: 10,
            dy: -20,
        }
    }

    #[test]
    fn tokens_snap_by_size_and_grid() {
        let g = grid(GridKind::Square);
        assert_eq!(g.snap(Pt::new(100, 70), Size::Medium), Pt::new(115, 85));
        assert_eq!(g.snap(Pt::new(100, 70), Size::Huge), Pt::new(115, 85));
        assert_eq!(g.snap(Pt::new(100, 70), Size::Large), Pt::new(80, 50));
        assert_eq!(g.snap(Pt::new(13, -16), Size::Tiny), Pt::new(28, -3));
        let free = grid(GridKind::None);
        assert_eq!(free.snap(Pt::new(3, 4), Size::Large), Pt::new(3, 4));
        for kind in [GridKind::HexRows, GridKind::HexColumns] {
            let g = grid(kind);
            for q in -5..5 {
                for r in -5..5 {
                    let center = g.center((q, r));
                    assert_eq!(g.cell_of(center), (q, r), "{kind:?}");
                    // Um pouco para o lado ainda é a mesma casa.
                    let near = Pt::new(center.x + 20, center.y - 15);
                    assert_eq!(g.snap(near, Size::Medium), center);
                }
            }
        }
    }

    #[test]
    fn distances_follow_each_grid() {
        let square = grid(GridKind::Square);
        let at = |q, r| square.center((q, r));
        // Três casas na diagonal, depois duas para o lado.
        assert_eq!(
            measure(&square, &[at(0, 0), at(3, 3), at(5, 3)]),
            [3.0, 5.0]
        );
        assert_eq!(Scale::default().show(5.0), "7,5 m");
        let feet = Scale {
            tenths: 50,
            unit: Unit::Feet,
        };
        assert_eq!(feet.show(5.0), "25 pés");
        for kind in [GridKind::HexRows, GridKind::HexColumns] {
            let hex = grid(kind);
            let to = |q, r| hex.steps(hex.center((0, 0)), hex.center((q, r)));
            assert_eq!(
                [to(3, 0), to(0, -2), to(2, -2), to(2, 2)],
                [3.0, 2.0, 2.0, 4.0]
            );
        }
        let free = grid(GridKind::None);
        assert_eq!(free.steps(Pt::new(0, 0), Pt::new(105, 0)), 1.5);
    }

    #[test]
    fn areas_cover_the_right_points() {
        let g = grid(GridKind::Square);
        let area = |kind| Shape::Area {
            kind,
            from: Pt::new(0, 0),
            to: Pt::new(100, 0),
        };
        let hits = |kind, x, y| area(kind).covers(&g, Pt::new(x, y));
        assert!(hits(AreaKind::Circle, -70, 70) && !hits(AreaKind::Circle, -80, 80));
        assert!(hits(AreaKind::Cone, 90, 44) && !hits(AreaKind::Cone, 50, 30));
        assert!(!hits(AreaKind::Cone, -10, 0));
        assert!(hits(AreaKind::Line, 50, 34) && !hits(AreaKind::Line, 50, 36));
        assert!(hits(AreaKind::Square, 99, 99) && !hits(AreaKind::Square, 101, 0));
    }

    #[test]
    fn fog_is_painted_and_travels_whole() {
        let mut fog = Fog::new(4096, 2048);
        assert_eq!(fog.size(), (512, 256, 8));
        assert_eq!(fog.runs(), [512 * 256]);
        fog.paint(&FogShape::Rect(Pt::new(0, 0), Pt::new(800, 400)), true);
        assert!(fog.shows(Pt::new(799, 399)) && !fog.shows(Pt::new(801, 10)));
        fog.paint(
            &FogShape::Circle {
                center: Pt::new(400, 200),
                radius: 50,
            },
            false,
        );
        assert!(!fog.shows(Pt::new(400, 200)) && fog.shows(Pt::new(400, 260)));
        let stroke = vec![Pt::new(2000, 1000), Pt::new(3000, 1000)];
        fog.paint(
            &FogShape::Brush {
                points: stroke,
                radius: 40,
            },
            true,
        );
        assert!(fog.shows(Pt::new(2500, 1030)) && !fog.shows(Pt::new(2500, 1060)));
        let triangle = [(3500, 0), (4000, 0), (3500, 500)].map(|(x, y)| Pt::new(x, y));
        fog.paint(&FogShape::Polygon(triangle.to_vec()), true);
        assert!(fog.shows(Pt::new(3600, 100)) && !fog.shows(Pt::new(3950, 450)));
        // Fora do mapa não quebra nada.
        fog.paint(&FogShape::Rect(Pt::new(-900, -900), Pt::new(-1, -1)), true);
        assert!(!fog.shows(Pt::new(-5, -5)));

        let runs = fog.runs();
        assert_eq!(Fog::from_runs(4096, 2048, &runs), Some(fog.clone()));
        assert_eq!(Fog::from_runs(4096, 2048, &runs[..1]), None);
        assert_eq!(Fog::from_runs(4096, 2048, &[u32::MAX, u32::MAX]), None);
        fog.fill(true);
        assert_eq!(fog.runs(), [0, 512 * 256]);
    }

    #[test]
    fn covered_parts_of_a_tile_are_erased() {
        // Mapa todo branco; só o canto esquerdo do segundo pedaço é revelado.
        let map = image::RgbImage::from_pixel(1200, 600, image::Rgb([255; 3]));
        let mut fog = Fog::new(1200, 600);
        fog.paint(&FogShape::Rect(Pt::new(512, 0), Pt::new(700, 512)), true);
        assert_eq!(tile_count(1200, 600), 6);
        let rect = |i| tile_rect(1200, 600, i).unwrap();
        assert_eq!(rect(5), [1024, 512, 1200, 600]);
        assert_eq!(tile_rect(1200, 600, 6), None);
        assert_eq!(tile_mark(Some(&fog), rect(0)), None);
        assert!(tile_mark(Some(&fog), rect(1)).is_some());
        let jpeg = cut_tile(&map, Some(&fog), rect(1));
        let tile = image::load_from_memory(&jpeg).unwrap().into_rgb8();
        assert!(tile.get_pixel(50, 50)[0] > 240);
        assert!(tile.get_pixel(300, 50)[0] < 10, "coberto virou preto");
    }

    #[test]
    fn damage_and_healing_respect_the_limits() {
        let life = Life {
            now: 20,
            max: 30,
            temp: 5,
        };
        let show = |l: Life| (l.now, l.temp);
        assert_eq!(show(life.hurt(3)), (20, 2));
        assert_eq!(show(life.hurt(12)), (13, 0));
        assert_eq!(show(life.hurt(99)), (0, 0));
        assert_eq!(show(life.hurt(-50)), (30, 5));
        assert_eq!(LifeView::bar(life), LifeView::Bar(7));
        assert_eq!(LifeView::bar(life.hurt(24)), LifeView::Bar(1));
        assert_eq!(LifeView::bar(life.hurt(99)), LifeView::Bar(0));
    }

    #[test]
    fn turns_go_around_and_back() {
        let mut c = Combat::new(SceneId(1));
        for (id, initiative, modifier) in [(1, Some(5), 0), (2, Some(18), 1), (3, Some(18), 4)] {
            c.fighters.push(Fighter {
                token: TokenId(id),
                initiative,
                modifier,
            });
        }
        c.sort();
        let order: Vec<_> = c.fighters.iter().map(|f| f.token.0).collect();
        assert_eq!(order, [3, 2, 1], "empate vai para o maior modificador");
        let turn = |c: &Combat| (c.round, c.turn.map(|t| t.0));
        c.advance();
        assert_eq!(turn(&c), (1, Some(3)));
        c.advance();
        c.remove(TokenId(2));
        assert_eq!(turn(&c), (1, Some(1)));
        c.advance();
        assert_eq!(turn(&c), (2, Some(3)));
        c.go_back();
        assert_eq!(turn(&c), (1, Some(1)));
        c.remove(TokenId(1));
        assert_eq!(turn(&c), (2, Some(3)));
        c.remove(TokenId(3));
        assert_eq!(turn(&c), (0, None));
    }
}
