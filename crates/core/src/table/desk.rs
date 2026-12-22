//! Tabelas, macros e baralhos na mesa: quem usa o quê e o que cada um recebe.

use std::{
    collections::{BTreeMap, HashMap},
    hash::{DefaultHasher, Hash, Hasher},
};

use super::{Event, GmError, Table};
use crate::{
    dice::{Expr, Mode},
    model::{Audience, Body, PersonId, PlayerId, Reject},
    pieces::{
        self, Card, Deck, DeckId, DeckView, Desk, MAX_DECKS, MAX_MACROS, MAX_TABLES, Macro,
        MacroId, MacroKind, PieceError, RandomTable, TableId,
    },
    protocol::HostMsg,
    store::{Store, StoreError},
};

const TABLE: &str = "tabela";
const MACRO: &str = "macro";
const DECK: &str = "baralho";

#[derive(Default)]
pub(super) struct Drawer {
    tables: BTreeMap<TableId, RandomTable>,
    macros: BTreeMap<MacroId, Macro>,
    decks: BTreeMap<DeckId, Deck>,
}

impl Drawer {
    pub(super) fn load(store: &Store) -> Result<Self, StoreError> {
        let tables = store.pieces::<RandomTable>(TABLE)?;
        let macros = store.pieces::<Macro>(MACRO)?;
        let decks = store.pieces::<Deck>(DECK)?;
        Ok(Self {
            tables: tables.into_iter().map(|t| (t.id, t)).collect(),
            macros: macros.into_iter().map(|m| (m.id, m)).collect(),
            decks: decks
                .into_iter()
                .filter(Deck::fits)
                .map(|d| (d.id, d))
                .collect(),
        })
    }
}

/// Confere e copia as peças de uma sala importada.
pub(crate) fn copy_pieces(from: &Store, to: &Store) -> Result<bool, StoreError> {
    let tables = from.pieces::<RandomTable>(TABLE)?;
    let macros = from.pieces::<Macro>(MACRO)?;
    let decks = from.pieces::<Deck>(DECK)?;
    if tables.len() > MAX_TABLES || macros.len() > 100 * MAX_MACROS || decks.len() > MAX_DECKS {
        return Ok(false);
    }
    for t in tables {
        match t.cleaned() {
            Ok(t) => to.put_piece(TABLE, t.id.0, &t)?,
            Err(_) => return Ok(false),
        }
    }
    for m in macros {
        let who = m.owner.map_or(PersonId::Gm, PersonId::Player);
        match m.cleaned(who) {
            Ok(m) => to.put_piece(MACRO, m.id.0, &m)?,
            Err(_) => return Ok(false),
        }
    }
    for d in decks {
        if !d.fits() {
            return Ok(false);
        }
        to.put_piece(DECK, d.id.0, &d)?;
    }
    Ok(true)
}

/// O que cada jogador já recebeu.
#[derive(Default)]
pub(super) struct Given {
    desk: Desk,
    decks: HashMap<DeckId, u64>,
}

fn mark(view: &DeckView) -> u64 {
    let mut hasher = DefaultHasher::new();
    view.hash(&mut hasher);
    hasher.finish()
}

fn audience(secret: bool) -> Audience {
    if secret {
        Audience::GmOnly
    } else {
        Audience::Everyone
    }
}

impl Table {
    /// Única porta de saída das peças.
    fn desk_for(&self, who: PersonId) -> (Desk, Vec<DeckView>) {
        let d = &self.drawer;
        let player = match who {
            PersonId::Gm => None,
            PersonId::Player(id) => Some(id),
        };
        let tables = d.tables.values().filter(|t| t.open || player.is_none());
        let mine = |m: &&Macro| m.owner == player || (m.shared && player.is_some());
        let decks = d.decks.values();
        let decks = decks.filter(|d| player.is_none_or(|p| d.is_known_to(p)));
        let views: Vec<_> = decks.map(|d| d.view_for(who)).collect();
        let mut desk = Desk {
            tables: tables.map(|t| (t.id, t.name.clone())).collect(),
            macros: d.macros.values().filter(mine).cloned().collect(),
            decks: views.iter().map(|v| v.id).collect(),
        };
        desk.tables.sort_by_key(|(_, name)| name.to_lowercase());
        desk.macros.sort_by_key(|m| m.name.to_lowercase());
        for m in &mut desk.macros {
            // O que a macro do mestre faz fica com ele; ao jogador basta o botão.
            if player.is_some() && m.owner.is_none() {
                m.does = MacroKind::Dice(String::new());
            }
        }
        (desk, views)
    }

