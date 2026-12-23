//! A mesa: única dona do estado da sala. Tudo passa por aqui, inclusive as ações
//! do próprio mestre.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
    sync::{Arc, mpsc},
};

use thiserror::Error;
use tokio::sync::Notify;

use tokio::sync::mpsc as channel;

use crate::{
    dice::{Expr, Mode},
    docs::{self, Access, Doc, DocError, DocId, DocView, ImageId},
    invite::Token,
    library::{MAX_CHANGES, Proposed},
    model::{
        Action, Audience, Body, ChatEntry, GM_NAME, MAX_NAME_CHARS, Person, PersonId, PlayerId,
        Reject, authorize, clean_name, clean_text,
    },
    pieces::{DeckView, Desk, PieceError},
    protocol::{HostMsg, Refusal, Shelf, TemplateInfo},
    scene::{BoardUpdate, Pt, SceneError},
    sheet::{
        Change, RollRef, Sheet, SheetError, SheetId, TemplateRef,
        catalog::{Catalog, FIRST_SYSTEM},
        template::Template,
    },
    sound::{Music, SoundError, SoundId},
    store::{Decision, Proposal, RoomSheet, Store, StoreError, now_ms},
};

mod board;
mod desk;
mod music;
use board::{Boards, Shown};
pub use board::{SceneList, Simulation, TileJob};
pub(crate) use desk::copy_pieces;
use desk::{Drawer, Given};
use music::Jukebox;
pub use music::Records;
pub(crate) use music::copy_sounds;

pub const MAX_PLAYERS: usize = 32;
/// Mensagens antigas enviadas de uma vez a quem entra.
pub const HISTORY: u64 = 500;
/// Fila de saída por jogador. Quem não acompanha é desconectado e volta sozinho.
pub const OUTBOX: usize = 256;
pub const MAX_SHEETS_PER_PLAYER: usize = 20;
/// Modelos diferentes guardados em uma sala.
const MAX_TEMPLATES: usize = 60;

/// O que a interface recebe, seja do mestre ou do jogador.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Room {
        name: String,
        you: PersonId,
    },
    /// `start` é a posição da primeira; `reset` descarta o que já estava na tela.
    History {
        reset: bool,
        start: u64,
        entries: Vec<ChatEntry>,
    },
    Entry(ChatEntry),
    People(Vec<Person>),
    Status(Status),
    Notice(String),
    /// Tudo que existe para esta pessoa agora. O conteúdo vem logo depois.
    Shelf(Shelf),
    Templates(Vec<TemplateInfo>),
    Template(Arc<Template>),
    Sheet(RoomSheet),
    SheetGone(SheetId),
    /// Para o mestre: propostas esperando resposta.
    Proposals(Vec<Proposal>),
    /// Para o jogador: a resposta.
    Decided(Decision),
    Doc(Doc),
    DocGone(DocId),
    ShowDoc(DocId),
    /// `None` quando a imagem não pôde ser trazida.
    Image {
        id: ImageId,
        bytes: Option<Arc<[u8]>>,
    },
    /// Para o mestre: as cenas da sala.
    Scenes(SceneList),
    /// O que mudou na cena que esta pessoa vê.
    Board(BoardUpdate),
    /// Para o jogador: um pedaço revelado do mapa.
    Tile {
        map: ImageId,
        index: u32,
        bytes: Arc<[u8]>,
    },
    Ping {
        at: Pt,
        name: String,
    },
    /// Tabelas, macros e baralhos que esta pessoa pode usar.
    Desk(Desk),
    Deck(DeckView),
    /// Para o mestre: os sons e as listas da sala.
    Records(Records),
    Music(Option<Music>),
    Effect {
        id: SoundId,
        at: i64,
    },
    /// `None` quando o som não pôde ser trazido.
    Sound {
        id: SoundId,
        bytes: Option<Arc<[u8]>>,
    },
    /// Quanto somar ao relógio daqui para ter o do mestre, em milissegundos.
    Clock(i64),
}

