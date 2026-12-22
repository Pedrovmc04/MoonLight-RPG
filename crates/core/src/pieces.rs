//! Peças da mesa: tabelas aleatórias, macros e baralhos. Quem sorteia é sempre a mesa, no
//! computador do mestre.

use std::collections::BTreeMap;

use rand::{Rng, RngExt, seq::SliceRandom};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    dice::Expr,
    model::{PersonId, PlayerId, clean_name, clean_text},
    scene::ids,
    sheet::{RollRef, SheetId},
};

pub const MAX_NAME: usize = 60;
pub const MAX_TABLES: usize = 300;
pub const MAX_ROWS: usize = 500;
pub const MAX_ROW_TEXT: usize = 500;
pub const MAX_WEIGHT: u32 = 1000;
/// Subtabelas seguidas em um sorteio. Também para as que apontam para si mesmas.
const MAX_DEPTH: usize = 8;
/// Macros de cada pessoa.
pub const MAX_MACROS: usize = 40;
pub const MAX_DECKS: usize = 50;
pub const MAX_CARDS: usize = 300;
pub const MAX_CARD_TEXT: usize = 300;
/// Cartas compradas de uma vez.
pub const MAX_DRAW: u32 = 20;

ids!(TableId, MacroId, DeckId);

#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
pub enum PieceError {
    #[error("Escolha um nome de 1 a {MAX_NAME} caracteres.")]
    BadName,
    #[error("Esta tabela não existe mais.")]
    UnknownTable,
    #[error("Esta macro não existe mais.")]
    UnknownMacro,
    #[error("Este baralho não existe mais.")]
    UnknownDeck,
    #[error("Já há peças demais desse tipo.")]
    TooMany,
    #[error("A tabela precisa de ao menos uma linha.")]
    NoRows,
    #[error("Linha {0}: escreva um texto ou escolha uma subtabela.")]
    EmptyRow(usize),
    #[error("Linha {0}: o texto passou de {MAX_ROW_TEXT} caracteres.")]
    LongRow(usize),
    #[error("Linha {0}: “{1}” não é uma rolagem que eu entenda.")]
    BadDice(usize, String),
    #[error("Use pesos de 1 a {MAX_WEIGHT}.")]
    BadWeight,
    #[error("Uma tabela tem no máximo {MAX_ROWS} linhas.")]
    TooManyRows,
    #[error("Um baralho tem de 1 a {MAX_CARDS} cartas.")]
    BadCards,
    #[error(
        "Carta {0}: use um nome de até {MAX_NAME} caracteres e um texto de até {MAX_CARD_TEXT}."
    )]
    BadCard(usize),
    #[error("O monte acabou. O mestre pode juntar o descarte.")]
    NoCards,
    #[error("Você não tem essa carta.")]
    NotYourCard,
    #[error("Só o mestre compra deste baralho.")]
    ClosedDeck,
}

type Result<T, E = PieceError> = std::result::Result<T, E>;

fn name(raw: &str) -> Result<String> {
    clean_name(raw, MAX_NAME).ok_or(PieceError::BadName)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RandomTable {
    pub id: TableId,
    pub name: String,
    /// Os jogadores também podem rolar.
    pub open: bool,
    pub rows: Vec<TableRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableRow {
    pub weight: u32,
    /// `{2d6}` no meio do texto vira o resultado da rolagem.
    pub text: String,
    pub sub: Option<TableId>,
}

impl Default for TableRow {
    fn default() -> Self {
        Self {
            weight: 1,
            text: String::new(),
            sub: None,
        }
    }
}

/// Pedaços de um texto com dados entre chaves.
fn pieces(text: &str) -> impl Iterator<Item = (bool, &str)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        if let Some(inner) = rest.strip_prefix('{')
            && let Some(end) = inner.find('}')
        {
            rest = &inner[end + 1..];
            return Some((true, &inner[..end]));
        }
        let start = usize::from(rest.starts_with('{'));
        let end = rest[start..].find('{').map_or(rest.len(), |i| i + start);
        let (plain, after) = rest.split_at(end);
        rest = after;
        Some((false, plain))
    })
}

impl RandomTable {
    pub fn new() -> Self {
        Self {
            id: TableId::random(),
            name: String::new(),
            open: false,
            rows: vec![TableRow::default(); 3],
        }
    }