    pub(super) fn desk_news(&self, id: PlayerId, given: &mut Given) -> Vec<HostMsg> {
        let (desk, views) = self.desk_for(PersonId::Player(id));
        let mut messages = Vec::new();
        if given.desk != desk {
            messages.push(HostMsg::Desk(desk.clone()));
        }
        let now: HashMap<_, _> = views.iter().map(|v| (v.id, mark(v))).collect();
        for view in views {
            if given.decks.get(&view.id) != now.get(&view.id) {
                messages.push(HostMsg::Deck(view));
            }
        }
        *given = Given { desk, decks: now };
        messages
    }

    pub(super) fn announce_desk(&self) {
        let (desk, views) = self.desk_for(PersonId::Gm);
        self.events.send(Event::Desk(desk));
        for view in views {
            self.events.send(Event::Deck(view));
        }
    }

    fn sync_desk(&mut self) {
        self.announce_desk();
        let mut messages = Vec::new();
        for id in self.seats.keys().copied().collect::<Vec<_>>() {
            let Some(seat) = self.seats.get_mut(&id) else {
                continue;
            };
            let mut given = std::mem::take(&mut seat.given);
            messages.extend(self.desk_news(id, &mut given).into_iter().map(|m| (id, m)));
            if let Some(seat) = self.seats.get_mut(&id) {
                seat.given = given;
            }
        }
        self.deliver(messages);
    }

    pub fn random_table(&self, id: TableId) -> Option<&RandomTable> {
        self.drawer.tables.get(&id)
    }

    pub fn save_table(&mut self, table: RandomTable) -> Result<(), GmError> {
        let table = table.cleaned()?;
        let tables = &self.drawer.tables;
        if tables.len() >= MAX_TABLES && !tables.contains_key(&table.id) {
            return Err(PieceError::TooMany.into());
        }
        self.store.put_piece(TABLE, table.id.0, &table)?;
        self.drawer.tables.insert(table.id, table);
        self.sync_desk();
        Ok(())
    }

    /// As linhas de outras tabelas que apontavam para ela param ali.
    pub fn delete_table(&mut self, id: TableId) -> Result<(), GmError> {
        self.store.drop_piece(TABLE, id.0)?;
        self.drawer.tables.remove(&id);
        self.sync_desk();
        Ok(())
    }

    pub(super) fn roll_table(
        &mut self,
        who: PersonId,
        id: TableId,
        secret: bool,
    ) -> Result<(), Reject> {
        let known = self.drawer.tables.get(&id);
        let known = known.filter(|t| t.open || who == PersonId::Gm);
        let title = known.ok_or(PieceError::UnknownTable)?.name.clone();
        self.post_table(who, id, title, secret)
    }

    fn post_table(
        &mut self,
        who: PersonId,
        id: TableId,
        title: String,
        secret: bool,
    ) -> Result<(), Reject> {
        let lines = pieces::draw(&self.drawer.tables, id, &mut rand::rng());
        self.post(who, audience(secret), Body::Drawn { title, lines })
    }

    pub(super) fn save_macro(&mut self, who: PersonId, item: Macro) -> Result<(), Reject> {
        let item = item.cleaned(who)?;
        let macros = &self.drawer.macros;
        match macros.get(&item.id) {
            Some(old) if old.owner != item.owner => return Err(PieceError::UnknownMacro.into()),
            Some(_) => {}
            None if macros.values().filter(|m| m.owner == item.owner).count() >= MAX_MACROS => {
                return Err(PieceError::TooMany.into());
            }
            None => {}
        }
        let saved = self.store.put_piece(MACRO, item.id.0, &item);
        saved.map_err(|_| Reject::Storage)?;
        self.drawer.macros.insert(item.id, item);
        self.sync_desk();
        Ok(())
    }