/// Erro em uma ação que só o mestre faz.
#[derive(Debug, Error)]
pub enum GmError {
    #[error(transparent)]
    Doc(#[from] DocError),
    #[error(transparent)]
    Scene(SceneError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("Esta ficha não existe mais.")]
    UnknownSheet,
    #[error("Este modelo de ficha não está mais aqui, ou a sala já tem modelos demais.")]
    UnknownTemplate,
    #[error(transparent)]
    Sheet(#[from] SheetError),
    #[error(transparent)]
    Piece(#[from] PieceError),
    #[error(transparent)]
    Sound(#[from] SoundError),
    #[error("Não foi possível gravar a conversa.")]
    Busy,
    #[error("Esta proposta mudou enquanto você olhava. Confira de novo.")]
    StaleProposal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Sala aberta só neste computador.
    Local,
    Starting,
    Hosting {
        invite: String,
        relay: bool,
    },
    Connecting,
    Connected,
    Reconnecting {
        attempt: u32,
    },
    /// Acabou e não vai tentar de novo.
    Ended(String),
}

/// Fila de eventos para a interface, que é acordada a cada um.
#[derive(Clone)]
pub struct Events {
    tx: mpsc::Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Events {
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> (Self, mpsc::Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        (Self { tx, wake }, rx)
    }

    pub fn send(&self, event: Event) {
        if self.tx.send(event).is_ok() {
            (self.wake)();
        }
    }
}

struct Seat {
    conn: u64,
    name: String,
    out: channel::Sender<HostMsg>,
    /// Marca de cada documento já enviado, para mandar só o que mudou.
    docs: HashMap<DocId, u64>,
    templates: HashSet<TemplateRef>,
    board: Shown,
    given: Given,
    /// Acorda o envio do mapa quando a cena ou a névoa muda.
    tiles: Arc<Notify>,
}

pub struct Admission {
    pub conn: u64,
    pub welcome: HostMsg,
    pub history: Vec<ChatEntry>,
    /// Fichas e documentos liberados, enviados depois do histórico.
    pub shelf: Vec<HostMsg>,
    pub outbox: channel::Receiver<HostMsg>,
    pub tiles: Arc<Notify>,
}

pub struct Table {
    store: Store,
    name: String,
    token: Token,
    seats: HashMap<PlayerId, Seat>,
    next_conn: u64,
    events: Events,
    catalog: Arc<Catalog>,
    templates: HashMap<TemplateRef, Arc<Template>>,
    docs: BTreeMap<DocId, Doc>,
    sheets: BTreeMap<SheetId, RoomSheet>,
    proposals: Vec<Proposal>,
    boards: Boards,
    drawer: Drawer,
    jukebox: Jukebox,
    /// Modelo que dita as regras de combate.
    system: String,
}

fn mark(view: &DocView) -> u64 {
    let mut hasher = DefaultHasher::new();
    view.hash(&mut hasher);
    hasher.finish()
}

impl Table {
    pub fn new(store: Store, events: Events, catalog: Arc<Catalog>) -> Result<Self, StoreError> {
        let docs: Vec<Doc> = store.docs()?;
        let boards = Boards::load(&store)?;
        store.drop_unused_images(&docs, boards.images())?;
        let mut templates = HashMap::new();
        for source in store.templates()? {
            if let Ok(template) = Template::parse(&source) {
                templates.insert(template.reference(), Arc::new(template));
            }
        }
        let (sheets, lost): (Vec<_>, Vec<_>) = store
            .sheets()?
            .into_iter()
            .partition(|s| templates.contains_key(&s.sheet.template));
        let mut table = Self {
            boards,
            drawer: Drawer::load(&store)?,
            jukebox: Jukebox::load(&store)?,
            docs: docs.into_iter().map(|d| (d.id, d)).collect(),
            sheets: sheets.into_iter().map(|s| (s.sheet.id, s)).collect(),
            proposals: store.proposals()?,
            templates,
            catalog,
            system: store.system()?.unwrap_or_else(|| FIRST_SYSTEM.into()),
            name: store.name()?,
            token: store.token()?,
            store,
            seats: HashMap::new(),
            next_conn: 0,
            events,
        };
        table.events.send(Event::Room {
            name: table.name.clone(),
            you: PersonId::Gm,
        });
        let start = table
            .store
            .count_visible(PersonId::Gm)?
            .saturating_sub(HISTORY);
        table.events.send(Event::History {
            reset: true,
            start,
            entries: table.store.visible(PersonId::Gm, start, HISTORY)?,
        });
        table.announce_people();
        table.announce_shelf();
        table.announce_scenes();
        table.sync_boards();
        table.announce_desk();
        table.announce_records();
        for sheet in lost {
            table.events.send(Event::Notice(format!(
                "A ficha “{}” usa um modelo que não pôde ser lido. Ela continua guardada.",
                sheet.sheet.name
            )));
        }
        Ok(table)
    }

    fn announce_shelf(&self) {
        self.events.send(Event::Shelf(Shelf {
            docs: self.docs.keys().copied().collect(),
            sheets: self.sheets.keys().copied().collect(),
            decided: Vec::new(),
        }));
        self.events.send(Event::Templates(self.offered()));
        for template in self.templates.values() {
            self.events.send(Event::Template(template.clone()));
        }
        for sheet in self.sheets.values() {
            self.events.send(Event::Sheet(sheet.clone()));
        }
        for doc in self.docs.values() {
            self.events.send(Event::Doc(doc.clone()));
        }
        self.events.send(Event::Proposals(self.proposals.clone()));
    }

    fn offered(&self) -> Vec<TemplateInfo> {
        let newest = self.catalog.newest().into_iter();
        newest
            .map(|t| TemplateInfo {
                reference: t.reference(),
                name: t.name.clone(),
            })
            .collect()
    }

    pub fn token(&self) -> Token {
        self.token
    }

    /// Arquivo desta sala.
    pub fn path(&self) -> &Path {
        self.store.path()
    }

    pub fn key(&self) -> Result<[u8; 32], StoreError> {
        self.store.key()
    }

    /// Mensagens do mestre anteriores à posição `before`.
    pub fn older(&self, before: u64) -> Result<(u64, Vec<ChatEntry>), StoreError> {
        let start = before.saturating_sub(HISTORY);
        let entries = self.store.visible(PersonId::Gm, start, before - start)?;
        Ok((start, entries))
    }

    /// Decide se o jogador entra. Histórico e lugar na mesa são definidos juntos,
    /// então nenhuma mensagem se perde ou se repete no meio.
    pub fn admit(
        &mut self,
        id: PlayerId,
        token: Token,
        name: &str,
        have: u64,
    ) -> Result<Admission, Refusal> {
        let known = self.store.players().map_err(|_| Refusal::Storage)?;
        match known.iter().find(|p| p.id == id) {
            Some(p) if p.removed => return Err(Refusal::Removed),
            // Quem já entrou volta mesmo que o convite tenha sido trocado.
            Some(_) => {}
            None if token == self.token => {}
            None => return Err(Refusal::BadInvite),
        }
        let name = clean_name(name, MAX_NAME_CHARS).ok_or(Refusal::BadName)?;
        let same = |other: &str| other.to_lowercase() == name.to_lowercase();
        if same(GM_NAME) || self.seats.iter().any(|(i, s)| *i != id && same(&s.name)) {
            return Err(Refusal::NameTaken);
        }
        if !self.seats.contains_key(&id) && self.seats.len() >= MAX_PLAYERS {
            return Err(Refusal::Full);
        }

        let viewer = PersonId::Player(id);
        let load = || -> Result<_, StoreError> {
            self.store.save_player(id, &name)?;
            let total = self.store.count_visible(viewer)?;
            // `have` vem da rede: um valor impossível recomeça do histórico recente.
            let oldest = total.saturating_sub(HISTORY);
            let start = if have > total {
                oldest
            } else {
                have.max(oldest)
            };
            Ok((start, self.store.visible(viewer, start, HISTORY)?))
        };
        let (start, history) = load().map_err(|_| Refusal::Storage)?;

        self.next_conn += 1;
        let conn = self.next_conn;
        let (out, outbox) = channel::channel(OUTBOX);
        let (mut shelf, docs, templates) = self.shelf_for(id);
        self.explore(id);
        let (board, messages) = self.first_board(id);
        shelf.extend(messages);
        // Sempre vai a lista, para quem volta esquecer a que tinha.
        shelf.push(HostMsg::Desk(Desk::default()));
        let mut given = Given::default();
        shelf.extend(self.desk_news(id, &mut given));
        shelf.push(HostMsg::Music(self.jukebox.music()));
        let tiles = Arc::new(Notify::new());
        tiles.notify_one();
        let seat = Seat {
            conn,
            name,
            out,
            docs,
            templates,
            board,
            given,
            tiles: tiles.clone(),
        };
        if let Some(old) = self.seats.insert(id, seat) {
            let _ = old.out.try_send(HostMsg::Replaced);
        }
        self.announce_people();
        Ok(Admission {
            conn,
            welcome: HostMsg::Welcome {
                room: self.name.clone(),
                you: id,
                start,
                history: history.len() as u32,
            },
            history,
            shelf,
            outbox,
            tiles,
        })
    }

    /// O que um jogador recebe ao entrar, já filtrado.
    fn shelf_for(&self, id: PlayerId) -> (Vec<HostMsg>, HashMap<DocId, u64>, HashSet<TemplateRef>) {
        let views = self.views_for(id);
        let own: Vec<_> = self
            .sheets
            .values()
            .filter(|s| s.owner == Some(id))
            .collect();
        let mut messages = vec![
            HostMsg::Shelf(Shelf {
                docs: views.iter().map(|v| v.id).collect(),
                sheets: own.iter().map(|s| s.sheet.id).collect(),
                decided: own.iter().filter_map(|s| s.decided).collect(),
            }),
            HostMsg::Templates(self.offered()),
        ];
        let mut sent = HashSet::new();
        for room in own {
            if sent.insert(room.sheet.template.clone()) {
                let template = &self.templates[&room.sheet.template];
                messages.push(HostMsg::Template(template.source.clone()));
            }
            messages.push(HostMsg::Sheet(room.sheet.clone()));
        }
        let marks = views.iter().map(|v| (v.id, mark(v))).collect();
        messages.extend(views.into_iter().map(HostMsg::Doc));
        (messages, marks, sent)
    }

    /// Única porta de saída dos documentos: o que não passa aqui não vai à rede.
    fn views_for(&self, id: PlayerId) -> Vec<DocView> {
        let all: Vec<&Doc> = self.docs.values().collect();
        all.iter()
            .filter_map(|doc| docs::view_for(doc, id, &all))
            .collect()
    }

    /// Leva a cada jogador o que mudou para ele: textos, acessos dados e retirados.
    fn sync_docs(&mut self) {
        let mut messages = Vec::new();
        for id in self.seats.keys().copied().collect::<Vec<_>>() {
            let views = self.views_for(id);
            let Some(seat) = self.seats.get_mut(&id) else {
                continue;
            };
            let now: HashMap<DocId, u64> = views.iter().map(|v| (v.id, mark(v))).collect();
            for gone in seat.docs.keys().filter(|d| !now.contains_key(d)) {
                messages.push((id, HostMsg::DocGone(*gone)));
            }
            for view in views {
                if seat.docs.get(&view.id) != now.get(&view.id) {
                    messages.push((id, HostMsg::Doc(view)));
                }
            }
            seat.docs = now;
        }
        self.deliver(messages);
    }

    /// Quem não acompanha perde o lugar e volta sozinho, recebendo tudo de novo.
    fn deliver(&mut self, messages: Vec<(PlayerId, HostMsg)>) {
        let before = self.seats.len();
        for (id, message) in messages {
            if self
                .seats
                .get(&id)
                .is_some_and(|s| s.out.try_send(message).is_err())
            {
                self.seats.remove(&id);
            }
        }
        if self.seats.len() != before {
            self.announce_people();
        }
    }

    /// Libera o lugar, a menos que uma conexão mais nova já o tenha ocupado.
    pub fn leave(&mut self, id: PlayerId, conn: u64) {
        if self.is_seated(id, conn) {
            self.seats.remove(&id);
            self.announce_people();
        }
    }

    fn is_seated(&self, id: PlayerId, conn: u64) -> bool {
        self.seats.get(&id).is_some_and(|s| s.conn == conn)
    }

    /// Ação vinda da rede: só vale se a conexão ainda ocupa o lugar.
    pub fn act_from(&mut self, id: PlayerId, conn: u64, action: Action) -> Result<(), Reject> {
        if !self.is_seated(id, conn) {
            return Err(Reject::NotConnected);
        }
        self.act(PersonId::Player(id), action)
    }

    pub fn act(&mut self, who: PersonId, action: Action) -> Result<(), Reject> {
        authorize(who, &action)?;
        match action {
            Action::Say { text, to } => {
                let text = clean_text(&text)?;
                let audience = match to {
                    None => Audience::Everyone,
                    Some(to) if to == who => return Err(Reject::WhisperToSelf),
                    Some(to) => Audience::Whisper {
                        to,
                        to_name: self.name_of(to)?,
                    },
                };
                self.post(who, audience, Body::Text(text))
            }
            Action::Roll { expr, secret } => {
                let roll = Expr::parse(&expr)?.roll(&mut rand::rng());
                let audience = if secret {
                    Audience::GmOnly
                } else {
                    Audience::Everyone
                };
                self.post(who, audience, Body::Roll(roll))
            }
            Action::Remove(id) => {
                self.set_removed(id, true)?;
                if let Some(seat) = self.seats.remove(&id) {
                    let _ = seat.out.try_send(HostMsg::Removed);
                }
                self.announce_people();
                Ok(())
            }
            Action::Readmit(id) => {
                self.set_removed(id, false)?;
                self.announce_people();
                Ok(())
            }
            Action::RenewInvite => {
                self.store.renew_token().map_err(|_| Reject::Storage)?;
                self.token = self.store.token().map_err(|_| Reject::Storage)?;
                Ok(())
            }
            Action::NewSheet {
                template,
                name,
                owner,
            } => {
                let owner = match who {
                    PersonId::Gm => owner,
                    PersonId::Player(id) => Some(id),
                };
                let known = self.catalog.get(&template);
                let template = known.cloned().ok_or(Reject::UnknownTemplate)?;
                let sheet = Sheet::new(&name, &template)?;
                self.add_sheet(sheet, template, owner)
            }
            Action::BringSheet { sheet, template } => {
                // O modelo já guardado aqui vale mais que o que veio de fora.
                let template = match self
                    .templates
                    .get(&sheet.template)
                    .or_else(|| self.catalog.get(&sheet.template))
                {
                    Some(known) => known.clone(),
                    None => Arc::new(Template::parse(&template)?),
                };
                if template.reference() != sheet.template {
                    return Err(SheetError::WrongTemplate.into());
                }
                let mut sheet = sheet.sanitized(&template)?;
                sheet.id = SheetId::random();
                let owner = match who {
                    PersonId::Gm => None,
                    PersonId::Player(id) => Some(id),
                };
                let text = format!("{} trouxe a ficha “{}”.", self.name_of(who)?, sheet.name);
                self.add_sheet(sheet, template, owner)?;
                if owner.is_some() {
                    self.events.send(Event::Notice(text));
                }
                Ok(())
            }
            Action::EditSheet { sheet, change } => {
                let template = self.template_of(who, sheet)?;
                let mut next = self.sheets[&sheet].clone();
                next.sheet.apply(&template, change)?;
                self.save_sheet(next)
            }
            Action::RollSheet {
                sheet,
                roll,
                mode,
                secret,
            } => self.roll_sheet(who, sheet, &roll, mode, secret),
            Action::Propose {
                sheet,
                draft,
                changes,
            } => self.propose(who, sheet, draft, changes),
            Action::MoveToken { token, to } => self.move_token(who, token, to),
            Action::AddMark {
                shape,
                color,
                hidden,
            } => self.add_mark(who, shape, color, hidden),
            Action::RemoveMark(id) => self.remove_mark(who, id),
            Action::Ping(at) => self.ping(who, at),
            Action::RollInitiative(token) => self.own_initiative(who, token),
            Action::EndTurn => self.end_turn(who),
            Action::UseDoor(id) => self.use_door(who, id),
            Action::RollTable { table, secret } => self.roll_table(who, table, secret),
            Action::SaveMacro(item) => self.save_macro(who, item),
            Action::DeleteMacro(id) => self.delete_macro(who, id),
            Action::RunMacro(id) => self.run_macro(who, id),
            Action::DrawCards { deck, count } => self.draw_cards(who, deck, count),
            Action::PlayCard { deck, card, show } => self.spend_card(who, deck, card, show),
        }
    }

    /// Modelo da ficha, se esta pessoa pode mexer nela. Ficha alheia e ficha que não
    /// existe dão a mesma resposta.
    fn template_of(&self, who: PersonId, id: SheetId) -> Result<Arc<Template>, Reject> {
        self.sheets
            .get(&id)
            .filter(|s| match who {
                PersonId::Gm => true,
                PersonId::Player(player) => s.owner == Some(player),
            })
            .map(|s| self.templates[&s.sheet.template].clone())
            .ok_or(Reject::UnknownSheet)
    }

    fn add_sheet(
        &mut self,
        sheet: Sheet,
        template: Arc<Template>,
        owner: Option<PlayerId>,
    ) -> Result<(), Reject> {
        if let Some(owner) = owner {
            let count = self
                .sheets
                .values()
                .filter(|s| s.owner == Some(owner))
                .count();
            if count >= MAX_SHEETS_PER_PLAYER {
                return Err(Reject::TooManySheets);
            }
        }
        self.keep_template(&template)?;
        self.save_sheet(RoomSheet {
            sheet,
            owner,
            decided: None,
        })
    }

    /// Guarda o modelo na sala, para ela continuar inteira em outro computador.
    fn keep_template(&mut self, template: &Arc<Template>) -> Result<(), Reject> {
        let reference = template.reference();
        if self.templates.contains_key(&reference) {
            return Ok(());
        }
        if self.templates.len() >= MAX_TEMPLATES {
            return Err(Reject::UnknownTemplate);
        }
        self.store
            .put_template(template)
            .map_err(|_| Reject::Storage)?;
        self.templates.insert(reference, template.clone());
        self.events.send(Event::Template(template.clone()));
        Ok(())
    }

    /// Troca os modelos oferecidos, depois que a pasta mudou. As fichas que já existem
    /// continuam na versão em que foram feitas.
    pub fn set_catalog(&mut self, catalog: Arc<Catalog>) {
        self.catalog = catalog;
        let offered = self.offered();
        self.events.send(Event::Templates(offered.clone()));
        let seats = self.seats.keys();
        let seats = seats.map(|p| (*p, HostMsg::Templates(offered.clone())));
        let seats = seats.collect();
        self.deliver(seats);
        self.announce_scenes();
    }

    /// O que a ficha perderia ao passar para a versão mais nova de um modelo, o dela ou
    /// outro. `None` se ela já está nele.
    pub fn lost_in_template(&self, id: SheetId, to: &str) -> Option<Vec<String>> {
        Some(self.moved(id, to)?.2)
    }

    fn moved(&self, id: SheetId, to: &str) -> Option<(Arc<Template>, Sheet, Vec<String>)> {
        let sheet = &self.sheets.get(&id)?.sheet;
        let newest = self.catalog.latest(to)?;
        if newest.id == sheet.template.id && newest.version <= sheet.template.version {
            return None;
        }
        let old = &self.templates[&sheet.template];
        let (next, lost) = sheet.converted(old, newest).ok()?;
        Some((newest.clone(), next, lost))
    }

    /// Passa a ficha para a versão mais nova deste modelo. O que os dois têm em comum fica.
    pub fn move_sheet(&mut self, id: SheetId, to: &str) -> Result<(), GmError> {
        let (template, sheet, _) = self.moved(id, to).ok_or(GmError::UnknownTemplate)?;
        self.keep_template(&template)
            .map_err(|_| GmError::UnknownTemplate)?;
        let mut room = self.sheets[&id].clone();
        room.sheet = sheet;
        self.save_sheet(room).map_err(|_| GmError::UnknownSheet)
    }

    /// Grava primeiro, depois avisa o mestre e o dono.
    fn save_sheet(&mut self, room: RoomSheet) -> Result<(), Reject> {
        self.store.put_sheet(&room).map_err(|_| Reject::Storage)?;
        self.sheets.insert(room.sheet.id, room.clone());
        self.send_sheet(room);
        // Vida, dono e nome do token vêm da ficha.
        self.sync_boards();
        Ok(())
    }

    fn send_sheet(&mut self, room: RoomSheet) {
        self.events.send(Event::Sheet(room.clone()));
        let Some(owner) = room.owner else { return };
        let Some(seat) = self.seats.get_mut(&owner) else {
            return;
        };
        let mut messages = Vec::new();
        if seat.templates.insert(room.sheet.template.clone()) {
            let source = self.templates[&room.sheet.template].source.clone();
            messages.push((owner, HostMsg::Template(source)));
        }
        messages.push((owner, HostMsg::Sheet(room.sheet)));
        self.deliver(messages);
    }

    fn roll_sheet(
        &mut self,
        who: PersonId,
        id: SheetId,
        roll: &RollRef,
        mode: Mode,
        secret: bool,
    ) -> Result<(), Reject> {
        let template = self.template_of(who, id)?;
        let (label, expr) = self.sheets[&id].sheet.roll(&template, roll)?;
        let expr = Expr::parse(&expr)?;
        // Vantagem não muda o dano nem os sistemas sem d20.
        let expr = expr.clone().with_mode(mode).unwrap_or(expr);
        let mut roll = expr.roll(&mut rand::rng());
        roll.label = Some(label);
        let audience = if secret {
            Audience::GmOnly
        } else {
            Audience::Everyone
        };
        self.post(who, audience, Body::Roll(roll))
    }

    fn propose(
        &mut self,
        who: PersonId,
        id: SheetId,
        draft: u64,
        mut changes: Vec<Proposed>,
    ) -> Result<(), Reject> {
        let template = self.template_of(who, id)?;
        let room = &self.sheets[&id];
        if changes.len() > MAX_CHANGES {
            return Err(SheetError::TooBig.into());
        }
        if room.decided.is_some_and(|d| d.draft == draft)
            || self
                .proposals
                .iter()
                .any(|p| p.sheet == id && p.draft == draft)
        {
            return Ok(());
        }
        // O modelo pode ter mudado enquanto ele estava fora: o campo que saiu não conta.
        changes.retain(|p| match &p.change {
            Change::Field { field, .. } => template.field(field).is_some(),
            _ => true,
        });
        // Valor inválido recusa tudo; linha que o mestre apagou fica para ele decidir.
        let mut trial = room.sheet.clone();
        for proposed in &changes {
            match trial.apply(&template, proposed.change.clone()) {
                Ok(()) | Err(SheetError::UnknownRow) => {}
                Err(e) => return Err(e.into()),
            }
        }
        // O que já está igual na sala não é diferença.
        let now = &room.sheet;
        changes.retain(|p| match &p.change {
            Change::Name(name) => now.name != *name,
            Change::Field { value, .. } | Change::Cell { value, .. } => {
                now.current(&template, &p.change).as_ref() != Some(value)
            }
            Change::PutRow { list, row, cells } => {
                now.row(list, *row).is_none_or(|r| r.cells != *cells)
            }
            Change::RemoveRow { list, row } => now.row(list, *row).is_some(),
        });
        let name = room.sheet.name.clone();
        let proposal = Proposal {
            sheet: id,
            draft,
            at: now_ms(),
            changes,
        };
        if proposal.changes.is_empty() {
            self.answer(id, draft, 0, 0).map_err(|_| Reject::Storage)?;
            return Ok(());
        }
        self.store
            .put_proposal(&proposal)
            .map_err(|_| Reject::Storage)?;
        self.proposals.retain(|p| p.sheet != id);
        self.proposals.push(proposal);
        self.events.send(Event::Proposals(self.proposals.clone()));
        self.events.send(Event::Notice(format!(
            "{} mudou a ficha “{name}” fora da sala. Abra a ficha para aceitar ou recusar.",
            self.name_of(who)?
        )));
        Ok(())
    }

    /// O mestre escolhe, mudança por mudança, o que entra na ficha.
    pub fn decide(
        &mut self,
        id: SheetId,
        draft: u64,
        accept: &[bool],
    ) -> Result<Decision, GmError> {
        let proposal = self
            .proposals
            .iter()
            .find(|p| p.sheet == id && p.draft == draft && p.changes.len() == accept.len())
            .cloned()
            .ok_or(GmError::StaleProposal)?;
        let room = self.sheets.get_mut(&id).ok_or(GmError::UnknownSheet)?;
        let template = &self.templates[&room.sheet.template];
        let before = room.sheet.clone();
        let mut accepted = 0;
        for (proposed, yes) in proposal.changes.into_iter().zip(accept) {
            if *yes && room.sheet.apply(template, proposed.change).is_ok() {
                accepted += 1;
            }
        }
        let refused = accept.len() as u32 - accepted;
        self.answer(id, draft, accepted, refused).inspect_err(|_| {
            // Sem gravar, nada muda.
            if let Some(room) = self.sheets.get_mut(&id) {
                room.sheet = before;
            }
        })
    }

    fn answer(
        &mut self,
        id: SheetId,
        draft: u64,
        accepted: u32,
        refused: u32,
    ) -> Result<Decision, GmError> {
        let decision = Decision {
            sheet: id,
            draft,
            accepted,
            refused,
        };
        let mut room = self.sheets.get(&id).ok_or(GmError::UnknownSheet)?.clone();
        room.decided = Some(decision);
        self.store.decide(&room)?;
        self.proposals.retain(|p| p.sheet != id);
        self.sheets.insert(id, room.clone());
        let owner = room.owner;
        self.send_sheet(room);
        if let Some(owner) = owner {
            self.deliver(vec![(owner, HostMsg::Decided(decision))]);
        }
        self.sync_boards();
        self.events.send(Event::Proposals(self.proposals.clone()));
        Ok(decision)
    }

    pub fn delete_sheet(&mut self, id: SheetId) -> Result<(), GmError> {
        let mut library = (*self.boards.library).clone();
        library.sheets.remove(&id);
        self.store.delete_sheet(id, &library)?;
        self.boards.library = Arc::new(library);
        self.announce_scenes();
        let room = self.sheets.remove(&id).ok_or(GmError::UnknownSheet)?;
        self.proposals.retain(|p| p.sheet != id);
        self.events.send(Event::SheetGone(id));
        self.events.send(Event::Proposals(self.proposals.clone()));
        if let Some(owner) = room.owner {
            self.deliver(vec![(owner, HostMsg::SheetGone(id))]);
        }
        self.sync_boards();
        Ok(())
    }

    pub fn assign_sheet(&mut self, id: SheetId, owner: Option<PlayerId>) -> Result<(), GmError> {
        let mut room = self.sheets.get(&id).ok_or(GmError::UnknownSheet)?.clone();
        if room.owner == owner {
            return Ok(());
        }
        let old = std::mem::replace(&mut room.owner, owner);
        room.decided = None;
        // As mudanças do dono antigo não valem para o novo.
        self.store.decide(&room)?;
        self.proposals.retain(|p| p.sheet != id);
        self.sheets.insert(id, room.clone());
        self.events.send(Event::Proposals(self.proposals.clone()));
        if let Some(old) = old {
            self.deliver(vec![(old, HostMsg::SheetGone(id))]);
        }
        self.send_sheet(room);
        self.sync_boards();
        Ok(())
    }

    pub fn folder_styles(&self) -> Result<docs::FolderStyles, GmError> {
        Ok(self.store.folder_styles()?)
    }

    pub fn set_folder_style(
        &mut self,
        folder: &str,
        style: docs::FolderStyle,
    ) -> Result<docs::FolderStyles, GmError> {
        if folder.is_empty() || folder.chars().count() > docs::MAX_FOLDER {
            return Err(DocError::BadFolder.into());
        }
        let mut styles = self.folder_styles()?;
        if style == docs::FolderStyle::default() {
            styles.remove(folder);
        } else {
            styles.insert(folder.to_owned(), style);
        }
        self.store.save_folder_styles(&styles)?;
        Ok(styles)
    }

    fn doc(&self, id: DocId) -> Result<&Doc, GmError> {
        self.docs.get(&id).ok_or(GmError::Doc(DocError::Unknown))
    }

    /// Título livre, com número no fim se já houver outro igual.
    fn free_title(&self, wanted: &str) -> String {
        let taken = |t: &str| self.docs.values().any(|d| docs::same_title(&d.title, t));
        std::iter::once(wanted.to_owned())
            .chain((2..).map(|n| format!("{wanted} {n}")))
            .find(|t| !taken(t))
            .expect("sempre sobra um número")
    }

    pub fn new_doc(&mut self, title: &str, folder: &str) -> Result<DocId, GmError> {
        if self.docs.len() >= docs::MAX_DOCS {
            return Err(DocError::TooMany.into());
        }
        let title = docs::clean_title(title).ok_or(DocError::BadTitle)?;
        let doc = Doc {
            id: DocId(rand::random()),
            title: self.free_title(&title),
            folder: docs::clean_folder(folder)?,
            body: String::new(),
            access: Access::GmOnly,
            updated: now_ms(),
        };
        let id = doc.id;
        self.save_docs(vec![doc])?;
        Ok(id)
    }

    pub fn save_body(&mut self, id: DocId, body: &str) -> Result<(), GmError> {
        let mut doc = self.doc(id)?.clone();
        doc.body = docs::clean_body(body)?;
        self.save_docs(vec![doc])
    }

    /// Troca título e pasta. Os links nos outros documentos acompanham.
    pub fn rename_doc(&mut self, id: DocId, title: &str, folder: &str) -> Result<(), GmError> {
        let mut doc = self.doc(id)?.clone();
        let title = docs::clean_title(title).ok_or(DocError::BadTitle)?;
        let others = || self.docs.values().filter(|d| d.id != id);
        if others().any(|d| docs::same_title(&d.title, &title)) {
            return Err(DocError::SameTitle.into());
        }
        let old = std::mem::replace(&mut doc.title, title);
        doc.folder = docs::clean_folder(folder)?;
        let mut changed = Vec::new();
        if old != doc.title {
            if let Some(body) = docs::rename_links(&doc.body, &old, &doc.title) {
                doc.body = body;
            }
            for other in others() {
                if let Some(body) = docs::rename_links(&other.body, &old, &doc.title) {
                    let mut other = other.clone();
                    other.body = docs::clean_body(&body)?;
                    changed.push(other);
                }
            }
        }
        changed.push(doc);
        self.save_docs(changed)
    }

    pub fn set_access(&mut self, id: DocId, access: Access) -> Result<(), GmError> {
        let mut doc = self.doc(id)?.clone();
        doc.access = access;
        self.save_docs(vec![doc])
    }

    pub fn change_doc_access(
        &mut self,
        ids: &[DocId],
        change: impl Fn(&Access) -> Access,
    ) -> Result<(), GmError> {
        let mut changed = Vec::new();
        for id in ids {
            let doc = self.doc(*id)?;
            let access = change(&doc.access);
            if access != doc.access {
                changed.push(Doc {
                    access,
                    ..doc.clone()
                });
            }
        }
        if changed.is_empty() {
            return Ok(());
        }
        self.save_docs(changed)
    }

    /// Libera para todos e abre nas telas dos jogadores.
    pub fn show_doc(&mut self, id: DocId) -> Result<(), GmError> {
        self.set_access(id, Access::Everyone)?;
        let seats: Vec<_> = self.seats.keys().copied().collect();
        self.deliver(
            seats
                .into_iter()
                .map(|p| (p, HostMsg::ShowDoc(id)))
                .collect(),
        );
        Ok(())
    }

    pub fn delete_doc(&mut self, id: DocId) -> Result<(), GmError> {
        self.doc(id)?;
        self.store.delete_doc(id)?;
        self.docs_deleted(&[id]);
        Ok(())
    }

    pub fn delete_document_folder(
        &mut self,
        folder: &str,
    ) -> Result<(docs::FolderStyles, Option<String>), String> {
        use crate::folders::{documents as local, explain};

        if folder.is_empty() || docs::clean_folder(folder).as_deref() != Ok(folder) {
            return Err(DocError::BadFolder.to_string());
        }
        let ids: Vec<_> = self
            .docs
            .values()
            .filter(|doc| docs::in_folder(&doc.folder, folder))
            .map(|doc| doc.id)
            .collect();
        let mut styles = self.folder_styles().map_err(|e| e.to_string())?;
        styles.retain(|path, _| !docs::in_folder(path, folder));
        let root = local::directory(self.store.path());
        let staged = if local::valid_folder(folder) {
            local::stage_folder(&root, folder).map_err(|e| explain(&e))?
        } else {
            None
        };
        if let Err(error) = self.store.delete_docs(&ids, Some(&styles)) {
            if let Some(folder) = staged
                && let Err(restore) = folder.restore()
            {
                return Err(format!(
                    "{error} Não foi possível restaurar a pasta: {restore}"
                ));
            }
            return Err(error.to_string());
        }
        self.docs_deleted(&ids);
        let warning = staged.and_then(|folder| folder.discard().err());
        Ok((styles, warning))
    }

    fn docs_deleted(&mut self, ids: &[DocId]) {
        for id in ids {
            self.docs.remove(id);
            self.events.send(Event::DocGone(*id));
        }
        self.sync_docs();
    }

    fn save_docs(&mut self, mut changed: Vec<Doc>) -> Result<(), GmError> {
        for doc in &mut changed {
            doc.updated = now_ms();
        }
        self.store.put_docs(&changed.iter().collect::<Vec<_>>())?;
        for doc in changed {
            self.events.send(Event::Doc(doc.clone()));
            self.docs.insert(doc.id, doc);
        }
        self.sync_docs();
        Ok(())
    }

    pub fn add_image(&mut self, bytes: &[u8]) -> Result<ImageId, GmError> {
        docs::check_image(bytes)?;
        let id = ImageId(rand::random());
        self.store.put_image(id, bytes)?;
        Ok(id)
    }

    pub fn image(&self, id: ImageId) -> Result<Option<Vec<u8>>, StoreError> {
        self.store.image(id)
    }

    /// Só imagens de um documento ou token que esta conexão pode ver. O mapa não sai por
    /// aqui: vai em pedaços, sem o que a névoa cobre.
    pub fn may_see_image(&self, player: PlayerId, conn: u64, id: ImageId) -> bool {
        self.is_seated(player, conn)
            && !self.boards.scenes.values().any(|s| s.map == Some(id))
            && (self.sees_token_image(player, id)
                || self
                    .views_for(player)
                    .iter()
                    .any(|v| docs::images(&v.body).contains(&id)))
    }

    pub fn export(&self, target: &Path) -> Result<(), StoreError> {
        self.store.export(target)
    }

    pub fn notice(&self, text: String) {
        self.events.send(Event::Notice(text));
    }

    fn set_removed(&self, id: PlayerId, removed: bool) -> Result<(), Reject> {
        match self.store.set_removed(id, removed) {
            Ok(true) => Ok(()),
            Ok(false) => Err(Reject::UnknownPlayer),
            Err(_) => Err(Reject::Storage),
        }
    }

    fn name_of(&self, who: PersonId) -> Result<String, Reject> {
        match who {
            PersonId::Gm => Ok(GM_NAME.into()),
            PersonId::Player(id) => self
                .seats
                .get(&id)
                .map(|s| s.name.clone())
                .ok_or(Reject::NotConnected),
        }
    }

    /// Grava primeiro, distribui depois, e só a quem pode ver.
    fn post(&mut self, from: PersonId, audience: Audience, body: Body) -> Result<(), Reject> {
        let entry = ChatEntry {
            at: now_ms(),
            from,
            from_name: self.name_of(from)?,
            audience,
            body,
        };
        self.store.append(&entry).map_err(|_| Reject::Storage)?;
        let before = self.seats.len();
        self.seats.retain(|id, seat| {
            !entry.visible_to(PersonId::Player(*id))
                || seat.out.try_send(HostMsg::Entry(entry.clone())).is_ok()
        });
        self.events.send(Event::Entry(entry));
        if self.seats.len() != before {
            self.announce_people();
        }
        Ok(())
    }

    /// Jogadores recebem só quem está conectado; o mestre vê também os ausentes e
    /// os removidos.
    fn announce_people(&self) {
        let gm = Person {
            id: PersonId::Gm,
            name: GM_NAME.into(),
            online: true,
            removed: false,
        };
        let mut seated: Vec<Person> = self
            .seats
            .iter()
            .map(|(id, seat)| Person {
                id: PersonId::Player(*id),
                name: seat.name.clone(),
                online: true,
                removed: false,
            })
            .collect();
        seated.sort_by_key(|p| p.name.to_lowercase());
        let mut people = vec![gm];
        people.append(&mut seated);
        for seat in self.seats.values() {
            let _ = seat.out.try_send(HostMsg::People(people.clone()));
        }
        let away = self.store.players().unwrap_or_default().into_iter();
        people.extend(
            away.filter(|p| !self.seats.contains_key(&p.id))
                .map(|p| Person {
                    id: PersonId::Player(p.id),
                    name: p.name,
                    online: false,
                    removed: p.removed,
                }),
        );
        self.events.send(Event::People(people));
    }

    /// Fecha a sala para os jogadores. A sala continua aberta para o mestre.
    pub fn clear_seats(&mut self) {
        self.seats.clear();
        self.announce_people();
    }
}

/// Títulos citados que ao menos um leitor não pode abrir.
pub fn hidden_links(all: &BTreeMap<DocId, Doc>, id: DocId, access: &Access) -> Vec<String> {
    let Some(doc) = all.get(&id) else {
        return Vec::new();
    };
    let reaches = |target: &Doc| match (access, &target.access) {
        (Access::GmOnly, _) | (_, Access::Everyone) => true,
        (Access::Players(readers), Access::Players(open)) => readers.is_subset(open),
        _ => false,
    };
    let mut hidden = BTreeSet::new();
    let mut at = 0;
    while let Some(link) = docs::next_link(&doc.body, at) {
        let target = all
            .values()
            .find(|d| docs::same_title(&d.title, link.title));
        if target.is_some_and(|t| !reaches(t)) {
            hidden.insert(link.title.to_owned());
        }
        at = link.range.end;
    }
    hidden.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use tempfile::{TempDir, tempdir};

    use super::*;
    use crate::sheet::Value;

    pub(super) const ANA: PlayerId = PlayerId([1; 32]);
    pub(super) const BIA: PlayerId = PlayerId([2; 32]);

    pub(super) fn table() -> (Table, mpsc::Receiver<Event>, TempDir) {
        let dir = tempdir().unwrap();
        let store = Store::create(dir.path(), "Mina").unwrap();
        let (events, rx) = Events::new(Arc::new(|| {}));
        (
            Table::new(store, events, Arc::new(Catalog::built_in())).unwrap(),
            rx,
            dir,
        )
    }

    pub(super) fn join(t: &mut Table, id: PlayerId, name: &str) -> Admission {
        t.admit(id, t.token(), name, 0).ok().unwrap()
    }

    fn refusal(t: &mut Table, id: PlayerId, token: Token, name: &str) -> Refusal {
        t.admit(id, token, name, 0).err().unwrap()
    }

    pub(super) fn drain(a: &mut Admission) -> Vec<HostMsg> {
        std::iter::from_fn(|| a.outbox.try_recv().ok()).collect()
    }

    fn say(text: &str) -> Action {
        Action::Say {
            text: text.into(),
            to: None,
        }
    }

    #[test]
    fn admission_checks_invite_name_and_removal() {
        let (mut t, _rx, _dir) = table();
        let token = t.token();
        assert_eq!(refusal(&mut t, ANA, [0; 16], "Ana"), Refusal::BadInvite);
        assert_eq!(refusal(&mut t, ANA, token, " \u{200B}"), Refusal::BadName);
        assert_eq!(refusal(&mut t, ANA, token, "mestre"), Refusal::NameTaken);
        let _ana = join(&mut t, ANA, "Ana");
        assert_eq!(refusal(&mut t, BIA, token, "ANA"), Refusal::NameTaken);

        t.act(PersonId::Gm, Action::RenewInvite).unwrap();
        assert_eq!(refusal(&mut t, BIA, token, "Bia"), Refusal::BadInvite);
        assert!(
            t.admit(ANA, token, "Ana", 0).is_ok(),
            "quem já entrou continua entrando"
        );

        t.act(PersonId::Gm, Action::Remove(ANA)).unwrap();
        let token = t.token();
        assert_eq!(refusal(&mut t, ANA, token, "Ana"), Refusal::Removed);
        t.act(PersonId::Gm, Action::Readmit(ANA)).unwrap();
        assert!(t.admit(ANA, token, "Ana", 0).is_ok());
    }

    #[test]
    fn a_full_table_refuses_newcomers() {
        let (mut t, _rx, _dir) = table();
        let _seats: Vec<_> = (0..MAX_PLAYERS as u8)
            .map(|n| join(&mut t, PlayerId([n + 10; 32]), &format!("J{n}")))
            .collect();
        let token = t.token();
        assert_eq!(refusal(&mut t, ANA, token, "Ana"), Refusal::Full);
    }

    #[test]
    fn a_removed_or_replaced_connection_can_no_longer_act() {
        let (mut t, _rx, _dir) = table();
        let mut old = join(&mut t, ANA, "Ana");
        let new = join(&mut t, ANA, "Ana");
        assert_eq!(drain(&mut old).last(), Some(&HostMsg::Replaced));
        assert_eq!(
            t.act_from(ANA, old.conn, say("oi")),
            Err(Reject::NotConnected)
        );
        t.leave(ANA, old.conn);
        assert_eq!(t.act_from(ANA, new.conn, say("oi")), Ok(()));
        t.act(PersonId::Gm, Action::Remove(ANA)).unwrap();
        assert_eq!(
            t.act_from(ANA, new.conn, say("oi")),
            Err(Reject::NotConnected)
        );
    }

    #[test]
    fn whispers_need_a_connected_target() {
        let (mut t, _rx, _dir) = table();
        let ana = join(&mut t, ANA, "Ana");
        let to = |p| Action::Say {
            text: "psiu".into(),
            to: Some(p),
        };
        assert_eq!(
            t.act_from(ANA, ana.conn, to(PersonId::Player(BIA))),
            Err(Reject::NotConnected)
        );
        assert_eq!(
            t.act_from(ANA, ana.conn, to(PersonId::Player(ANA))),
            Err(Reject::WhisperToSelf)
        );
        assert_eq!(t.act_from(ANA, ana.conn, to(PersonId::Gm)), Ok(()));
    }

    #[test]
    fn resuming_sends_only_what_is_missing() {
        let (mut t, _rx, _dir) = table();
        let _ana = join(&mut t, ANA, "Ana");
        for n in 0..5 {
            t.act(PersonId::Gm, say(&format!("{n}"))).unwrap();
            t.act(
                PersonId::Gm,
                Action::Roll {
                    expr: "1d20".into(),
                    secret: true,
                },
            )
            .unwrap();
        }
        let resume = |t: &mut Table, have| {
            let a = t.admit(ANA, t.token(), "Ana", have).ok().unwrap();
            let HostMsg::Welcome { start, .. } = a.welcome else {
                panic!()
            };
            (start, a.history.len())
        };
        assert_eq!(resume(&mut t, 3), (3, 2));
        assert_eq!(resume(&mut t, 5), (5, 0));
        assert_eq!(resume(&mut t, u64::MAX), (0, 5));
        for n in 0..HISTORY {
            t.act(PersonId::Gm, say(&format!("{n}"))).unwrap();
        }
        assert_eq!(resume(&mut t, 0), (5, HISTORY as usize));
        assert_eq!(t.older(5).unwrap().1.len(), 5);
    }

    #[test]
    fn a_player_who_cannot_keep_up_loses_the_seat() {
        let (mut t, _rx, _dir) = table();
        let mut ana = join(&mut t, ANA, "Ana");
        for n in 0..OUTBOX + 5 {
            t.act(PersonId::Gm, say(&format!("{n}"))).unwrap();
        }
        assert!(t.seats.is_empty());
        assert_eq!(drain(&mut ana).len(), OUTBOX);
    }

    fn number(field: &str, n: i64) -> Change {
        Change::Field {
            field: field.into(),
            value: Value::Number(n),
        }
    }

    fn new_sheet(t: &mut Table, who: PersonId, owner: Option<PlayerId>) -> SheetId {
        let known: Vec<_> = t.sheets.keys().copied().collect();
        let template = t.catalog.latest(FIRST_SYSTEM).unwrap().reference();
        let name = "Lia".into();
        t.act(
            who,
            Action::NewSheet {
                template,
                name,
                owner,
            },
        )
        .unwrap();
        *t.sheets.keys().find(|k| !known.contains(k)).unwrap()
    }

    fn edit(sheet: SheetId, change: Change) -> Action {
        Action::EditSheet { sheet, change }
    }

    #[test]
    fn players_only_touch_their_own_sheets() {
        let (mut t, _rx, _dir) = table();
        let (mut ana, mut bia) = (join(&mut t, ANA, "Ana"), join(&mut t, BIA, "Bia"));
        let a = PersonId::Player(ANA);
        let b = PersonId::Player(BIA);
        // Mesmo pedindo uma ficha para outra pessoa, ela fica para quem pediu.
        let of_ana = new_sheet(&mut t, a, Some(BIA));
        let of_gm = new_sheet(&mut t, PersonId::Gm, None);
        assert_eq!(t.sheets[&of_ana].owner, Some(ANA));

        let roll = |sheet, secret| Action::RollSheet {
            sheet,
            roll: RollRef::Field("percepcao".into()),
            mode: Mode::Normal,
            secret,
        };
        for id in [of_ana, of_gm, SheetId(1)] {
            let denied = Err(Reject::UnknownSheet);
            assert_eq!(t.act(b, edit(id, number("for", 12))), denied);
            assert_eq!(t.act(b, roll(id, false)), denied);
            let propose = Action::Propose {
                sheet: id,
                draft: 1,
                changes: Vec::new(),
            };
            assert_eq!(t.act(b, propose), denied);
        }
        assert_eq!(t.act(a, roll(of_ana, true)), Err(Reject::GmOnly));
        assert_eq!(t.act(a, roll(of_ana, false)), Ok(()));
        assert_eq!(t.act(a, edit(of_ana, number("for", 12))), Ok(()));
        assert_eq!(t.act(PersonId::Gm, edit(of_ana, number("vida", 4))), Ok(()));
        assert!(t.act(a, edit(of_ana, number("for", 99))).is_err());

        let sheets = |a: &mut Admission| {
            let all = drain(a).into_iter();
            all.filter(|m| matches!(m, HostMsg::Sheet(_) | HostMsg::Template(_)))
                .count()
        };
        assert_eq!((sheets(&mut ana), sheets(&mut bia)), (4, 0));
        t.assign_sheet(of_ana, Some(BIA)).unwrap();
        assert!(drain(&mut ana).contains(&HostMsg::SheetGone(of_ana)));
        assert_eq!(sheets(&mut bia), 2);
        assert!(t.act(a, edit(of_ana, number("for", 13))).is_err());
        t.delete_sheet(of_ana).unwrap();
        assert!(drain(&mut bia).contains(&HostMsg::SheetGone(of_ana)));
    }

    #[test]
    fn sheet_rolls_use_the_values_kept_by_the_gm() {
        let (mut t, rx, _dir) = table();
        let _ana = join(&mut t, ANA, "Ana");
        let id = new_sheet(&mut t, PersonId::Player(ANA), None);
        t.act(PersonId::Gm, edit(id, number("for", 20))).unwrap();
        let action = Action::RollSheet {
            sheet: id,
            roll: RollRef::Field("mod_for".into()),
            mode: Mode::Advantage,
            secret: false,
        };
        t.act(PersonId::Player(ANA), action).unwrap();
        let roll = rx
            .try_iter()
            .find_map(|e| match e {
                Event::Entry(ChatEntry {
                    body: Body::Roll(roll),
                    ..
                }) => Some(roll),
                _ => None,
            })
            .unwrap();
        assert_eq!(roll.expr, "1d20+5");
        assert_eq!(roll.label.as_deref(), Some("Lia: Força"));
        assert_eq!(roll.mode, Mode::Advantage);
    }

    fn proposed(field: &str, base: i64, n: i64) -> Proposed {
        Proposed {
            change: number(field, n),
            base: Some(Value::Number(base)),
        }
    }

    fn value(t: &Table, id: SheetId, field: &str) -> Option<Value> {
        t.sheets[&id].sheet.values.get(field).cloned()
    }

    #[test]
    fn offline_changes_wait_and_the_gm_picks_each_one() {
        let (mut t, _rx, dir) = table();
        let mut ana = join(&mut t, ANA, "Ana");
        let a = PersonId::Player(ANA);
        let id = new_sheet(&mut t, a, None);
        t.act(PersonId::Gm, edit(id, number("vida", 3))).unwrap();
        let propose = |draft, changes| Action::Propose {
            sheet: id,
            draft,
            changes,
        };
        let changes = vec![
            proposed("for", 10, 16),
            proposed("vida", 10, 9),
            proposed("des", 10, 10),
        ];
        t.act(a, propose(7, changes.clone())).unwrap();
        assert_eq!(value(&t, id, "for"), None, "nada muda antes da resposta");
        assert_eq!(t.proposals[0].changes.len(), 2, "o que já é igual sai");
        assert!(matches!(
            t.decide(id, 6, &[true, true]),
            Err(GmError::StaleProposal)
        ));
        assert!(t.decide(id, 7, &[true]).is_err());
        drain(&mut ana);
        let decision = t.decide(id, 7, &[true, false]).unwrap();
        assert_eq!((decision.accepted, decision.refused), (1, 1));
        assert_eq!(value(&t, id, "for"), Some(Value::Number(16)));
        assert_eq!(value(&t, id, "vida"), Some(Value::Number(3)));
        let got = drain(&mut ana);
        assert!(matches!(got[0], HostMsg::Sheet(_)));
        assert_eq!(got[1], HostMsg::Decided(decision));
        // Repetir a mesma proposta não abre outra pergunta.
        t.act(a, propose(7, changes)).unwrap();
        assert!(t.proposals.is_empty());
        assert!(t.act(a, propose(8, vec![proposed("for", 10, 99)])).is_err());
        t.act(a, propose(9, vec![proposed("for", 10, 16)])).unwrap();
        assert!(t.proposals.is_empty());

        // A resposta espera quem estava fora, mesmo com a sala fechada.
        t.act(a, propose(10, vec![proposed("sab", 10, 12)]))
            .unwrap();
        t.clear_seats();
        let path = t.store.path().to_owned();
        drop(t);
        let (events, _rx) = Events::new(Arc::new(|| {}));
        let catalog = Arc::new(Catalog::built_in());
        let mut t = Table::new(Store::open(&path).unwrap(), events, catalog).unwrap();
        assert_eq!(t.proposals.len(), 1);
        t.decide(id, 10, &[true]).unwrap();
        let back = join(&mut t, ANA, "Ana");
        let HostMsg::Shelf(shelf) = &back.shelf[0] else {
            panic!()
        };
        assert_eq!(shelf.decided[0].draft, 10);
        drop(dir);
    }

    #[test]
    fn a_sheet_changes_template_and_its_owner_gets_both() {
        let (mut t, _rx, _dir) = table();
        let example =
            Template::parse(include_str!("../../../assets/modelos/exemplo-minimo.json")).unwrap();
        let target = example.id.clone();
        Arc::make_mut(&mut t.catalog).add(example);
        let mut ana = join(&mut t, ANA, "Ana");
        let id = new_sheet(&mut t, PersonId::Gm, Some(ANA));
        let from = t.sheets[&id].sheet.template.id.clone();
        assert_eq!(t.lost_in_template(id, &from), None, "já está nele");
        assert!(t.move_sheet(id, "não existe").is_err());
        drain(&mut ana);

        assert!(t.lost_in_template(id, &target).is_some());
        t.move_sheet(id, &target).unwrap();
        let seen = drain(&mut ana);
        let template = seen.iter().position(|m| matches!(m, HostMsg::Template(_)));
        let sheet = seen
            .iter()
            .position(|m| matches!(m, HostMsg::Sheet(s) if s.template.id == target));
        assert!(template.unwrap() < sheet.unwrap());
        assert_eq!(t.sheets[&id].owner, Some(ANA));
        let roll = RollRef::Field("correr".into());
        let mode = Mode::Normal;
        t.roll_sheet(PersonId::Player(ANA), id, &roll, mode, false)
            .unwrap();
    }

    #[test]
    fn a_sheet_from_another_table_becomes_an_independent_copy() {
        let (mut t, _rx, _dir) = table();
        let _ana = join(&mut t, ANA, "Ana");
        let a = PersonId::Player(ANA);
        let source = include_str!("../../../assets/modelos/exemplo-minimo.json");
        let template = Template::parse(source).unwrap();
        let mut sheet = Sheet::new("Rui", &template).unwrap();
        sheet.apply(&template, number("vigor", 4)).unwrap();
        sheet.values.insert("astucia".into(), Value::Number(999));
        let bring = |template: &str| Action::BringSheet {
            sheet: sheet.clone(),
            template: template.into(),
        };
        assert!(t.act(a, bring("{}")).is_err());
        assert!(
            t.act(
                a,
                bring(&t.catalog.latest(FIRST_SYSTEM).unwrap().source.clone())
            )
            .is_err()
        );
        t.act(a, bring(source)).unwrap();
        let room = t.sheets.values().next().unwrap();
        assert_ne!(room.sheet.id, sheet.id);
        assert_eq!(room.owner, Some(ANA));
        assert_eq!(
            room.sheet.values.len(),
            1,
            "valor fora do limite fica de fora"
        );
        for _ in 1..MAX_SHEETS_PER_PLAYER {
            t.act(a, bring(source)).unwrap();
        }
        assert_eq!(t.act(a, bring(source)), Err(Reject::TooManySheets));
    }

    fn docs_sent(messages: &[HostMsg]) -> Vec<&DocView> {
        messages
            .iter()
            .filter_map(|m| match m {
                HostMsg::Doc(view) => Some(view),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn documents_reach_only_who_was_chosen() {
        let (mut t, _rx, _dir) = table();
        let (mut ana, mut bia) = (join(&mut t, ANA, "Ana"), join(&mut t, BIA, "Bia"));
        drain(&mut ana);
        drain(&mut bia);
        let village = t.new_doc("Vila", "Lugares").unwrap();
        let secret = t.new_doc("O Traidor", "Segredos do mestre").unwrap();
        t.save_body(village, "Fale com [[O Traidor]].").unwrap();
        t.save_body(secret, "É o prefeito.").unwrap();
        assert!(drain(&mut ana).is_empty() && drain(&mut bia).is_empty());

        t.set_access(village, Access::Players([ANA].into()))
            .unwrap();
        let got = drain(&mut ana);
        assert_eq!(docs_sent(&got)[0].body, "Fale com ….");
        assert!(drain(&mut bia).is_empty());

        // Liberar o segundo refaz o link do primeiro, só para quem vê os dois.
        t.show_doc(secret).unwrap();
        let got = drain(&mut ana);
        let mut bodies: Vec<_> = docs_sent(&got).iter().map(|d| d.body.as_str()).collect();
        bodies.sort();
        assert_eq!(bodies, ["Fale com [[O Traidor]].", "É o prefeito."]);
        assert_eq!(got.last(), Some(&HostMsg::ShowDoc(secret)));
        let got = drain(&mut bia);
        assert_eq!(docs_sent(&got).len(), 1);

        // Mudar um documento sem relação não reenvia os outros.
        let other = t.new_doc("Rascunho", "").unwrap();
        t.save_body(other, "nada").unwrap();
        assert!(drain(&mut ana).is_empty());

        t.set_access(secret, Access::GmOnly).unwrap();
        let got = drain(&mut ana);
        assert!(got.contains(&HostMsg::DocGone(secret)));
        assert_eq!(docs_sent(&got)[0].body, "Fale com ….");
        assert_eq!(drain(&mut bia), [HostMsg::DocGone(secret)]);
        assert_eq!(
            hidden_links(&t.docs, village, &t.docs[&village].access),
            ["O Traidor"]
        );

        t.rename_doc(secret, "O Prefeito", "").unwrap();
        assert_eq!(t.docs[&village].body, "Fale com [[O Prefeito]].");
        assert!(drain(&mut ana).is_empty(), "nem a troca de nome aparece");
        assert!(matches!(
            t.rename_doc(secret, "VILA", ""),
            Err(GmError::Doc(DocError::SameTitle))
        ));
        let third = t.new_doc("vila", "").unwrap();
        assert_eq!(t.docs[&third].title, "vila 2");
        t.delete_doc(village).unwrap();
        assert_eq!(drain(&mut ana), [HostMsg::DocGone(village)]);
    }

    #[test]
    fn images_follow_the_document() {
        let (mut t, _rx, _dir) = table();
        let ana = join(&mut t, ANA, "Ana");
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend([0, 0, 0, 9, 0, 0, 0, 9]);
        let image = t.add_image(&png).unwrap();
        assert!(t.add_image(b"texto").is_err());
        let doc = t.new_doc("Mapa", "").unwrap();
        t.save_body(doc, &format!("![m]({})", image.address()))
            .unwrap();
        assert!(!t.may_see_image(ANA, ana.conn, image));
        t.set_access(doc, Access::Everyone).unwrap();
        assert!(t.may_see_image(ANA, ana.conn, image));
        assert!(!t.may_see_image(ANA, ana.conn + 1, image));
        t.set_access(doc, Access::Players([BIA].into())).unwrap();
        assert!(!t.may_see_image(ANA, ana.conn, image));
        assert_eq!(t.image(image).unwrap().unwrap(), png);
    }
}