    pub fn cleaned(mut self) -> Result<Self> {
        self.name = name(&self.name)?;
        if self.rows.is_empty() {
            return Err(PieceError::NoRows);
        }
        if self.rows.len() > MAX_ROWS {
            return Err(PieceError::TooManyRows);
        }
        for (i, row) in self.rows.iter_mut().enumerate() {
            if !(1..=MAX_WEIGHT).contains(&row.weight) {
                return Err(PieceError::BadWeight);
            }
            row.text = clean_text(&row.text).unwrap_or_default();
            if row.text.is_empty() && row.sub.is_none() {
                return Err(PieceError::EmptyRow(i + 1));
            }
            if row.text.chars().count() > MAX_ROW_TEXT {
                return Err(PieceError::LongRow(i + 1));
            }
            for (dice, text) in pieces(&row.text) {
                if dice && Expr::parse(text).is_err() {
                    return Err(PieceError::BadDice(i + 1, text.into()));
                }
            }
        }
        Ok(self)
    }

    fn pick(&self, rng: &mut (impl Rng + ?Sized)) -> Option<&TableRow> {
        let total: u32 = self.rows.iter().map(|r| r.weight).sum();
        let mut at = rng.random_range(0..total.max(1));
        self.rows.iter().find(|row| {
            let here = at < row.weight;
            at = at.saturating_sub(row.weight);
            here
        })
    }
}

impl Default for RandomTable {
    fn default() -> Self {
        Self::new()
    }
}

/// Sorteia uma linha e segue as subtabelas dela.
pub fn draw(
    tables: &BTreeMap<TableId, RandomTable>,
    first: TableId,
    rng: &mut (impl Rng + ?Sized),
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut next = Some(first);
    for _ in 0..MAX_DEPTH {
        let Some(row) = next.and_then(|id| tables.get(&id)?.pick(rng)) else {
            break;
        };
        if !row.text.is_empty() {
            let line = pieces(&row.text).map(|(dice, text)| match Expr::parse(text) {
                Ok(expr) if dice => expr.roll(rng).total.to_string(),
                _ => text.to_owned(),
            });
            lines.push(line.collect());
        }
        next = row.sub;
    }
    lines
}

/// Um botão que faz uma rolagem já montada. Não executa código nenhum.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Macro {
    pub id: MacroId,
    pub name: String,
    /// `None` para as do mestre. Quem decide é a mesa, não quem envia.
    pub owner: Option<PlayerId>,
    /// Do mestre, também para os jogadores.
    pub shared: bool,
    /// Só o mestre vê o resultado.
    pub secret: bool,
    pub does: MacroKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MacroKind {
    Dice(String),
    Sheet { sheet: SheetId, roll: RollRef },
    Table(TableId),
}

impl Macro {
    /// Do jeito que esta pessoa pode ter.
    pub fn cleaned(mut self, who: PersonId) -> Result<Self> {
        self.name = name(&self.name)?;
        if let MacroKind::Dice(expr) = &self.does
            && let Err(_) = Expr::parse(expr)
        {
            return Err(PieceError::BadDice(1, expr.chars().take(100).collect()));
        }
        if let MacroKind::Sheet {
            roll: RollRef::Field(id) | RollRef::Row { list: id, .. },
            ..
        } = &self.does
            && id.len() > 100
        {
            return Err(PieceError::UnknownMacro);
        }
        self.owner = match who {
            PersonId::Gm => None,
            PersonId::Player(id) => Some(id),
        };
        if self.owner.is_some() {
            (self.shared, self.secret) = (false, false);
        }
        if self.secret || matches!(self.does, MacroKind::Sheet { .. }) {
            self.shared = false;
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Card {
    pub name: String,
    pub text: String,
}

/// O que o mestre escreve em um baralho.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deck {
    pub id: DeckId,
    pub name: String,
    /// Os jogadores compram sozinhos.
    pub open: bool,
    pub cards: Vec<Card>,
    /// Posições em `cards`. A última do monte é a de cima.
    pile: Vec<u16>,
    discard: Vec<u16>,
    hands: Vec<(PersonId, Vec<u16>)>,
}

/// Um baralho como uma pessoa o vê: a mão dos outros aparece só para o mestre, e só a
/// quantidade.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeckView {
    pub id: DeckId,
    pub name: String,
    pub open: bool,
    pub left: u32,
    pub discarded: u32,
    pub hand: Vec<(u16, Card)>,
    pub others: Vec<(PersonId, u32)>,
}

impl Deck {
    pub fn new(name: &str, open: bool, cards: Vec<Card>) -> Result<Self> {
        let mut deck = Self {
            id: DeckId::random(),
            name: name.into(),
            open,
            cards,
            pile: Vec::new(),
            discard: Vec::new(),
            hands: Vec::new(),
        };
        deck.check()?;
        deck.gather();
        Ok(deck)
    }