    fn own_macro(&self, who: PersonId, id: MacroId) -> Result<&Macro, Reject> {
        let owner = match who {
            PersonId::Gm => None,
            PersonId::Player(id) => Some(id),
        };
        let item = self.drawer.macros.get(&id).filter(|m| m.owner == owner);
        Ok(item.ok_or(PieceError::UnknownMacro)?)
    }

    pub(super) fn delete_macro(&mut self, who: PersonId, id: MacroId) -> Result<(), Reject> {
        self.own_macro(who, id)?;
        let done = self.store.drop_piece(MACRO, id.0);
        done.map_err(|_| Reject::Storage)?;
        self.drawer.macros.remove(&id);
        self.sync_desk();
        Ok(())
    }

    pub(super) fn run_macro(&mut self, who: PersonId, id: MacroId) -> Result<(), Reject> {
        let gift = self.drawer.macros.get(&id).filter(|m| m.shared);
        let item = match gift {
            Some(item) => item,
            None => self.own_macro(who, id)?,
        };
        let Macro {
            name,
            secret,
            shared,
            does,
            ..
        } = item.clone();
        match does {
            MacroKind::Dice(expr) => {
                let mut roll = Expr::parse(&expr)?.roll(&mut rand::rng());
                roll.label = Some(name);
                self.post(who, audience(secret), Body::Roll(roll))
            }
            MacroKind::Sheet { sheet, roll } => {
                self.roll_sheet(who, sheet, &roll, Mode::Normal, secret)
            }
            // Dividida pelo mestre, vale mesmo com a tabela fechada.
            MacroKind::Table(table) => {
                let known = self.drawer.tables.get(&table);
                let known = known.filter(|t| t.open || shared || who == PersonId::Gm);
                let title = known.ok_or(PieceError::UnknownTable)?.name.clone();
                self.post_table(who, table, title, secret)
            }
        }
    }

    /// Nome e cartas, para editar.
    pub fn deck(&self, id: DeckId) -> Option<&Deck> {
        self.drawer.decks.get(&id)
    }

    fn save_deck(&mut self, deck: Deck) -> Result<(), StoreError> {
        self.store.put_piece(DECK, deck.id.0, &deck)?;
        self.drawer.decks.insert(deck.id, deck);
        self.sync_desk();
        Ok(())
    }

    /// Cria ou muda um baralho.
    pub fn write_deck(
        &mut self,
        id: Option<DeckId>,
        name: &str,
        open: bool,
        cards: Vec<Card>,
    ) -> Result<DeckId, GmError> {
        let deck = match id {
            None if self.drawer.decks.len() >= MAX_DECKS => return Err(PieceError::TooMany.into()),
            None => Deck::new(name, open, cards)?,
            Some(id) => {
                let mut deck = self.deck(id).ok_or(PieceError::UnknownDeck)?.clone();
                deck.edit(name, open, cards)?;
                deck
            }
        };
        let id = deck.id;
        self.save_deck(deck)?;
        Ok(id)
    }

    pub fn delete_deck(&mut self, id: DeckId) -> Result<(), GmError> {
        self.store.drop_piece(DECK, id.0)?;
        self.drawer.decks.remove(&id);
        self.sync_desk();
        Ok(())
    }

    /// Embaralhar, juntar o descarte ou recolher tudo: o que só o mestre faz.
    pub fn handle_deck(
        &mut self,
        id: DeckId,
        work: fn(&mut Deck),
        done: &str,
    ) -> Result<(), GmError> {
        let mut deck = self.deck(id).ok_or(PieceError::UnknownDeck)?.clone();
        work(&mut deck);
        let text = format!("{done} “{}”.", deck.name);
        self.save_deck(deck)?;
        let said = self.post(PersonId::Gm, Audience::Everyone, Body::Text(text));
        said.map_err(|_| GmError::Busy)
    }

    /// O mestre distribui, inclusive para si.
    pub fn deal(&mut self, id: DeckId, to: &[PersonId], count: u32) -> Result<(), GmError> {
        let mut deck = self.deck(id).ok_or(PieceError::UnknownDeck)?.clone();
        for who in to {
            deck.deal(*who, count)?;
        }
        Ok(self.save_deck(deck)?)
    }