    fn check(&mut self) -> Result<()> {
        self.name = name(&self.name)?;
        if self.cards.is_empty() || self.cards.len() > MAX_CARDS {
            return Err(PieceError::BadCards);
        }
        for (i, card) in self.cards.iter_mut().enumerate() {
            card.name = clean_name(&card.name, MAX_NAME).ok_or(PieceError::BadCard(i + 1))?;
            card.text = clean_text(&card.text).unwrap_or_default();
            if card.text.chars().count() > MAX_CARD_TEXT {
                return Err(PieceError::BadCard(i + 1));
            }
        }
        Ok(())
    }

    /// Troca nome e cartas. Se as cartas mudam, todas voltam para o monte.
    pub fn edit(&mut self, name: &str, open: bool, cards: Vec<Card>) -> Result<()> {
        let mut next = Self {
            name: name.into(),
            open,
            cards,
            ..self.clone()
        };
        next.check()?;
        if next.cards != self.cards {
            next.gather();
        }
        *self = next;
        Ok(())
    }

    /// Confere um baralho que veio de um arquivo: cada carta em um lugar só.
    pub fn fits(&self) -> bool {
        let hands = self.hands.iter().flat_map(|(_, h)| h);
        let mut all: Vec<u16> = self
            .pile
            .iter()
            .chain(&self.discard)
            .chain(hands)
            .copied()
            .collect();
        all.sort_unstable();
        let mut copy = self.clone();
        copy.check().is_ok()
            && copy == *self
            && all.iter().map(|i| usize::from(*i)).eq(0..self.cards.len())
    }

    /// Recolhe tudo e embaralha.
    pub fn gather(&mut self) {
        self.hands.clear();
        self.discard.clear();
        self.pile = (0..self.cards.len() as u16).collect();
        self.shuffle();
    }

    pub fn shuffle(&mut self) {
        self.pile.shuffle(&mut rand::rng());
    }

    /// O descarte volta para o monte. As mãos ficam.
    pub fn recycle(&mut self) {
        self.pile.append(&mut self.discard);
        self.shuffle();
    }

    pub fn deal(&mut self, to: PersonId, count: u32) -> Result<u32> {
        let count = count.clamp(1, MAX_DRAW) as usize;
        if self.pile.is_empty() {
            return Err(PieceError::NoCards);
        }
        let taken = self.pile.split_off(self.pile.len().saturating_sub(count));
        let number = taken.len() as u32;
        let taken = taken.into_iter().rev();
        match self.hands.iter_mut().find(|(who, _)| *who == to) {
            Some((_, hand)) => hand.extend(taken),
            None => self.hands.push((to, taken.collect())),
        }
        Ok(number)
    }

    /// Da mão para o descarte.
    pub fn spend(&mut self, who: PersonId, card: u16) -> Result<&Card> {
        let hand = self.hands.iter_mut().find(|(p, _)| *p == who);
        let (_, hand) = hand.ok_or(PieceError::NotYourCard)?;
        let at = hand.iter().position(|c| *c == card);
        hand.remove(at.ok_or(PieceError::NotYourCard)?);
        self.hands.retain(|(_, h)| !h.is_empty());
        self.discard.push(card);
        Ok(&self.cards[usize::from(card)])
    }

    pub fn view_for(&self, who: PersonId) -> DeckView {
        let hand = self.hands.iter().find(|(p, _)| *p == who);
        let hand = hand.into_iter().flat_map(|(_, h)| h);
        let others = self
            .hands
            .iter()
            .filter(|(p, _)| *p != who && who == PersonId::Gm);
        DeckView {
            id: self.id,
            name: self.name.clone(),
            open: self.open,
            left: self.pile.len() as u32,
            discarded: self.discard.len() as u32,
            hand: hand
                .map(|c| (*c, self.cards[usize::from(*c)].clone()))
                .collect(),
            others: others.map(|(p, h)| (*p, h.len() as u32)).collect(),
        }
    }

    /// Um jogador só sabe do baralho de que pode comprar ou de que tem cartas.
    pub fn is_known_to(&self, player: PlayerId) -> bool {
        self.open
            || self
                .hands
                .iter()
                .any(|(p, _)| *p == PersonId::Player(player))
    }
}

/// Cartas comuns, para começar um baralho.
pub fn french_cards() -> Vec<Card> {
    let suits = ["Copas", "Ouros", "Paus", "Espadas"];
    let ranks = [
        "Ás", "2", "3", "4", "5", "6", "7", "8", "9", "10", "Valete", "Dama", "Rei",
    ];
    let all = suits
        .iter()
        .flat_map(|s| ranks.iter().map(move |r| format!("{r} de {s}")));
    all.map(|name| Card {
        name,
        text: String::new(),
    })
    .collect()
}

/// Botões e tabelas que uma pessoa pode usar.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Desk {
    pub tables: Vec<(TableId, String)>,
    pub macros: Vec<Macro>,
    /// Baralhos que ela conhece. O que não está aqui, ela descarta.
    pub decks: Vec<DeckId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(name: &str, rows: &[(u32, &str, Option<TableId>)]) -> RandomTable {
        let rows = rows.iter().map(|(weight, text, sub)| TableRow {
            weight: *weight,
            text: (*text).into(),
            sub: *sub,
        });
        RandomTable {
            name: name.into(),
            rows: rows.collect(),
            ..RandomTable::new()
        }
    }

    #[test]
    fn weights_dice_and_subtables() {
        let loot = table("Saque", &[(1, "{2d4} moedas", None)]);
        let main = table(
            "Sala",
            &[(3, "vazia", None), (1, "com baú {", Some(loot.id))],
        );
        let id = main.id;
        let all = [main, loot].map(|t| (t.id, t.cleaned().unwrap()));
        let tables = BTreeMap::from(all);
        let mut full = 0;
        for _ in 0..4000 {
            let lines = draw(&tables, id, &mut rand::rng());
            if lines.len() == 2 {
                full += 1;
                let coins: i64 = lines[1].strip_suffix(" moedas").unwrap().parse().unwrap();
                assert!((2..=8).contains(&coins));
            } else {
                assert_eq!(lines, ["vazia"]);
            }
        }
        assert!((800..1200).contains(&full), "{full}");
    }

    #[test]
    fn a_table_that_points_to_itself_stops() {
        let mut t = table("Eco", &[(1, "eco", None)]);
        t.rows[0].sub = Some(t.id);
        let tables = BTreeMap::from([(t.id, t.clone())]);
        assert_eq!(draw(&tables, t.id, &mut rand::rng()).len(), MAX_DEPTH);
        assert!(draw(&tables, TableId(1), &mut rand::rng()).is_empty());
    }

    #[test]
    fn bad_tables_are_refused() {
        let refused = |t: RandomTable| t.cleaned().unwrap_err();
        assert_eq!(refused(table("  ", &[(1, "a", None)])), PieceError::BadName);
        assert_eq!(refused(table("a", &[])), PieceError::NoRows);
        assert_eq!(
            refused(table("a", &[(0, "a", None)])),
            PieceError::BadWeight
        );
        assert_eq!(
            refused(table("a", &[(1, " ", None)])),
            PieceError::EmptyRow(1)
        );
        let dice = table("a", &[(1, "ok {1d6}", None), (1, "{oi}", None)]);
        assert_eq!(refused(dice), PieceError::BadDice(2, "oi".into()));
    }

    #[test]
    fn cards_are_always_in_one_place() {
        let (ana, gm) = (PersonId::Player(PlayerId([1; 32])), PersonId::Gm);
        let mut deck = Deck::new("Comum", false, french_cards()).unwrap();
        assert!(deck.fits());
        assert_eq!(deck.deal(ana, 5), Ok(5));
        assert_eq!(deck.deal(gm, 2), Ok(2));
        let hand = deck.view_for(ana).hand;
        assert_eq!(
            deck.spend(gm, hand[0].0).err(),
            Some(PieceError::NotYourCard)
        );
        assert_eq!(deck.spend(ana, hand[0].0).unwrap(), &hand[0].1);
        assert_eq!(
            deck.spend(ana, hand[0].0).err(),
            Some(PieceError::NotYourCard)
        );
        let view = deck.view_for(ana);
        assert_eq!((view.left, view.discarded, view.hand.len()), (45, 1, 4));
        assert!(view.others.is_empty());
        assert_eq!(deck.view_for(gm).others, [(ana, 4)]);
        assert!(deck.fits());
        deck.recycle();
        assert_eq!(deck.view_for(ana).left, 46);
        while deck.deal(gm, 20).is_ok() {}
        assert_eq!(deck.deal(ana, 1), Err(PieceError::NoCards));
        assert!(deck.fits());
        // Mudar só o nome não recolhe as mãos; mudar as cartas recolhe.
        deck.edit("Outro", true, french_cards()).unwrap();
        assert_eq!(deck.view_for(ana).hand.len(), 4);
        deck.edit("Outro", true, french_cards()[1..].to_vec())
            .unwrap();
        assert_eq!((deck.view_for(ana).hand.len(), deck.pile.len()), (0, 51));
        deck.discard.push(3);
        assert!(!deck.fits());
    }
}