    pub(super) fn draw_cards(
        &mut self,
        who: PersonId,
        id: DeckId,
        count: u32,
    ) -> Result<(), Reject> {
        let mut deck = self.known_deck(who, id)?;
        if who != PersonId::Gm && !deck.open {
            return Err(PieceError::ClosedDeck.into());
        }
        let count = deck.deal(who, count)?;
        let text = match count {
            1 => format!("Comprou uma carta de “{}”.", deck.name),
            n => format!("Comprou {n} cartas de “{}”.", deck.name),
        };
        self.save_deck(deck).map_err(|_| Reject::Storage)?;
        self.post(who, Audience::Everyone, Body::Text(text))
    }

    /// Baralho que ela desconhece e baralho que não existe dão a mesma resposta.
    fn known_deck(&self, who: PersonId, id: DeckId) -> Result<Deck, Reject> {
        let deck = self.drawer.decks.get(&id).filter(|d| match who {
            PersonId::Gm => true,
            PersonId::Player(p) => d.is_known_to(p),
        });
        Ok(deck.ok_or(PieceError::UnknownDeck)?.clone())
    }

    /// Mostra a carta a todos (`show`) ou a descarta virada para baixo.
    pub(super) fn spend_card(
        &mut self,
        who: PersonId,
        id: DeckId,
        card: u16,
        show: bool,
    ) -> Result<(), Reject> {
        let mut deck = self.known_deck(who, id)?;
        let card = deck.spend(who, card)?.clone();
        let title = deck.name.clone();
        self.save_deck(deck).map_err(|_| Reject::Storage)?;
        let body = if show {
            let lines = [card.name, card.text];
            let lines = lines.into_iter().filter(|l| !l.is_empty()).collect();
            Body::Drawn { title, lines }
        } else {
            Body::Text(format!("Descartou uma carta de “{title}” sem mostrar."))
        };
        self.post(who, Audience::Everyone, body)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::tests::{ANA, BIA, drain, join, table},
        *,
    };
    use crate::{
        model::Action,
        pieces::{MAX_DRAW, TableRow, french_cards},
    };

    fn hand(messages: &[HostMsg]) -> Option<Vec<(u16, Card)>> {
        messages.iter().rev().find_map(|m| match m {
            HostMsg::Deck(view) => Some(view.hand.clone()),
            _ => None,
        })
    }

    #[test]
    fn a_hand_only_reaches_its_owner() {
        let (mut t, _rx, _dir) = table();
        let mut ana = join(&mut t, ANA, "Ana");
        let mut bia = join(&mut t, BIA, "Bia");
        let deck = t
            .write_deck(None, "Destino", false, french_cards())
            .unwrap();
        assert!(hand(&drain(&mut ana)).is_none(), "nem sabe que ele existe");
        let draw = |count| Action::DrawCards { deck, count };
        let unknown = Err(Reject::Piece(PieceError::UnknownDeck));
        assert_eq!(t.act_from(ANA, ana.conn, draw(1)), unknown);

        t.deal(deck, &[PersonId::Player(ANA)], 3).unwrap();
        let cards = hand(&drain(&mut ana)).unwrap();
        assert_eq!(cards.len(), 3);
        // Bia não recebe nada do que Ana tem na mão, nem por engano.
        let seen = format!("{:?}", drain(&mut bia));
        assert!(cards.iter().all(|(_, c)| !seen.contains(&c.name)), "{seen}");
        assert_eq!(
            t.act_from(ANA, ana.conn, draw(1)),
            Err(Reject::Piece(PieceError::ClosedDeck))
        );

        t.write_deck(Some(deck), "Destino", true, french_cards())
            .unwrap();
        t.act_from(BIA, bia.conn, draw(1)).unwrap();
        let stolen = Action::PlayCard {
            deck,
            card: cards[0].0,
            show: true,
        };
        let refused = Err(Reject::Piece(PieceError::NotYourCard));
        assert_eq!(t.act_from(BIA, bia.conn, stolen.clone()), refused);
        let quiet = Action::PlayCard {
            deck,
            card: cards[1].0,
            show: false,
        };
        t.act_from(ANA, ana.conn, quiet).unwrap();
        let seen = format!("{:?}", drain(&mut bia));
        assert!(!seen.contains(&cards[1].1.name) && seen.contains("sem mostrar"));
        t.act_from(ANA, ana.conn, stolen).unwrap();
        assert!(format!("{:?}", drain(&mut bia)).contains(&cards[0].1.name));

        // Quem volta recebe a própria mão de novo, e só ela.
        let again = join(&mut t, ANA, "Ana");
        assert_eq!(hand(&again.shelf).unwrap(), [cards[2].clone()]);
        let again = join(&mut t, BIA, "Bia");
        assert!(!format!("{:?}", again.shelf).contains(&cards[2].1.name));

        t.handle_deck(deck, Deck::gather, "Recolheu").unwrap();
        for _ in 0..3 {
            t.deal(deck, &[PersonId::Gm], MAX_DRAW).unwrap();
        }
        assert!(t.deal(deck, &[PersonId::Gm], 1).is_err());
        // Está no arquivo.
        assert_eq!(Drawer::load(&t.store).unwrap().decks, t.drawer.decks);
    }

    #[test]
    fn tables_and_macros_respect_their_owners() {
        let (mut t, _rx, _dir) = table();
        let mut ana = join(&mut t, ANA, "Ana");
        let bia = join(&mut t, BIA, "Bia");
        let row = TableRow {
            text: "um segredo".into(),
            ..Default::default()
        };
        let mut wild = RandomTable {
            name: "Encontros".into(),
            rows: vec![row],
            ..RandomTable::new()
        };
        t.save_table(wild.clone()).unwrap();
        let roll = |secret| Action::RollTable {
            table: wild.id,
            secret,
        };
        let unknown = Err(Reject::Piece(PieceError::UnknownTable));
        assert_eq!(t.act_from(ANA, ana.conn, roll(false)), unknown);
        assert_eq!(t.act_from(ANA, ana.conn, roll(true)), Err(Reject::GmOnly));
        t.act(PersonId::Gm, roll(true)).unwrap();
        assert!(!format!("{:?}", drain(&mut ana)).contains("segredo"));

        let item = |name: &str, does| Macro {
            id: MacroId::random(),
            name: name.into(),
            owner: None,
            shared: true,
            secret: true,
            does,
        };
        let mine = item("Golpe", MacroKind::Dice("2d6+3".into()));
        let save = Action::SaveMacro(mine.clone());
        t.act_from(ANA, ana.conn, save.clone()).unwrap();
        let saved = &t.drawer.macros[&mine.id];
        assert_eq!(
            (saved.owner, saved.shared, saved.secret),
            (Some(ANA), false, false)
        );
        let gone = Err(Reject::Piece(PieceError::UnknownMacro));
        assert_eq!(t.act_from(BIA, bia.conn, save), gone);
        assert_eq!(t.act_from(BIA, bia.conn, Action::RunMacro(mine.id)), gone);
        assert_eq!(
            t.act_from(BIA, bia.conn, Action::DeleteMacro(mine.id)),
            gone
        );
        t.act_from(ANA, ana.conn, Action::RunMacro(mine.id))
            .unwrap();

        // Dividida pelo mestre: o botão chega, o que ele faz não.
        let mut gift = item("Rumor", MacroKind::Table(wild.id));
        gift.secret = false;
        t.act(PersonId::Gm, Action::SaveMacro(gift.clone()))
            .unwrap();
        let seen = format!("{:?}", drain(&mut ana));
        assert!(seen.contains("Rumor") && !seen.contains(&format!("{:?}", wild.id)));
        t.act_from(ANA, ana.conn, Action::RunMacro(gift.id))
            .unwrap();
        assert!(format!("{:?}", drain(&mut ana)).contains("segredo"));

        wild.open = true;
        t.save_table(wild.clone()).unwrap();
        t.act_from(ANA, ana.conn, roll(false)).unwrap();
        t.delete_table(wild.id).unwrap();
        assert_eq!(
            t.act_from(ANA, ana.conn, Action::RunMacro(gift.id)),
            unknown
        );
        let bad = item("Ruim", MacroKind::Dice("rm -rf".into()));
        assert!(t.act_from(ANA, ana.conn, Action::SaveMacro(bad)).is_err());
    }
}
